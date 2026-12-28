using System;
using System.Collections.Generic;
using System.Threading;
using EjoyFramework.Core.Scheduling;

namespace EjoyFramework.Core.Resource
{
    /// <summary>Optional loader capability. The returned pin owns the entire dependency closure.</summary>
    public interface IBundleProvider
    {
        GameOperation<IDisposable> PinBundleAsync(string name, IProgress<float> progress);
        bool ContainsAsset(string bundle, string asset);
        void GetBundleSnapshots(List<BundleSnapshot> results);
        bool DependsOn(string bundle, string dependency);
        string GetBundleName(string asset);
    }

    public readonly struct BundleSnapshot
    {
        public readonly string Name;
        public readonly long SizeBytes;
        public readonly int References, Readers, Waiters;
        public readonly bool IsLoading, PendingUnload;
        public BundleSnapshot(string name, long sizeBytes, int references, int readers, int waiters, bool loading, bool pendingUnload = false)
        {
            Name = name;
            SizeBytes = sizeBytes;
            References = references;
            Readers = readers;
            Waiters = waiters;
            IsLoading = loading;
            PendingUnload = pendingUnload;
        }
    }

    public readonly struct ResourceOwnerInfo
    {
        public readonly long ScopeId;
        public readonly string ScopePath, AssetName, BundleName, ContentVersion;
        public readonly int RequestId;
        public readonly float Progress;
        public readonly bool IsDependency, PendingRelease;
        public readonly double AgeSeconds;
        internal ResourceOwnerInfo(ResourceScope scope, IAssetLoadHandle handle, string bundle,
            bool dependency, bool pending, double started)
        {
            ScopeId = scope.Id;
            ScopePath = scope.Path;
            ContentVersion = scope.ContentVersion;
            AssetName = handle?.AssetName;
            RequestId = handle?.Id ?? 0;
            Progress = handle?.Progress ?? scope.BundleProgress;
            BundleName = bundle;
            IsDependency = dependency;
            PendingRelease = pending;
            AgeSeconds = Utility.Timestamp.Seconds - started;
        }
    }

    public static class ResourceScopeExtensions
    {
        public static ResourceScope CreateScope(this IResourceManager resources, string name)
            => new ResourceScope(resources, name);

        // Register on the owner thread. CancellationToken callbacks may run on any thread.
        public static CancellationTokenRegistration RegisterMainThreadCancellation(
            this CancellationToken token, Action cancel)
        {
            if (!token.CanBeCanceled) return default;
            var target = new CancellationTarget(SynchronizationContext.Current);
            return token.Register(() => target.Invoke(cancel));
        }
    }

    internal readonly struct CancellationTarget
    {
        private static readonly SendOrPostCallback s_Invoke = state => ((Action)state)();
        private readonly int m_Owner;
        private readonly SynchronizationContext m_Context;
        private readonly IMainThreadDispatcher m_Dispatcher;

        internal CancellationTarget(SynchronizationContext context)
        {
            m_Owner = Thread.CurrentThread.ManagedThreadId;
            m_Context = context?.GetType() == typeof(SynchronizationContext) ? null : context;
            m_Dispatcher = m_Context == null ? Framework.GetModule<IMainThreadDispatcher>() : null;
        }

        internal void Invoke(Action cancel)
        {
            if (Thread.CurrentThread.ManagedThreadId == m_Owner) cancel();
            else if (m_Context != null) m_Context.Post(s_Invoke, cancel);
            else m_Dispatcher.Post(cancel);
        }
    }

    /// <summary>Main-thread lifetime tree. Assets returned to callers are borrowed until release.</summary>
    public sealed class ResourceScope : IDisposable
    {
        private static long s_NextId;
        private readonly IResourceManager m_Resources;
        private readonly IBundleProvider m_Provider;
        private readonly ResourceScope m_Parent;
        private readonly List<ResourceScope> m_Children = new List<ResourceScope>();
        private readonly List<Entry> m_Entries = new List<Entry>();
        private readonly double m_Started = Utility.Timestamp.Seconds;
        private readonly string m_Bundle;
        private OperationSource<IDisposable> m_Pin;
        private OperationSource<bool> m_Release;
        private readonly Action m_OnReleased;
        private Action m_BeforeRelease;

        private sealed class Entry
        {
            public IAssetLoadHandle Handle;
            public double Started = Utility.Timestamp.Seconds;
            public GameOperation Drained => Handle is ResourceManager.AssetLoadHandle h ? h.Drained : GameOperation.Completed;
        }

