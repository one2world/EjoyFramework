using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Resource;

namespace EjoyFramework.Core.Patch
{
    /// <summary>Optional transport extension for bounded, cancellable downloads.</summary>
    public interface IContentDownloadHelper : IDownloadHelper
    {
        GameOperation DownloadFileAsync(string url, string destination, long sizeBytes,
            Action<float> progress, CancellationToken cancellationToken);
    }

    /// <summary>
    /// Main-thread coordinator for one dedicated content directory. Open after JSON initialization.
    /// The active selection and rollback selection are published in one atomic replacement.
    /// </summary>
    public sealed partial class ContentStore : IDisposable, IContentCache
    {
        [Serializable]
        private sealed class Index
        {
            public ContentSelection Current;
            public ContentSelection Previous;
        }

        private static readonly BackgroundWorkQueue s_FileWork = new BackgroundWorkQueue(2, 128);

        private readonly ContentPolicy m_Policy;
        private readonly string m_IndexPath, m_Staging, m_Blobs;
        private readonly FileStream m_Lock;
        private readonly HashSet<ContentVersionLease> m_Leases = new HashSet<ContentVersionLease>();
        private readonly int m_Owner = Thread.CurrentThread.ManagedThreadId;
        private ContentRelease m_Current, m_Previous;
        private bool m_Busy, m_Disposed, m_Mounted;

        public long CurrentVersion => m_Current?.Version ?? 0;
        public long PreviousVersion => m_Previous?.Version ?? 0;

        /// <summary>Verifies installed files synchronously. Prefer OpenAsync in a player.</summary>
        public ContentStore(string root, ContentPolicy policy) : this(root, policy, true) { }

        /// <summary>Verify blob bytes off the main thread, retaining the owner context for publication.</summary>
        public static async GameOperation<ContentStore> OpenAsync(string root, ContentPolicy policy,
            CancellationToken cancellationToken = default)
        {
            cancellationToken.ThrowIfCancellationRequested();
            var store = new ContentStore(root, policy, false);
            try
            {
                await s_FileWork.Run(() => store.ValidateInstalled(cancellationToken), cancellationToken);
                store.Recover();
                return store;
            }
            catch { store.m_Lock.Dispose(); throw; }
        }

