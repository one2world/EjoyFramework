//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Resource;
using NUnit.Framework;

namespace EjoyFramework.Tests
{
    public sealed class ResourceForceSyncAndObserverTests
    {
        private sealed class ToggleSyncLoader : IResourceLoader, ISynchronousResourceLoader
        {
            public bool ForceSynchronousLoad { get; set; }
            public bool IsSynchronousExecution => ForceSynchronousLoad;
            public bool RequiresManifest => false;
            public bool IsInitialized { get; private set; }
            public int LoadedBundleCount => 0;
            public int LoadedAssetCount { get; private set; }
            public int LoadingTaskCount => m_Deferred.Count;

            private IResourceDiagnosticObserver m_Observer;
            private readonly List<(string Name, LoadAssetCallbacks Cb, object Ud)> m_Deferred =
                new List<(string, LoadAssetCallbacks, object)>();

            public void SetDiagnosticObserver(IResourceDiagnosticObserver observer) => m_Observer = observer;

            public void Initialize(string ro, string rw, string v, AssetManifest m, Action onComplete, Action<string> onFailure)
            {
                IsInitialized = true;
                onComplete?.Invoke();
            }

            public bool HasAsset(string assetName) => true;

            public void LoadAssetAsync(string assetName, Type assetType, int priority, LoadAssetCallbacks callbacks, object userData)
            {
                if (ForceSynchronousLoad)
                {
                    LoadedAssetCount++;
                    object obj = "sync:" + assetName;
                    m_Observer?.OnAssetLoaded(assetName, obj, "bundle_a", 1, false, true);
                    callbacks.LoadAssetSuccessCallback?.Invoke(assetName, obj, 0f, userData);
                }
                else
                {
                    m_Deferred.Add((assetName, callbacks, userData));
                }
            }

            public void FlushAsync()
            {
                var copy = m_Deferred.ToArray();
                m_Deferred.Clear();
                foreach (var item in copy)
                {
                    LoadedAssetCount++;
                    object obj = "async:" + item.Name;
                    m_Observer?.OnAssetLoaded(item.Name, obj, "bundle_a", 1, false, false);
                    item.Cb.LoadAssetSuccessCallback?.Invoke(item.Name, obj, 0.01f, item.Ud);
                }
            }

            public void LoadSceneAsync(string s, int p, Action<float> op, Action<string> os, Action<string, string> of, object ud) => os?.Invoke(s);
            public void UnloadSceneAsync(string s, Action<string> os, Action<string, string> of, object ud) => os?.Invoke(s);
            public void UnloadAsset(object asset)
            {
                LoadedAssetCount = Math.Max(0, LoadedAssetCount - 1);
                m_Observer?.OnAssetUnloaded(asset?.ToString() ?? "", asset, "bundle_a", 0);
            }
            public void UnloadUnusedAssets(bool gc) => m_Observer?.OnUnloadUnusedAssets(gc);
            public void Shutdown() => IsInitialized = false;
        }

        private sealed class RecordingObserver : IResourceDiagnosticObserver
        {
            public readonly List<(string Name, bool Sync, bool IsBatch)> Entered = new List<(string, bool, bool)>();
            public int PinEvents;
            public int UnpinEvents;
            public int CacheHits;

            public void OnLoadRequestEnter(long seq, string assetName, Type assetType, bool isSync, object userData) =>
                Entered.Add((assetName, isSync, userData is AssetBatch.BatchRequestMarker));
            public void OnLoadRequestExit(long seq, string assetName, bool completedSynchronously) { }
            public void OnLoadRequestCompleted(long seq, string assetName, object asset, bool succeeded, LoadResourceStatus status, string err) { }
            public void OnBundleLoaded(string b, string h, long sz, IReadOnlyList<string> deps, object bo, bool sync) { }
            public void OnBundleUnloaded(string b, object bo, bool unloadAll) { }
            public void OnAssetLoaded(string a, object ao, string b, int rc, bool cache, bool sync) { }
            public void OnAssetUnloaded(string a, object ao, string b, int rc) { }
            public void OnBatchPinned(int v, string a, object ao, int pc) => PinEvents++;
            public void OnBatchUnpinned(int v, string a, object ao, int pc) => UnpinEvents++;
            public void OnCacheAccessed(string a, object ao, bool hit) { if (hit) CacheHits++; }
            public void OnUnloadUnusedAssets(bool gc) { }
        }

        private static IResourceManager CreateRealResourceManager()
        {
            Type t = typeof(IResourceManager).Assembly.GetType("EjoyFramework.Core.Resource.ResourceManager");
            return (IResourceManager)Activator.CreateInstance(t, true);
        }

        [Test]
        public void ForceSynchronousLoad_Switch_BypassesQueueAndNotifiesObserver()
        {
            var rm = CreateRealResourceManager();
            var loader = new ToggleSyncLoader();
            var observer = new RecordingObserver();

            rm.MaxConcurrentRequests = 1;
            rm.SetLoader(loader);
            rm.SetDiagnosticObserver(observer);
            rm.InitializeAsync(null, null, null);

            Assert.That(rm.ForceSynchronousLoad, Is.False);
            Assert.That(rm.IsSynchronousExecution, Is.False);

            // Async mode: 2nd request queues behind MaxConcurrentRequests=1
            var h1 = rm.LoadAssetWithHandle("a1");
            var h2 = rm.LoadAssetWithHandle("a2");
            Assert.That(h1.IsDone, Is.False);
            Assert.That(rm.QueuedRequestCount, Is.EqualTo(1));
            loader.FlushAsync();
            loader.FlushAsync();
            Assert.That(h1.IsDone && h2.IsDone, Is.True);

            // Switch ON ForceSynchronousLoad -> synchronous completion + AssetBatch Pin/Hit/Unpin
            rm.ForceSynchronousLoad = true;
            Assert.That(rm.IsSynchronousExecution, Is.True);
            Assert.That(loader.ForceSynchronousLoad, Is.True);

            AssetBatch batch = rm.CreateAssetBatch().Add("p1").Add("p2");
            batch.Start();
            Assert.That(batch.IsDone, Is.True);
            Assert.That(observer.PinEvents, Is.EqualTo(2));

            string cached = rm.GetCachedAsset<string>("p1");
            Assert.That(cached, Is.EqualTo("sync:p1"));
            Assert.That(observer.CacheHits, Is.EqualTo(1));

            batch.Release();
            Assert.That(observer.UnpinEvents, Is.EqualTo(2));
        }
    }
}