        internal ResourceScope(IResourceManager resources, string name, ResourceScope parent = null,
            string bundle = null, string version = null, Action onReleased = null)
        {
            Framework.EnsureMainThread(nameof(ResourceScope));
            if (string.IsNullOrWhiteSpace(name)) throw new ArgumentException("Scope name required.", nameof(name));
            m_Resources = resources ?? throw new ArgumentNullException(nameof(resources));
            m_Provider = (resources as ResourceManager)?.Loader as IBundleProvider ?? resources as IBundleProvider;
            m_Parent = parent;
            m_Bundle = bundle;
            m_OnReleased = onReleased;
            ContentVersion = parent?.ContentVersion ?? version;
            Path = parent == null ? name : parent.Path + "/" + name;
            parent?.m_Children.Add(this);
        }

        public long Id { get; } = Interlocked.Increment(ref s_NextId);
        public string Path { get; }
        public string ContentVersion { get; }
        public bool IsDisposed => m_Release != null;
        internal float BundleProgress { get; private set; }
        private sealed class BundleProgressObserver : IProgress<float>
        {
            private readonly ResourceScope m_Scope;
            private readonly IProgress<float> m_Progress;
            internal BundleProgressObserver(ResourceScope scope, IProgress<float> progress)
            {
                m_Scope = scope;
                m_Progress = progress;
            }

            public void Report(float value)
            {
                if (m_Scope.IsDisposed) return;
                m_Scope.BundleProgress = value;
                m_Progress?.Report(value);
            }
        }

        private void EnsureOpen()
        {
            Framework.EnsureMainThread(nameof(ResourceScope));
            if (IsDisposed) throw new ObjectDisposedException(Path);
        }

        public ResourceScope CreateChild(string name)
        {
            EnsureOpen();
            return new ResourceScope(m_Resources, name, this);
        }

        /// <summary>Detach the consumer before its borrowed assets are unloaded, including parent teardown.</summary>
        public ResourceScope CreateChild(string name, Action beforeRelease)
        {
            var child = CreateChild(name);
            child.m_BeforeRelease = beforeRelease;
            return child;
        }

        public IAssetLoadHandle LoadAsset(string name, Type type = null, int priority = 0)
        {
            EnsureOpen();
            if (m_Bundle != null && !m_Provider.ContainsAsset(m_Bundle, name))
                throw new ArgumentException("Asset is not in bundle " + m_Bundle, nameof(name));
            var handle = m_Resources.LoadAssetWithHandle(name, type, priority, this);
            if (IsDisposed)
            {
                if (handle.Status == LoadAssetStatus.Done) m_Resources.UnloadAsset(handle.Asset);
                else handle.Cancel();
                throw new ObjectDisposedException(Path);
            }
            m_Entries.Add(new Entry { Handle = handle });
            return handle;
        }

        /// <summary>Move an already delivered reference without unloading and reacquiring it.</summary>
        public void TransferTo(IAssetLoadHandle handle, ResourceScope destination)
        {
            EnsureOpen();
            if (destination == null) throw new ArgumentNullException(nameof(destination));
            destination.EnsureOpen();
            if (!ReferenceEquals(m_Resources, destination.m_Resources))
                throw new InvalidOperationException("Cannot move a reference across resource managers.");
            int index = m_Entries.FindIndex(entry => ReferenceEquals(entry.Handle, handle));
            if (index < 0 || handle.Status != LoadAssetStatus.Done)
                throw new InvalidOperationException("Transfer requires a delivered reference owned by this scope.");
            destination.m_Entries.Add(m_Entries[index]);
            m_Entries.RemoveAt(index);
        }

        public GameOperation<T> LoadAssetAsync<T>(string name, CancellationToken cancellationToken = default,
            int priority = 0) where T : class
        {
            if (cancellationToken.IsCancellationRequested) return GameOperation.FromCanceled<T>(cancellationToken);
            var handle = LoadAsset(name, typeof(T), priority);
            if (handle.Status == LoadAssetStatus.Done && !cancellationToken.IsCancellationRequested && handle.Asset is T asset)
                return GameOperation.FromResult(asset);

            var source = new OperationSource<T>();
            Observe(handle, cancellationToken, new AssetCompletion<T>(source));
            return source.Operation;
        }

        /// <summary>Await once. The scope retains the asset until release, just as for LoadAssetAsync.</summary>
        public SingleUseOperation<T> LoadAssetOnceAsync<T>(string name, CancellationToken cancellationToken = default,
            int priority = 0) where T : class
        {
            if (cancellationToken.IsCancellationRequested)
            {
                var canceled = SingleUseSource<T>.Rent();
                canceled.TrySetCanceled(cancellationToken);
                return canceled.Operation;
            }
            var handle = LoadAsset(name, typeof(T), priority);
            if (handle.Status == LoadAssetStatus.Done && !cancellationToken.IsCancellationRequested && handle.Asset is T asset)
                return SingleUseOperation<T>.FromResult(asset);

            var source = SingleUseSource<T>.Rent();
            Observe(handle, cancellationToken, new AssetCompletion<T>(source));
            return source.Operation;
        }

