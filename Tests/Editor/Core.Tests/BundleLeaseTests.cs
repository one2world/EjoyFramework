using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using EjoyFramework.Core;
using EjoyFramework.Core.Coroutines;
using EjoyFramework.Core.Resource;
using EjoyFramework.Core.Unity.Resource;
using EjoyFramework.Core.Unity;
using EjoyFramework.Core.Scene;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;
using UnityEngine.TestTools;

namespace EjoyFramework.Tests
{
    public sealed class BundleLeaseTests
    {
        private sealed class Pump : ICoroutineHelper
        {
            private readonly List<Stack<IEnumerator>> m_Work = new List<Stack<IEnumerator>>();
            public object StartCoroutine(IEnumerator routine)
            {
                var stack = new Stack<IEnumerator>();
                stack.Push(routine);
                m_Work.Add(stack);
                return stack;
            }
            public void StopCoroutine(object cookie) => m_Work.Remove((Stack<IEnumerator>)cookie);
            public void Tick()
            {
                foreach (var stack in m_Work.ToArray())
                {
                    while (stack.Count > 0)
                    {
                        var current = stack.Peek();
                        if (!current.MoveNext()) { stack.Pop(); continue; }
                        if (!(current.Current is IEnumerator nested)) break;
                        stack.Push(nested);
                    }
                    if (stack.Count == 0) m_Work.Remove(stack);
                }
            }
        }

        [Test]
        public void CancelBeforeActivation_DoesNotCallNativeSceneLoader()
        {
            Framework.MarkMainThread();
            var routines = new CoroutineManager();
            var pump = new Pump();
            routines.SetHelper(pump);
            var manager = new EjoyFramework.Core.Scene.SceneManager();
            manager.SetHelper(new DefaultSceneHelper(routines, null));
            using var lease = new SceneLease(manager, "NeverMounted", activateOnLoad: false);
            pump.Tick();
            Assert.IsTrue(manager.SceneIsLoading("NeverMounted"));
            var closing = lease.ReleaseAsync();
            pump.Tick();
            Assert.IsTrue(closing.IsCompleted);
            Assert.AreEqual(SceneLeaseState.Released, lease.State);
            Assert.IsFalse(manager.SceneIsLoaded("NeverMounted"));
            routines.Shutdown();
        }

