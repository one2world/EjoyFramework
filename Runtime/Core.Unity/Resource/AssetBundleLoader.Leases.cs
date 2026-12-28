using System;
using System.Collections;
using System.Collections.Generic;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Resource;

namespace EjoyFramework.Core.Unity.Resource
{
    public sealed partial class AssetBundleLoader : IBundleProvider
    {
        private sealed class Pin : IDisposable
        {
            private AssetBundleLoader m_Owner;
            private readonly List<BundleHandle> m_Refs;
            internal Pin(AssetBundleLoader owner, List<BundleHandle> refs)
            {
                m_Owner = owner;
                m_Refs = refs;
            }

            public void Dispose()
            {
                var owner = m_Owner;
                m_Owner = null;
                owner?.ReleaseBundleRefs(m_Refs);
            }
        }

        public GameOperation<IDisposable> PinBundleAsync(string name, IProgress<float> progress)
        {
            if (!m_Initialized || !m_BundleByName.TryGetValue(name, out var info))
                throw new InvalidOperationException("Unknown bundle: " + name);
            var source = new OperationSource<IDisposable>();
            if (!m_Coroutine.Run(PinRoutine(info, progress, source), CoroutineTag, this).IsValid)
                source.TrySetException(new InvalidOperationException("Could not start bundle acquisition."));
            return source.Operation;
        }

        private IEnumerator PinRoutine(BundleInfo info, IProgress<float> progress, OperationSource<IDisposable> source)
        {
            var refs = new List<BundleHandle>();
            void Report(float value)
            {
                try { progress?.Report(value); }
                catch (Exception error) { FrameworkLog.Error("Bundle progress callback threw: {0}", error); }
            }
            yield return EnsureBundleLoadedRoutine(info, refs, Report);
            if (refs.Count == 0 || refs[refs.Count - 1].Info != info)
            {
                ReleaseBundleRefs(refs);
                source.TrySetException(new InvalidOperationException("Failed to pin bundle: " + info.Name));
                yield break;
            }
            Report(1f);
            source.TrySetResult(new Pin(this, refs));
        }

        public string GetBundleName(string asset) =>
            m_Initialized && m_AssetByName.TryGetValue(asset, out var info) ? info.BundleName : null;

        public bool ContainsAsset(string bundle, string asset) => bundle == GetBundleName(asset);

        public bool DependsOn(string bundle, string dependency)
        {
            var visited = new HashSet<string>(StringComparer.Ordinal);
            bool Visit(string name)
            {
                if (!visited.Add(name) || !m_BundleByName.TryGetValue(name, out var info) ||
                    info.Dependencies == null) return false;
                foreach (var child in info.Dependencies)
                    if (child == dependency || Visit(child)) return true;
                return false;
            }
            return m_Initialized && Visit(bundle);
        }

        public void GetBundleSnapshots(List<BundleSnapshot> results)
        {
            results.Clear();
            foreach (var pair in m_LoadedBundles)
            {
                var h = pair.Value;
                results.Add(new BundleSnapshot(pair.Key, h.Info.Size, h.RefCount, h.Readers, h.Waiters, false,
                    h.RefCount == 0 && !m_Budget.IsEnabled));
            }
            foreach (var pair in m_LoadingBundles)
                results.Add(new BundleSnapshot(pair.Key, m_BundleByName[pair.Key].Size, 0, 1, pair.Value.Waiters, true));
        }
    }
}