        // Select the result lifetime once. Both paths share exactly one handle and cancellation subscription.
        private readonly struct AssetCompletion<T>
        {
            private readonly OperationSource<T> m_Shared;
            private readonly SingleUseSource<T> m_Once;

            internal AssetCompletion(OperationSource<T> shared) { m_Shared = shared; m_Once = default; }
            internal AssetCompletion(SingleUseSource<T> once) { m_Once = once; m_Shared = null; }
            internal void Abandon() { if (m_Shared == null) m_Once.TryAbandon(); }
            internal void Cancel(CancellationToken token)
            {
                if (m_Shared != null) m_Shared.SetCanceled(token);
                else m_Once.TrySetCanceled(token);
            }
            internal void Succeed(T value)
            {
                if (m_Shared != null) m_Shared.SetResult(value);
                else m_Once.TrySetResult(value);
            }
            internal void Fail(Exception error)
            {
                if (m_Shared != null) m_Shared.SetException(error);
                else m_Once.TrySetException(error);
            }
        }

        private void Observe<T>(IAssetLoadHandle handle, CancellationToken token, AssetCompletion<T> source) where T : class
        {
            var observer = ReferencePool.Operations<AssetObserver<T>>.Rent(out var pool);
            observer.Pool = pool;
            try { observer.Bind(this, source, handle, token); }
            catch
            {
                observer.Unbind(handle);
                source.Abandon();
                throw;
            }
        }

        private sealed class AssetObserver<T> : IReference where T : class
        {
            private static readonly Action<object> s_Cancel = state => ((AssetObserver<T>)state).Cancel();
            private readonly Action<IAssetLoadHandle> m_Complete;
            private ResourceScope m_Owner;
            internal ReferencePool.ReferenceCollection Pool;
            private AssetCompletion<T> m_Source;
            private CancellationToken m_Token;
            private CancellationTokenRegistration m_Registration;
            private CancellationTarget m_Target;
            private IAssetLoadHandle m_Handle;

            public AssetObserver() => m_Complete = Complete;

            internal void Bind(ResourceScope owner, AssetCompletion<T> source, IAssetLoadHandle handle, CancellationToken token)
            {
                m_Owner = owner;
                m_Source = source;
                m_Token = token;
                if (token.CanBeCanceled)
                {
                    m_Handle = handle;
                    m_Target = new CancellationTarget(SynchronizationContext.Current);
                    m_Registration = token.Register(s_Cancel, this);
                }
                handle.Completed += m_Complete;
            }

            // Only post the original handle. The observer may be reused before the owner pumps the queue.
            private void Cancel() => m_Target.Invoke(m_Handle.Cancel);

            internal void Unbind(IAssetLoadHandle handle)
            {
                handle.Completed -= m_Complete;
                m_Registration.Dispose();
                Pool.Release(this);
            }

            private void Complete(IAssetLoadHandle handle)
            {
                var owner = m_Owner;
                var source = m_Source;
                var token = m_Token;
                Unbind(handle);

                if (token.IsCancellationRequested && handle.Status == LoadAssetStatus.Done && !owner.IsDisposed)
                {
                    for (int i = owner.m_Entries.Count - 1; i >= 0; i--)
                        if (ReferenceEquals(owner.m_Entries[i].Handle, handle)) owner.m_Entries.RemoveAt(i);
                    owner.m_Resources.UnloadAsset(handle.Asset);
                    source.Cancel(token);
                }
                else if (owner.IsDisposed || handle.Status == LoadAssetStatus.Cancelled)
                    source.Cancel(token);
                else if (handle.Status == LoadAssetStatus.Done && handle.Asset is T typed)
                    source.Succeed(typed);
                else source.Fail(new FrameworkException(handle.ErrorMessage ?? "Unexpected asset type: " + handle.AssetName));
            }

            public void Clear()
            {
                Pool = null;
                m_Owner = null;
                m_Source = default;
                m_Handle = null;
                m_Target = default;
                m_Token = default;
                m_Registration = default;
            }
        }