        [UnityTest, Explicit("Builds temporary native AssetBundles in the active editor project.")]
        public IEnumerator SharedReads_CancellationAndReentrantReleasePreserveLastOwner()
        {
            Framework.MarkMainThread();
            string folder = "Assets/LeaseTest" + Guid.NewGuid().ToString("N");
            string output = Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"))).FullName;
            var pump = new Pump();
            var routines = new CoroutineManager();
            routines.SetHelper(pump);
            var manager = new ResourceManager();
            var loader = new AssetBundleLoader(routines, bundleUnloadDelay: 0);
            manager.SetLoader(loader);
            try
            {
                Directory.CreateDirectory(folder);
                var manifest = new AssetManifest();
                var builds = new List<AssetBundleBuild>();
                foreach (var name in new[] { "common", "left", "right", "map" })
                {
                    string path = folder + "/" + name + ".txt";
                    File.WriteAllText(path, name);
                    AssetDatabase.ImportAsset(path);
                    builds.Add(new AssetBundleBuild { assetBundleName = name, assetNames = new[] { path }, addressableNames = new[] { name } });
                    manifest.Bundles.Add(new BundleInfo { Name = name, Size = 100 });
                    manifest.Assets.Add(new AssetInfo { Name = name, BundleName = name });
                }
                manifest.Bundles[1].Dependencies.Add("common");
                manifest.Bundles[2].Dependencies.Add("common");
                manifest.Bundles[3].Dependencies.AddRange(new[] { "left", "right" });
                Assert.NotNull(BuildPipeline.BuildAssetBundles(output, builds.ToArray(),
                    BuildAssetBundleOptions.UncompressedAssetBundle, EditorUserBuildSettings.activeBuildTarget));
                manager.SetReadWritePath(output);
                manager.InitializeAsync(manifest, null, error => Assert.Fail(error));
                manager.MaxConcurrentRequests = 128;
                using var scope = manager.CreateScope("root");
                loader.MemoryBudgetBytes = 1000;
                var pin = scope.AcquireBundleAsync("map");
                var second = scope.AcquireBundleAsync("map");
                var requests = new List<IAssetLoadHandle>();
                for (int i = 0; i < 100; i++) requests.Add(manager.LoadAssetWithHandle("map", typeof(TextAsset)));
                for (int i = 0; i < 99; i++) requests[i].Cancel();
                var last = requests[99];
                var snapshots = new List<BundleSnapshot>();
                var owners = new List<ResourceOwnerInfo>();
                scope.GetResourceOwners("common", owners);
                Assert.AreEqual(2, owners.Count);
                Assert.IsTrue(owners.TrueForAll(o => o.IsDependency));
                double timeout = EditorApplication.timeSinceStartup + 30;
                while (!last.IsDone || !pin.IsCompleted || !second.IsCompleted)
                {
                    Assert.Less(EditorApplication.timeSinceStartup, timeout);
                    pump.Tick();
                    loader.TrimResident(0);
                    yield return null;
                }
                Assert.AreEqual(LoadAssetStatus.Done, last.Status, last.ErrorMessage);
                Assert.AreEqual("map", ((TextAsset)last.Asset).text);
                pin.Result.Dispose();
                second.Result.Dispose();
                scope.GetBundleSnapshots(snapshots);
                Assert.AreEqual(4, snapshots.Count);
                foreach (var snapshot in snapshots) Assert.AreEqual(1, snapshot.References, snapshot.Name);
                manager.UnloadAsset(last.Asset);
                Assert.AreEqual(4, loader.TrimResident(0));
                loader.MemoryBudgetBytes = 0;
                Assert.AreEqual(0, loader.LoadedBundleCount);
                Assert.AreEqual(0, loader.LoadedAssetCount);

                // A stale delayed unload must not remove a new incarnation with the same name.
                loader.BundleUnloadDelay = 10;
                var old = manager.LoadAssetWithHandle("common", typeof(TextAsset));
                old.Completed += h => manager.UnloadAsset(h.Asset);
                while (!old.IsDone)
                {
                    Assert.Less(EditorApplication.timeSinceStartup, timeout);
                    pump.Tick();
                    yield return null;
                }
                Assert.AreEqual(0, loader.LoadedAssetCount);
                manager.UnloadUnusedAssets(false);
                loader.ForceSynchronousLoad = true;
                var replacement = manager.LoadAssetWithHandle("common", typeof(TextAsset));
                Assert.AreEqual(LoadAssetStatus.Done, replacement.Status, replacement.ErrorMessage);
                pump.Tick();
                pump.Tick();
                Assert.AreEqual(1, loader.LoadedBundleCount);
                manager.UnloadAsset(replacement.Asset);
                manager.UnloadUnusedAssets(false);

                loader.ForceSynchronousLoad = false;
                loader.BundleUnloadDelay = 0;
                var cancelled = scope.CreateChild("abandoned");
                for (int i = 0; i < 100; i++) cancelled.LoadAsset("map", typeof(TextAsset));
                var drain = cancelled.ReleaseAsync();
                while (!drain.IsCompleted)
                {
                    Assert.Less(EditorApplication.timeSinceStartup, timeout);
                    pump.Tick();
                    yield return null;
                }
                drain.GetAwaiter().GetResult();
                Assert.AreEqual(0, loader.LoadedBundleCount);
                Assert.AreEqual(0, loader.LoadedAssetCount);
            }
            finally
            {
                manager.Shutdown();
                routines.Shutdown();
                AssetDatabase.DeleteAsset(folder);
                Directory.Delete(output, true);
            }
        }
    }
}
