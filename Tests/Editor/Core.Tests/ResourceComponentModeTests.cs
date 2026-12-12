using System.Collections;
using System.IO;
using UnityEngine.TestTools;
using System.Reflection;
using EjoyFramework.Core;
using EjoyFramework.Core.Resource;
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