        public async GameOperation<BundleLease> AcquireBundleAsync(string name, CancellationToken cancellationToken = default,
            IProgress<float> progress = null)
        {
            EnsureOpen();
            cancellationToken.ThrowIfCancellationRequested();
            if (m_Provider == null) throw new NotSupportedException("The current loader does not support bundles.");
            var child = new ResourceScope(m_Resources, name, this, name);
            try
            {
                using var registration = cancellationToken.RegisterMainThreadCancellation(child.Dispose);
                // The coroutine can report progress synchronously, including a reentrant parent release.
                var pin = new OperationSource<IDisposable>();
                child.m_Pin = pin;
                try { pin.SetResult(await m_Provider.PinBundleAsync(name, new BundleProgressObserver(child, progress))); }
                catch (Exception error) { pin.SetException(error); }
                await child.m_Pin.Operation;
                if (child.IsDisposed || cancellationToken.IsCancellationRequested)
                    throw new OperationCanceledException(cancellationToken);
                return new BundleLease(child);
            }
            catch
            {
                child.Dispose();
                throw;
            }
        }

        public void GetBundleSnapshots(List<BundleSnapshot> results)
        {
            results.Clear();
            m_Provider?.GetBundleSnapshots(results);
        }

        public void GetResourceOwners(string bundle, List<ResourceOwnerInfo> results)
        {
            results.Clear();
            Collect(bundle, false, results);
        }

        public void GetPendingReleases(List<ResourceOwnerInfo> results)
        {
            results.Clear();
            Collect(null, true, results);
        }

        private void Collect(string filter, bool pendingOnly, List<ResourceOwnerInfo> results)
        {
            if (m_Release?.Operation.IsCompleted == true) return;
            void Add(IAssetLoadHandle handle, string owner, bool pending, double started)
            {
                if (pendingOnly && !pending) return;
                bool indirect = filter != null && filter != owner;
                if (indirect && (owner == null || !m_Provider.DependsOn(owner, filter))) return;
                results.Add(new ResourceOwnerInfo(this, handle, owner, indirect, pending, started));
            }
            if (m_Bundle != null) Add(null, m_Bundle, IsDisposed, m_Started);
            foreach (var entry in m_Entries)
            {
                var h = entry.Handle;
                bool draining = !entry.Drained.IsCompleted;
                if (draining || (!IsDisposed && (h.Status == LoadAssetStatus.Done || !h.IsDone)))
                    Add(h, m_Provider?.GetBundleName(h.AssetName), draining, entry.Started);
            }
            foreach (var child in m_Children) child.Collect(filter, pendingOnly, results);
        }

        public void Dispose() => _ = ReleaseAsync();

        public GameOperation ReleaseAsync()
        {
            Framework.EnsureMainThread(nameof(ReleaseAsync));
            if (m_Release != null) return m_Release.Operation;
            m_Release = new OperationSource<bool>(deferContinuations: true);
            var detach = m_BeforeRelease;
            m_BeforeRelease = null;
            try { detach?.Invoke(); }
            catch (Exception ex) { FrameworkLog.Error("Resource scope detach failed: {0}", ex); }
            _ = DrainAsync();
            return m_Release.Operation;
        }

        private async GameOperation DrainAsync()
        {
            try
            {
                List<GameOperation> pending = null;
                if (m_Children.Count != 0)
                    foreach (var child in m_Children.ToArray())
                        (pending ??= new List<GameOperation>()).Add(child.ReleaseAsync());
                foreach (var entry in m_Entries)
                {
                    var handle = entry.Handle;
                    if (!handle.IsDone) handle.Cancel();
                    if (handle.Status == LoadAssetStatus.Done) m_Resources.UnloadAsset(handle.Asset);
                    if (!entry.Drained.IsCompleted) (pending ??= new List<GameOperation>()).Add(entry.Drained);
                }
                if (pending != null) await GameOperation.Drain(pending);
                if (m_Pin != null)
                {
                    IDisposable pin = null;
                    try { pin = await m_Pin.Operation; }
                    catch { /* Acquisition reports the failure. No pin was acquired. */ }
                    pin?.Dispose();
                }
                m_Entries.Clear();
                m_Parent?.m_Children.Remove(this);
                m_OnReleased?.Invoke();
                m_Release.TrySetResult(true);
            }
            catch (Exception error) { m_Release.TrySetException(error); }
        }
    }

    public sealed class BundleLease : IDisposable
    {
        private readonly ResourceScope m_Scope;
        internal BundleLease(ResourceScope scope) => m_Scope = scope;
        public GameOperation<T> LoadAssetAsync<T>(string name, CancellationToken cancellationToken = default,
            int priority = 0) where T : class => m_Scope.LoadAssetAsync<T>(name, cancellationToken, priority);
        public SingleUseOperation<T> LoadAssetOnceAsync<T>(string name, CancellationToken cancellationToken = default,
            int priority = 0) where T : class => m_Scope.LoadAssetOnceAsync<T>(name, cancellationToken, priority);
        public GameOperation ReleaseAsync() => m_Scope.ReleaseAsync();
        public void Dispose() => m_Scope.Dispose();
    }
}
