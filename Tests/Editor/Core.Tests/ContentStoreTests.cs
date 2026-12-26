using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core;
using EjoyFramework.Core.Coroutines;
using EjoyFramework.Core.Patch;
using EjoyFramework.Core.Resource;
using EjoyFramework.Core.Unity;
using EjoyFramework.Core.Unity.Resource;
using NUnit.Framework;
using UnityEngine;
using UnityEditor;
using UnityEngine.TestTools;

namespace EjoyFramework.Tests
{
    public sealed class ContentStoreTests
    {
        private sealed class Downloads : IDownloadHelper
        {
            internal readonly Dictionary<string, byte[]> Files = new Dictionary<string, byte[]>();
            internal int Calls, FailAt;
            internal bool Corrupt;
            internal Action DuringDownload;

            public void DownloadAsync(string url, string filePath, Action<float> progress,
                Action<long> complete, Action<string> fail)
            {
                var bytes = Files[Path.GetFileNameWithoutExtension(url)];
                File.WriteAllBytes(filePath, Corrupt ? new byte[bytes.Length] : bytes);
                DuringDownload?.Invoke();
                if (++Calls == FailAt) { fail("interrupted"); return; }
                progress?.Invoke(1);
                complete(bytes.Length);
            }
        }

        private static readonly Uri Cdn = new Uri("https://example.invalid/content/");
        private static readonly FieldInfo JsonField = typeof(Utility.Json).GetField("s_JsonHelper", BindingFlags.Static | BindingFlags.NonPublic);
        private Utility.Json.IJsonHelper m_PreviousJson;
        private RSA m_Signer;
        private ContentPolicy m_Policy;
        private Downloads m_Downloads;
        private ContentStore m_Store;
        private string m_Root;

        [SetUp]
        public void SetUp()
        {
            Framework.MarkMainThread();
            m_PreviousJson = (Utility.Json.IJsonHelper)JsonField.GetValue(null);
            Utility.Json.SetJsonHelper(new DefaultJsonHelper());
            m_Signer = RSA.Create();
            m_Signer.KeySize = 2048;
            m_Policy = new ContentPolicy("iOS", "build1", new Version(2, 1), "live", m_Signer);
            m_Downloads = new Downloads();
            m_Root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
            m_Store = new ContentStore(m_Root, m_Policy);
        }

        [TearDown]
        public void TearDown()
        {
            Utility.Json.SetJsonHelper(m_PreviousJson);
            m_Signer.Dispose();
            m_Store.Dispose();
            Directory.Delete(m_Root, true);
        }

