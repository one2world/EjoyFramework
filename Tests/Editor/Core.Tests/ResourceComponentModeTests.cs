using System.Collections;
using System.IO;
using UnityEngine.TestTools;
using System.Reflection;
using EjoyFramework.Core;
using EjoyFramework.Core.Coroutines;
using EjoyFramework.Core.Patch;
using EjoyFramework.Core.Resource;
using EjoyFramework.Core.Unity.Resource;
using EjoyFramework.Core.Unity;
using NUnit.Framework;
using UnityEngine;

namespace EjoyFramework.Tests
{
    public sealed class ResourceComponentModeTests
    {
        private GameObject host;
        private ResourceComponent component;
        private const BindingFlags PrivateInstance = BindingFlags.NonPublic | BindingFlags.Instance;

        [SetUp]
        public void Setup()
        {
            host = new GameObject("Unsupported resource mode test");
            host.SetActive(false); // Configure the serialized mode before Awake runs.
            component = host.AddComponent<ResourceComponent>();
            typeof(ResourceComponent).GetField("m_ResourceMode", PrivateInstance)
                .SetValue(component, ResourceMode.Resources);
        }

        [TearDown]
        public void Cleanup() => Object.DestroyImmediate(host);

#if EJOY_IFIX
        [Test]
        public void InjectFix_InvalidStreamReportsRuntimeFailure()
        {
            using var stream = new MemoryStream();
            Assert.IsFalse(new IFixPatchLoader().ApplyPatch(stream, out string error));
            StringAssert.Contains("IFix.Core.PatchManager.Load threw", error);
        }
#endif

        private sealed class BundleDownload : IDownloadHelper
        {
            public int Count;

            public void DownloadAsync(string url, string filePath, System.Action<float> onProgress,
                System.Action<long> onComplete, System.Action<string> onError)
            {
                Count++;
                File.WriteAllBytes(filePath, new byte[] { 110, 101, 119 }); // new
                onComplete(3);
            }
        }

        private static AssetManifest CreateManifest(int version)
        {
            var manifest = new AssetManifest { Version = version, AppVersion = "1.0", Platform = "iOS" };
            manifest.Bundles.Add(new BundleInfo
            {
                Name = "test.ab", Size = 3,
                Md5 = version == 1 ? "149603e6c03516362a8da23f624db945" : "22af645d1859cb5ca6da0c484f1f37ea"
            });
            return manifest;
        }

        private IEnumerator PrepareCache(string source, string cache)
        {
            typeof(ResourceComponent).GetField("m_PackageBundleRoot", PrivateInstance).SetValue(component, source);
            typeof(ResourceComponent).GetField("m_ReadWriteBundleRoot", PrivateInstance).SetValue(component, cache);
            var prepare = typeof(ResourceComponent).GetMethod("PrepareReadWriteBundleCacheRoutine", PrivateInstance);
            System.Action<string> fail = message => Assert.Fail(message);
            return (IEnumerator)prepare.Invoke(component, new object[] { fail });
        }