        private ContentStore(string root, ContentPolicy policy, bool verifyNow)
        {
            m_Policy = policy ?? throw new ArgumentNullException(nameof(policy));
            root = Path.GetFullPath(root);
            m_Blobs = Directory.CreateDirectory(Path.Combine(root, "blobs")).FullName;
            m_Staging = Directory.CreateDirectory(Path.Combine(root, "staging")).FullName;
            m_IndexPath = Path.Combine(root, "active.json");
            m_Lock = File.Open(Path.Combine(root, "store.lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            try
            {
                if (!File.Exists(m_IndexPath)) return;
                var index = Utility.Json.ToObject<Index>(File.ReadAllText(m_IndexPath));
                m_Current = Restore(index.Current);
                m_Previous = Restore(index.Previous);
                if (verifyNow)
                {
                    ValidateInstalled(CancellationToken.None);
                    Recover();
                }
            }
            catch
            {
                m_Lock.Dispose();
                throw;
            }
        }

        private void ValidateInstalled(CancellationToken cancellationToken)
        {
            if (m_Current != null && !Complete(m_Current, cancellationToken)) m_Current = null;
            if (m_Previous != null && !Complete(m_Previous, cancellationToken)) m_Previous = null;
        }

        private void Recover()
        {
            if (m_Current == null && m_Previous != null) Commit(m_Previous, null);
        }

        private ContentRelease Restore(ContentSelection selection)
        {
            if (string.IsNullOrEmpty(selection?.Catalog?.Json)) return null;
            try
            {
                return new ContentRelease(m_Policy, selection);
            }
            catch (Exception e) when (e is InvalidDataException || e is FormatException ||
                e is CryptographicException || e is FrameworkException)
            {
                FrameworkLog.Warning("Rejected installed content: {0}", e.Message);
                return null;
            }
        }

        private void EnsureOwner()
        {
            if (Thread.CurrentThread.ManagedThreadId != m_Owner) throw new InvalidOperationException("Use the content store on its owner thread.");
            if (m_Disposed) throw new ObjectDisposedException(nameof(ContentStore));
        }

        private void Begin()
        {
            EnsureOwner();
            if (m_Busy) throw new InvalidOperationException("Another content operation is running.");
            m_Busy = true;
        }

        public void Dispose()
        {
            if (m_Disposed) return;
            EnsureOwner();
            if (m_Busy || m_Leases.Count != 0) throw new InvalidOperationException("Finish pending work and release content leases first.");
            m_Disposed = true;
            m_Lock.Dispose();
        }

        /// <summary>Acquires a stable release. Publishing newer versions never retargets this lease.</summary>
        public ContentVersionLease AcquireCurrentVersion()
        {
            EnsureOwner();
            if (m_Current == null) throw new InvalidOperationException("No verified release installed.");
            var lease = new ContentVersionLease(this, m_Current);
            m_Leases.Add(lease);
            return lease;
        }

        internal void Release(ContentVersionLease lease)
        {
            EnsureOwner();
            m_Leases.Remove(lease);
        }

        internal ResourceScope Mount(ContentRelease release, string name, IResourceLoader loader)
        {
            EnsureOwner();
            if (m_Mounted) throw new InvalidOperationException("Drain the previous content scope before mounting another.");
            if (loader == null || loader.IsInitialized) throw new ArgumentException("Provide an unused loader.", nameof(loader));
            var resources = new ResourceManager();
            var pin = new ContentVersionLease(this, release);
            m_Leases.Add(pin);
            m_Mounted = true;
            void Close()
            {
                resources.Shutdown();
                m_Mounted = false;
                pin.Dispose();
            }
            try
            {
                resources.SetReadWritePath(m_Blobs);
                resources.SetMode(ResourceMode.AssetBundle);
                resources.SetLoader(loader);
                string failure = null;
                resources.InitializeAsync(release.Manifest, null, error => failure = error);
                if (!resources.IsInitialized)
                    throw new InvalidOperationException(failure ?? "Content loader must initialize its index synchronously.");
                return new ResourceScope(resources, name, version: release.Version.ToString(), onReleased: Close);
            }
            catch { Close(); throw; }
        }

        public async GameOperation PublishAsync(SignedContentCatalog catalog, Uri baseUri, IDownloadHelper download,
            IEnumerable<string> optionalRoots = null, CancellationToken cancellationToken = default,
            IProgress<float> progress = null)
        {
            Begin();
            try
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (baseUri == null || !baseUri.IsAbsoluteUri || baseUri.Scheme != Uri.UriSchemeHttps ||
                    baseUri.UserInfo.Length != 0 || baseUri.Query.Length != 0 || baseUri.Fragment.Length != 0)
                    throw new ArgumentException("An HTTPS directory URL is required.", nameof(baseUri));
                if (catalog == null) throw new ArgumentNullException(nameof(catalog));
                var selection = new ContentSelection
                {
                    Catalog = new SignedContentCatalog { KeyId = catalog.KeyId, Json = catalog.Json, Signature = catalog.Signature },
                    OptionalRoots = optionalRoots == null ? Array.Empty<string>() : new List<string>(optionalRoots).ToArray()
                };
                var next = new ContentRelease(m_Policy, selection);
                bool sameVersion = next.Version == CurrentVersion;
                if (next.Version < CurrentVersion || (sameVersion && selection.Catalog.Json != m_Current.Selection.Catalog.Json))
                    throw new InvalidDataException("Refusing stale or conflicting content version.");

                long required = 0;
                var pending = new List<KeyValuePair<string, long>>();
                foreach (var pair in next.Blobs)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    string path = BlobPath(pair.Key);
                    if (await s_FileWork.Run(() => Valid(path, pair.Key, pair.Value), cancellationToken)) continue;
                    if (IsLeased(pair.Key)) throw new IOException("In-use file is damaged: " + pair.Key);
                    pending.Add(pair);
                    required = checked(required + pair.Value);
                }
                if (BudgetBytes > 0 && required > 0)
                {
                    var result = Trim(Math.Max(0, BudgetBytes - required), next);
                    if (required > BudgetBytes - result.RemainingBytes)
                        throw new IOException("Content budget cannot fit the update and protected versions.");
                }

                long completed = 0;
                foreach (var pair in pending)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    string path = BlobPath(pair.Key);
                    string part = Path.Combine(m_Staging, pair.Key + ".part");
                    string url = baseUri.AbsoluteUri.TrimEnd('/') + "/" + pair.Key + ".bundle";
                    try
                    {
                        File.Delete(part);
                        void Report(float p) => ReportProgress(progress, (float)((completed + pair.Value * (double)p) / required));
                        if (download is IContentDownloadHelper bounded)
                            await bounded.DownloadFileAsync(url, part, pair.Value, Report, cancellationToken);
                        else
                        {
                            if (download == null) throw new ArgumentNullException(nameof(download));
                            var received = new OperationSource<bool>(deferContinuations: true);
                            download.DownloadAsync(url, part, Report, _ => received.TrySetResult(true),
                                message => received.TrySetException(new IOException(message)));
                            await received.Operation;
                        }
                        if (!await s_FileWork.Run(() => Valid(part, pair.Key, pair.Value), cancellationToken))
                            throw new InvalidDataException("Content size or SHA-256 mismatch: " + pair.Key);
                        cancellationToken.ThrowIfCancellationRequested();
                        if (IsLeased(pair.Key)) throw new IOException("Cannot replace a leased file.");
                        PatchManager.ReplaceFile(part, path);
                        completed += pair.Value;
                    }
                    finally { File.Delete(part); }
                }
                cancellationToken.ThrowIfCancellationRequested();
                Commit(next, sameVersion ? m_Previous : m_Current);
                ReportProgress(progress, 1f);
            }
            finally { m_Busy = false; }
        }