        private SignedContentCatalog Catalog(int version, Action<ContentCatalog> modify = null)
        {
            var catalog = new ContentCatalog
            {
                SchemaVersion = 1, ContentVersion = version, BuildCompatibilityId = "build1",
                MinClientVersion = "2.0", MaxClientVersion = "2.2", Manifest = new AssetManifest { Platform = "iOS" },
                Files = new List<ContentFile>()
            };
            void Add(string name, string content, bool optional, params string[] dependencies)
            {
                byte[] bytes = Encoding.UTF8.GetBytes(content);
                using var hash = SHA256.Create();
                string digest = BitConverter.ToString(hash.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
                m_Downloads.Files[digest] = bytes;
                catalog.Files.Add(new ContentFile { BundleName = name, Sha256 = digest, Optional = optional });
                catalog.Manifest.Bundles.Add(new BundleInfo { Name = name, Size = bytes.Length,
                    Dependencies = new List<string>(dependencies) });
                catalog.Manifest.Assets.Add(new AssetInfo { Name = name + version, BundleName = name });
            }
            Add("base", "base" + version, false);
            Add("shared", "same", true);
            Add("map", "level" + version, true, "shared");
            modify?.Invoke(catalog);
            var json = JsonUtility.ToJson(catalog);
            return new SignedContentCatalog
            {
                KeyId = "live", Json = json,
                Signature = Convert.ToBase64String(m_Signer.SignData(Encoding.UTF8.GetBytes(json),
                    HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1))
            };
        }

        private GameOperation Publish(int version) => m_Store.PublishAsync(Catalog(version), Cdn, m_Downloads, new[] { "map" });

        private void Restart()
        {
            m_Store.Dispose();
            m_Store = new ContentStore(m_Root, m_Policy);
        }

        private static async Task Expect<T>(GameOperation task) where T : Exception
        {
            try { await task; }
            catch (T) { return; }
            Assert.Fail("Expected " + typeof(T).Name);
        }

        [UnityTest, Explicit("Builds a temporary bundle and mounts its signed release.")]
        public System.Collections.IEnumerator SignedRelease_UsesDigestPathAndRealLoader()
        {
            string asset = "Assets/content-" + Guid.NewGuid().ToString("N") + ".txt";
            string build = Directory.CreateDirectory(Path.Combine(m_Root, "build")).FullName;
            try
            {
                File.WriteAllText(asset, "native content");
                AssetDatabase.ImportAsset(asset);
                var input = new AssetBundleBuild { assetBundleName = "base", assetNames = new[] { asset },
                    addressableNames = new[] { "base1" } };
                Assert.NotNull(BuildPipeline.BuildAssetBundles(build, new[] { input },
                    BuildAssetBundleOptions.UncompressedAssetBundle, EditorUserBuildSettings.activeBuildTarget));

                byte[] bytes = File.ReadAllBytes(Path.Combine(build, "base"));
                using var hash = SHA256.Create();
                string digest = BitConverter.ToString(hash.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
                m_Downloads.Files[digest] = bytes;
                var catalog = Catalog(1, c =>
                {
                    c.Files[0].Sha256 = digest;
                    c.Manifest.Bundles[0].Size = bytes.Length;
                });
                var publish = m_Store.PublishAsync(catalog, Cdn, m_Downloads);
                while (!publish.IsCompleted) yield return null;
                publish.GetAwaiter().GetResult();
                var loader = new AssetBundleLoader(new CoroutineManager(), bundleUnloadDelay: 0);
                using var version = m_Store.AcquireCurrentVersion();
                using var scope = version.CreateScope("match", loader);
                loader.ForceSynchronousLoad = true;
                Assert.IsFalse(loader.HasAsset("map1"));
                var text = scope.LoadAssetAsync<TextAsset>("base1").GetAwaiter().GetResult();
                Assert.AreEqual("native content", text.text);
                scope.Dispose();
                Assert.AreEqual(0, loader.LoadedBundleCount);
            }
            finally { AssetDatabase.DeleteAsset(asset); }
        }

        [Test]
        public async Task TrustAndCompatibilityAreCheckedBeforeNetworkOrPublication()
        {
            var tampered = Catalog(1);
            tampered.Json += " ";
            await Expect<InvalidDataException>(m_Store.PublishAsync(tampered, Cdn, m_Downloads));
            foreach (var modify in new Action<ContentCatalog>[] {
                c => c.Manifest.Platform = "Android", c => c.BuildCompatibilityId = "other",
                c => c.MinClientVersion = "2.3", c => c.MaxClientVersion = "2.0",
                c => c.Files[0].Sha256 = "../outside", c => c.Manifest.Bundles[0].Dependencies.Add("missing")
            })
                await Expect<InvalidDataException>(m_Store.PublishAsync(Catalog(1, modify), Cdn, m_Downloads));
            await Expect<ArgumentException>(m_Store.PublishAsync(Catalog(1), new Uri("http://example.invalid/"), m_Downloads));
            Assert.AreEqual(0, m_Downloads.Calls);
            Assert.AreEqual(0, m_Store.CurrentVersion);
        }

        [Test]
        public async Task OnDemand_ExpandsDependenciesAndReusesIdenticalBlobs()
        {
            var catalog = Catalog(1);
            await m_Store.PublishAsync(catalog, Cdn, m_Downloads);
            Assert.AreEqual(1, m_Downloads.Calls);
            await m_Store.PublishAsync(catalog, Cdn, m_Downloads, new[] { "map" });
            Assert.AreEqual(3, m_Downloads.Calls);
            await Publish(2);
            Assert.AreEqual(5, m_Downloads.Calls);
            Assert.AreEqual(26, m_Store.UsedBytes);
            Assert.AreEqual(0, m_Store.ReclaimableBytes);
            await Expect<InvalidDataException>(Publish(1));
            Restart();
            Assert.AreEqual(2, m_Store.CurrentVersion);
            m_Store.Rollback();
            Restart();
            Assert.AreEqual(1, m_Store.CurrentVersion);
        }

        [Test]
        public async Task InterruptedUpdate_CorruptionAndRestartKeepOriginalVersion()
        {
            await Publish(1);
            string index = Path.Combine(m_Root, "active.json");
            string original = File.ReadAllText(index);
            m_Downloads.FailAt = m_Downloads.Calls + 2;
            await Expect<IOException>(Publish(2));
            Assert.AreEqual(original, File.ReadAllText(index));
            File.WriteAllText(index + ".tmp", "torn");
            File.WriteAllText(Path.Combine(m_Root, "staging", "x.part"), "unfinished");
            Restart();
            Assert.AreEqual(1, m_Store.CurrentVersion);
            Assert.Greater(m_Store.ReclaimableBytes, 0);
            await m_Store.CleanupAsync();
            Assert.AreEqual(15, m_Store.UsedBytes);
            m_Downloads.Corrupt = true;
            await Expect<InvalidDataException>(Publish(2));
            Assert.AreEqual(original, File.ReadAllText(index));
            m_Downloads.Corrupt = false;
            await Publish(2);
            string digest = JsonUtility.FromJson<ContentCatalog>(Catalog(2).Json).Files[0].Sha256;
            File.WriteAllText(Path.Combine(m_Root, "blobs", digest + ".bundle"), "wrong");
            Restart();
            Assert.AreEqual(1, m_Store.CurrentVersion);
            await m_Store.CleanupAsync();
            Assert.AreEqual(15, m_Store.UsedBytes);
        }

        [Test]
        public async Task VersionScope_PinsAcrossTwoPublicationsAndProtectsRollback()
        {
            await Publish(1);
            var loader = new AssetBundleLoader(new CoroutineManager());
            using var version = m_Store.AcquireCurrentVersion();
            using var scope = version.CreateScope("match", loader);
            version.Dispose();
            await Publish(2);
            await Publish(3);
            Assert.IsTrue(loader.HasAsset("map1"));
            Assert.IsFalse(loader.HasAsset("map3"));
            Assert.AreEqual("1", scope.ContentVersion);
            var result = await m_Store.TrimAsync(0);
            Assert.AreEqual(37, result.OverBudgetBytes);
            using var next = m_Store.AcquireCurrentVersion();
            Assert.Throws<InvalidOperationException>(() => next.CreateScope("next", new AssetBundleLoader(new CoroutineManager())));
            await scope.ReleaseAsync();
            result = await m_Store.TrimAsync(0);
            Assert.AreEqual(11, result.FreedBytes);
            Assert.AreEqual(26, result.RemainingBytes);
            using var nextScope = next.CreateScope("next", new AssetBundleLoader(new CoroutineManager()));
            m_Store.Rollback();
            Assert.AreEqual("3", nextScope.ContentVersion);
            Assert.AreEqual(2, m_Store.CurrentVersion);
        }

        [Test]
        public async Task FailedActivationWrite_LeavesOldIndexAndAllowsRetryWithoutNetwork()
        {
            await Publish(1);
            string temp = Path.Combine(m_Root, "active.json.tmp");
            Directory.CreateDirectory(temp);
            try { await Expect<UnauthorizedAccessException>(Publish(2)); }
            finally { Directory.Delete(temp); }
            int calls = m_Downloads.Calls;
            Assert.AreEqual(1, m_Store.CurrentVersion);
            m_Store.Dispose();
            m_Store = await ContentStore.OpenAsync(m_Root, m_Policy);
            Assert.AreEqual(1, m_Store.CurrentVersion);
            await Publish(2);
            Assert.AreEqual(calls, m_Downloads.Calls);
            Assert.AreEqual(2, m_Store.CurrentVersion);
        }

        [Test]
        public async Task BudgetAndCancellationCannotPublishPartialContent()
        {
            await Publish(1);
            m_Store.BudgetBytes = 15;
            await Expect<IOException>(Publish(2));
            Assert.AreEqual(3, m_Downloads.Calls);
            m_Store.BudgetBytes = 0;
            using var cancel = new CancellationTokenSource();
            m_Downloads.DuringDownload = cancel.Cancel;
            await Expect<OperationCanceledException>(m_Store.PublishAsync(Catalog(2), Cdn, m_Downloads, null, cancel.Token));
            Assert.AreEqual(1, m_Store.CurrentVersion);
            Assert.AreEqual(15, m_Store.UsedBytes);
        }
    }
}
