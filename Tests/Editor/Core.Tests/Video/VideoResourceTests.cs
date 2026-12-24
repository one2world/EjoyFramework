using EjoyFramework.Core.Resource;
using EjoyFramework.Core.Unity;
using EjoyFramework.Tests.TestSupport;
using NUnit.Framework;
using UnityEngine;
using UnityEngine.Video;

namespace EjoyFramework.Tests
{
    public class VideoResourceTests
    {
        [Test]
        public void ReplaceAndParentReleaseCancelOnlyOwnedHandles()
        {
            var resources = new MockResourceManager { Async = true };
            using var parent = resources.CreateScope("cinematic");
            var obj = new GameObject("video test");
            var output = new RenderTexture(16, 16, 0);
            try
            {
                using var helper = new UnityVideoPlayerHelper(obj.AddComponent<VideoPlayer>(), output, parent);
                int errors = 0;
                helper.ErrorOccurred += (_, __) => errors++;
                helper.Play("asset://intro", false);
                helper.Play("asset://other", false);
                Assert.AreEqual("other", resources.LastAssetName);
                Assert.AreEqual(LoadAssetStatus.Cancelled, resources.PendingHandlesView[0].Status);
                Assert.AreEqual(0, errors);
                parent.Dispose();
                Assert.AreEqual(LoadAssetStatus.Cancelled, resources.PendingHandlesView[1].Status);
                Assert.AreEqual(1, errors);
                helper.Dispose();
                Assert.AreEqual(1, errors);
            }
            finally { Object.DestroyImmediate(obj); Object.DestroyImmediate(output); }
        }
    }
}