        [UnityTest]
        public IEnumerator PatchCommit_SurvivesBootstrapAndLoadsUpdatedAssetMapping()
        {
            Framework.MarkMainThread();
            string root = Path.Combine(Path.GetTempPath(), System.Guid.NewGuid().ToString("N"));
            var jsonField = typeof(Utility.Json).GetField("s_JsonHelper", BindingFlags.Static | BindingFlags.NonPublic);
            var previous = (Utility.Json.IJsonHelper)jsonField.GetValue(null);
            try
            {
                Utility.Json.SetJsonHelper(new DefaultJsonHelper());
                string source = Directory.CreateDirectory(Path.Combine(root, "source")).FullName;
                string cache = Directory.CreateDirectory(Path.Combine(root, "cache")).FullName;
                var local = CreateManifest(1);
                File.WriteAllText(Path.Combine(source, "manifest.json"), JsonUtility.ToJson(local));
                File.WriteAllText(Path.Combine(source, "test.ab"), "old");
                yield return PrepareCache(source, cache);

                var patch = new PatchManager();
                var download = new BundleDownload();
                patch.SetDownloadHelper(download);
                patch.SetReadWritePath(cache);
                foreach (int version in new[] { 2, 3 })
                {
                    var remote = CreateManifest(version);
                    remote.Assets.Add(new AssetInfo { Name = "asset" + version, BundleName = "test.ab" });
                    var plan = patch.CheckUpdate(local, remote);
                    Assert.IsTrue(plan.HasUpdate);
                    Assert.AreEqual(version == 2 ? 1 : 0, plan.PendingBundles.Length);
                    bool done = false;
                    patch.DownloadAsync("https://example.invalid", plan.PendingBundles, null,
                        () => done = true, message => Assert.Fail(message));
                    Assert.IsTrue(done);
                    Assert.AreEqual(1, download.Count);
                    yield return PrepareCache(source, cache);
                    Assert.AreEqual("new", File.ReadAllText(Path.Combine(cache, "test.ab")));
                    string committed = File.ReadAllText(Path.Combine(cache, "manifest.json"));
                    Assert.AreEqual(version, JsonUtility.FromJson<AssetManifest>(committed).Version);
                    local = remote;
                }

                var assembly = typeof(IResourceManager).Assembly;
                var resources = (IResourceManager)System.Activator.CreateInstance(
                    assembly.GetType("EjoyFramework.Core.Resource.ResourceManager"), true);
                var coroutine = (ICoroutineManager)System.Activator.CreateInstance(
                    assembly.GetType("EjoyFramework.Core.Coroutines.CoroutineManager"), true);
                resources.SetReadWritePath(cache);
                resources.SetLoader(new AssetBundleLoader(coroutine));
                typeof(ResourceComponent).GetField("m_ResourceManager", PrivateInstance).SetValue(component, resources);
                typeof(ResourceComponent).GetField("m_ReadOnlyBundleRoot", PrivateInstance).SetValue(component, source);
                component.ForceSynchronousLoad = true;
                var initialize = typeof(ResourceComponent).GetMethod("InitializeRoutine", PrivateInstance);
                System.Action<string> fail = message => Assert.Fail(message);
                yield return (IEnumerator)initialize.Invoke(component, new object[] { null, fail });
                Assert.IsTrue(resources.HasAsset("asset3"));
                Assert.IsFalse(resources.HasAsset("asset2"));
            }
            finally
            {
                Utility.Json.SetJsonHelper(previous);
                if (Directory.Exists(root)) Directory.Delete(root, true);
            }
        }

        [UnityTest]
        public IEnumerator CacheBootstrap_RestoresPackageForInvalidOrIncompatiblePatch()
        {
            string root = Path.Combine(Path.GetTempPath(), System.Guid.NewGuid().ToString("N"));
            try
            {
                string source = Directory.CreateDirectory(Path.Combine(root, "source")).FullName;
                string cache = Directory.CreateDirectory(Path.Combine(root, "cache")).FullName;
                string packaged = JsonUtility.ToJson(CreateManifest(1));
                File.WriteAllText(Path.Combine(source, "manifest.json"), packaged);
                File.WriteAllText(Path.Combine(source, "test.ab"), "old");
                foreach (string scenario in new[] { "missing", "corrupt", "invalidJson", "app", "platform", "noMd5", "equal" })
                {
                    var patch = CreateManifest(2);
                    string bundle = Path.Combine(cache, "test.ab");
                    File.WriteAllText(bundle, scenario == "corrupt" ? "bad" : "new");
                    switch (scenario)
                    {
                        case "missing": patch.Bundles.Add(new BundleInfo { Name = "absent.ab", Size = 3, Md5 = patch.Bundles[0].Md5 }); break;
                        case "app": patch.AppVersion = "0.9"; break;
                        case "platform": patch.Platform = "Android"; break;
                        case "noMd5": patch.Bundles[0].Md5 = ""; break;
                        case "equal": patch.Version = 1; break;
                    }
                    string path = Path.Combine(cache, "manifest.json");
                    File.WriteAllText(path, scenario == "invalidJson" ? "{" : JsonUtility.ToJson(patch));
                    yield return PrepareCache(source, cache);
                    Assert.AreEqual(packaged, File.ReadAllText(path), scenario);
                    Assert.AreEqual("old", File.ReadAllText(bundle), scenario);
                }
            }
            finally { Directory.Delete(root, true); }
        }