        private static void ReportProgress(IProgress<float> progress, float value)
        {
            try { progress?.Report(value); }
            catch (Exception e) { FrameworkLog.Warning("Content progress observer failed: {0}", e.Message); }
        }

        public void Rollback()
        {
            Begin();
            try
            {
                if (m_Previous == null || !Complete(m_Previous)) throw new InvalidOperationException("No complete rollback version.");
                Commit(m_Previous, m_Current);
            }
            finally { m_Busy = false; }
        }

        private void Commit(ContentRelease current, ContentRelease previous)
        {
            var index = new Index { Current = current.Selection, Previous = previous?.Selection };
            string json = Utility.Json.ToJson(index);
            if (string.IsNullOrWhiteSpace(json)) throw new InvalidDataException("Empty activation record.");
            PatchManager.WriteAllTextAtomic(m_IndexPath, json);
            m_Current = current;
            m_Previous = previous;
        }

        private string BlobPath(string digest) => Path.Combine(m_Blobs, digest + ".bundle");

        private bool Complete(ContentRelease release, CancellationToken cancellationToken = default)
        {
            foreach (var pair in release.Blobs)
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (!Valid(BlobPath(pair.Key), pair.Key, pair.Value)) return false;
            }
            return true;
        }

        private static bool Valid(string path, string digest, long length)
        {
            if (!File.Exists(path)) return false;
            using var input = File.OpenRead(path);
            if (input.Length != length) return false;
            using var sha = SHA256.Create();
            return string.Equals(BitConverter.ToString(sha.ComputeHash(input)).Replace("-", ""),
                digest, StringComparison.OrdinalIgnoreCase);
        }
    }

    public sealed class ContentVersionLease : IDisposable
    {
        private ContentStore m_Store;
        internal ContentRelease Release { get; }
        public long Version => Release.Version;

        internal ContentVersionLease(ContentStore store, ContentRelease release)
        {
            m_Store = store;
            Release = release;
        }

        /// <summary>Transfers an independent version pin to a scoped resource manager.</summary>
        public ResourceScope CreateScope(string name, IResourceLoader loader)
        {
            if (m_Store == null) throw new ObjectDisposedException(nameof(ContentVersionLease));
            return m_Store.Mount(Release, name, loader);
        }

        public void Dispose()
        {
            m_Store?.Release(this);
            m_Store = null;
        }
    }
}
