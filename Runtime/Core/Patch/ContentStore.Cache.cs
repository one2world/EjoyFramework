using System;
using System.Collections.Generic;
using System.IO;
using EjoyFramework.Core.Scheduling;

namespace EjoyFramework.Core.Patch
{
    public interface IContentCache
    {
        long BudgetBytes { get; set; }
        long UsedBytes { get; }
        long ReclaimableBytes { get; }
        GameOperation<CacheTrimResult> TrimAsync(long targetBytes);
        GameOperation<CacheTrimResult> CleanupAsync();
    }

    public readonly struct CacheTrimResult
    {
        public readonly int DeletedFiles;
        public readonly long FreedBytes, RemainingBytes, OverBudgetBytes;
        internal CacheTrimResult(int count, long before, long after, long target)
        {
            DeletedFiles = count;
            FreedBytes = before - after;
            RemainingBytes = after;
            OverBudgetBytes = Math.Max(0, after - target);
        }
    }

    public sealed partial class ContentStore
    {
        private long m_BudgetBytes;

        /// <summary>Payload bytes only. Zero disables automatic trimming before downloads.</summary>
        public long BudgetBytes
        {
            get => m_BudgetBytes;
            set => m_BudgetBytes = value >= 0 ? value : throw new ArgumentOutOfRangeException(nameof(value));
        }

        public long UsedBytes => Measure(false);
        public long ReclaimableBytes => Measure(true);

        private long Measure(bool reclaimableOnly)
        {
            EnsureOwner();
            long total = 0;
            foreach (var file in Files())
                if (!reclaimableOnly || (!m_Busy && !Protected(file, null))) total += file.Length;
            return total;
        }

        private IEnumerable<FileInfo> Files()
        {
            foreach (var file in new DirectoryInfo(m_Staging).EnumerateFiles("*.part")) yield return file;
            foreach (var file in new DirectoryInfo(m_Blobs).EnumerateFiles("*.bundle")) yield return file;
            var indexTemp = new FileInfo(m_IndexPath + ".tmp");
            if (indexTemp.Exists) yield return indexTemp;
        }

        private bool IsLeased(string digest)
        {
            foreach (var lease in m_Leases)
                if (lease.Release.Blobs.ContainsKey(digest)) return true;
            return false;
        }

        private bool Protected(FileInfo file, ContentRelease pending)
        {
            if (file.Extension != ".bundle") return false;
            string digest = Path.GetFileNameWithoutExtension(file.Name);
            return m_Current?.Blobs.ContainsKey(digest) == true || m_Previous?.Blobs.ContainsKey(digest) == true ||
                pending?.Blobs.ContainsKey(digest) == true || IsLeased(digest);
        }

        public async GameOperation<CacheTrimResult> TrimAsync(long targetBytes)
        {
            if (targetBytes < 0) throw new ArgumentOutOfRangeException(nameof(targetBytes));
            Begin();
            try
            {
                // Ownership is snapshotted on the main thread. No new version can be published while trimming.
                var files = Candidates(null, out long before);
                return await GameOperation.Run(() => DeleteCandidates(files, before, targetBytes));
            }
            finally { m_Busy = false; }
        }

        public async GameOperation<CacheTrimResult> CleanupAsync()
        {
            Begin();
            try
            {
                // Do not invalidate a live reader. Reconcile damaged selections before reclaiming their files.
                if (m_Current != null && !await GameOperation.Run(() => Complete(m_Current)))
                {
                    if (m_Previous != null && await GameOperation.Run(() => Complete(m_Previous))) Commit(m_Previous, null);
                    else
                    {
                        File.Delete(m_IndexPath);
                        m_Current = m_Previous = null;
                    }
                }
                else if (m_Previous != null && !await GameOperation.Run(() => Complete(m_Previous)))
                    Commit(m_Current, null);
                var files = Candidates(null, out long before);
                return await GameOperation.Run(() => DeleteCandidates(files, before, 0));
            }
            finally { m_Busy = false; }
        }

        private CacheTrimResult Trim(long targetBytes, ContentRelease next)
        {
            var files = Candidates(next, out long before);
            return DeleteCandidates(files, before, targetBytes);
        }

        private List<FileInfo> Candidates(ContentRelease next, out long total)
        {
            var files = new List<FileInfo>();
            total = 0;
            foreach (var file in Files())
            {
                total += file.Length;
                if (!Protected(file, next)) files.Add(file);
            }
            files.Sort((a, b) =>
            {
                int order = (a.Extension == ".bundle").CompareTo(b.Extension == ".bundle");
                return order != 0 ? order : a.LastAccessTimeUtc.CompareTo(b.LastAccessTimeUtc);
            });
            return files;
        }

        private static CacheTrimResult DeleteCandidates(List<FileInfo> files, long before, long target)
        {
            int count = 0;
            long remaining = before;
            foreach (var file in files)
            {
                if (remaining <= target && target > 0) break;
                long size = file.Length;
                file.Delete();
                remaining -= size;
                count++;
            }
            return new CacheTrimResult(count, before, remaining, target);
        }
    }
}