        [UnityTest]
        public IEnumerator CacheRefresh_ReplacesSameSizeBundleAndPublishesAssetOnlyChanges()
        {
            string root = Path.Combine(Path.GetTempPath(), System.Guid.NewGuid().ToString("N"));
            string source = Directory.CreateDirectory(Path.Combine(root, "source")).FullName;
            string cache = Directory.CreateDirectory(Path.Combine(root, "cache")).FullName;
            try
            {
                typeof(ResourceComponent).GetField("m_PackageBundleRoot", PrivateInstance).SetValue(component, source);
                typeof(ResourceComponent).GetField("m_ReadWriteBundleRoot", PrivateInstance).SetValue(component, cache);
                var manifest = new AssetManifest();
                var bundle = new BundleInfo { Name = "test.ab", Size = 3, Hash = "old" };
                manifest.Bundles.Add(bundle);
                File.WriteAllText(Path.Combine(cache, "manifest.json"), JsonUtility.ToJson(manifest));
                File.WriteAllText(Path.Combine(cache, bundle.Name), "old");
                File.WriteAllText(Path.Combine(source, bundle.Name), "new");
                bundle.Hash = "new";
                bundle.Md5 = "22af645d1859cb5ca6da0c484f1f37ea";
                var prepare = typeof(ResourceComponent).GetMethod("PrepareReadWriteBundleCacheRoutine", PrivateInstance);
                for (int pass = 0; pass < 3; pass++)
                {
                    if (pass == 2) bundle.Md5 = "00000000000000000000000000000000";
                    string json = JsonUtility.ToJson(manifest);
                    string previous = File.ReadAllText(Path.Combine(cache, "manifest.json"));
                    File.WriteAllText(Path.Combine(source, "manifest.json"), json);
                    string error = null;
                    System.Action<string> fail = message => error = message;
                    yield return (IEnumerator)prepare.Invoke(component, new object[] { fail });
                    if (pass == 2) StringAssert.Contains("mismatch", error);
                    else Assert.IsNull(error);
                    Assert.AreEqual("new", File.ReadAllText(Path.Combine(cache, bundle.Name)));
                    Assert.AreEqual(pass == 2 ? previous : json, File.ReadAllText(Path.Combine(cache, "manifest.json")));
                    manifest.Assets.Add(new AssetInfo { Name = "added", BundleName = bundle.Name });
                }
            }
            finally { Directory.Delete(root, true); }
        }

        [Test]
        public void ReplaceFile_MissingTempPreservesDestination()
        {
            string path = Path.GetTempFileName();
            try
            {
                File.WriteAllText(path, "original");
                var replace = typeof(ResourceComponent).GetMethod("ReplaceFile", BindingFlags.NonPublic | BindingFlags.Static);
                var error = Assert.Throws<TargetInvocationException>(() => replace.Invoke(null, new object[] { path + ".tmp", path }));
                Assert.IsInstanceOf<IOException>(error.InnerException);
                Assert.AreEqual("original", File.ReadAllText(path));
            }
            finally { File.Delete(path); }
        }

        [TestCase("Awake")]
        [TestCase("CreateLoader")]
        public void ResourcesMode_RejectsBeforeInstallingOrSelectingAnyLoader(string methodName)
        {
            var method = typeof(ResourceComponent).GetMethod(methodName, PrivateInstance);
            var args = methodName == "CreateLoader" ? new object[] { ResourceMode.Resources } : null;
            var error = Assert.Throws<TargetInvocationException>(() => method.Invoke(component, args));
            Assert.That(error.InnerException, Is.TypeOf<FrameworkException>());
            StringAssert.Contains("ResourceMode.Resources is not implemented", error.InnerException.Message);
            Assert.That(typeof(ResourceComponent).GetField("m_Loader", PrivateInstance).GetValue(component), Is.Null);
            Assert.That(typeof(ResourceComponent).GetField("m_ResourceManager", PrivateInstance).GetValue(component), Is.Null);
        }

        [Test]
        public void ResourcesMode_InitializeAsyncReportsFailureWithoutStartingInitialization()
        {
            bool completed = false;
            string failure = null;
            component.InitializeAsync(() => completed = true, error => failure = error);
            Assert.That(completed, Is.False);
            StringAssert.Contains("ResourceMode.Resources is not implemented", failure);
            StringAssert.Contains("AssetBundle", failure);
            Assert.That(component.IsInitialized, Is.False);
            Assert.That(typeof(ResourceComponent).GetField("m_InitTriggered", PrivateInstance).GetValue(component), Is.False);
        }
    }
}
