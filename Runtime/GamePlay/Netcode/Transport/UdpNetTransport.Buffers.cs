using System;
using System.Collections.Generic;
using EjoyFramework.Core;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    /// <summary>Counts per direction. Strict mode rejects work beyond the prewarmed budget.</summary>
    public sealed class UdpBufferOptions
    {
        public static UdpBufferOptions MobileClient { get; } = new UdpBufferOptions();
        public static UdpBufferOptions ListenServer { get; } = new UdpBufferOptions(128, 128, 64, 16, 8, 4);
        public static UdpBufferOptions DedicatedServer { get; } = new UdpBufferOptions(256, 256, 256, 64, 32, 16);
        private static readonly int[] Sizes = { 256, 1024, 2048, 4096, 16384, 65536 };
        internal static int PayloadSize(int index) => Sizes[index];
        internal readonly int[] Counts;
        public bool Strict { get; }

        public UdpBufferOptions(int bytes256 = 32, int bytes1024 = 32, int bytes2048 = 32,
            int bytes4096 = 8, int bytes16384 = 4, int bytes65536 = 2, bool strict = true)
        {
            Counts = new[] { bytes256, bytes1024, bytes2048, bytes4096, bytes16384, bytes65536 };
            for (int i = 0; i < Counts.Length; i++)
                if ((uint)Counts[i] > 8192)
                    throw new ArgumentOutOfRangeException($"bytes{PayloadSize(i)}", "Expected 0 to 8192 slots per direction.");
            Strict = strict;
        }
    }

    public struct UdpBufferStats
    {
        public long ReservedBytes { get; internal set; }
        public long InUseBytes { get; internal set; }
        public long PeakInUseBytes { get; internal set; }
        public int OutstandingBuffers { get; internal set; }
        public int AvailableBuffers { get; internal set; }
        public int ActiveAssemblies { get; internal set; }
        public int QueuedPayloadBytes { get; internal set; }
        public long PendingReliableBytes { get; internal set; }
        public long BufferMisses { get; internal set; }
        public long FallbackRentals { get; internal set; }
        public long CapacityDrops { get; internal set; }
        public long OversizedDrops { get; internal set; }
        public long FragmentTimeouts { get; internal set; }
    }

    public sealed partial class UdpNetTransport
    {
        private readonly PayloadStorage m_Incoming, m_Outgoing;
        private UdpBufferStats m_Buffers;

        public UdpBufferStats GetBufferStats()
        {
            EnsureOwnerThread();
            var stats = m_Buffers;
            stats.QueuedPayloadBytes = m_QueuedBytes;
            return stats;
        }

        // Each lane holds its high-water inventory until shutdown. Core owns the backing
        // arrays. No global bucket settings are changed, even for a dedicated server.
        private sealed class PayloadStorage
        {
            private readonly UdpBufferOptions options;
            private readonly Stack<byte[]>[] free;
            private bool active;

            public PayloadStorage(UdpBufferOptions options)
            {
                this.options = options;
                free = new Stack<byte[]>[options.Counts.Length];
                for (int i = 0; i < free.Length; i++)
                    free[i] = new Stack<byte[]>(options.Counts[i]);
            }

            public void Warm(ref UdpBufferStats stats)
            {
                if (active) return;
                active = true;
                for (int i = 0; i < free.Length; i++)
                    for (int j = 0; j < options.Counts[i]; j++)
                    {
                        free[i].Push(BufferPool<byte>.Rent(UdpBufferOptions.PayloadSize(i)));
                        stats.ReservedBytes += UdpBufferOptions.PayloadSize(i);
                        stats.AvailableBuffers++;
                    }
            }

            private static int Bucket(int size)
            {
                int i = 0;
                while (size > UdpBufferOptions.PayloadSize(i)) i++;
                return i;
            }

            public bool TryRent(int length, ref UdpBufferStats stats, out ArraySegment<byte> data)
            {
                if (length == 0) { data = new ArraySegment<byte>(Array.Empty<byte>()); return true; }
                int i = Bucket(length);
                byte[] bytes;
                if (free[i].Count != 0)
                {
                    bytes = free[i].Pop();
                    stats.AvailableBuffers--;
                }
                else
                {
                    stats.BufferMisses++;
                    if (options.Strict) { data = default; return false; }
                    bytes = BufferPool<byte>.Rent(UdpBufferOptions.PayloadSize(i));
                    stats.ReservedBytes += bytes.Length;
                    stats.FallbackRentals++;
                }
                stats.OutstandingBuffers++;
                stats.InUseBytes += bytes.Length;
                stats.PeakInUseBytes = Math.Max(stats.InUseBytes, stats.PeakInUseBytes);
                data = new ArraySegment<byte>(bytes, 0, length);
                return true;
            }

            public void Release(ArraySegment<byte> data, ref UdpBufferStats stats, bool retired = false)
            {
                if (data.Count == 0) return;
                stats.OutstandingBuffers--;
                stats.InUseBytes -= data.Array.Length;
                if (active && !retired)
                {
                    free[Bucket(data.Array.Length)].Push(data.Array);
                    stats.AvailableBuffers++;
                }
                else ReturnToCore(data.Array, ref stats);
            }

            private static void ReturnToCore(byte[] array, ref UdpBufferStats stats)
            {
                stats.ReservedBytes -= array.Length;
                BufferPool<byte>.Return(array, clearArray: true);
            }

            public void Close(ref UdpBufferStats stats)
            {
                active = false;
                foreach (var bucket in free)
                    while (bucket.Count > 0)
                    {
                        ReturnToCore(bucket.Pop(), ref stats);
                        stats.AvailableBuffers--;
                    }
            }
        }

        private void ReleaseAssembly(ref FragmentAssembly part, bool expired = false)
        {
            if (part.Data.Array == null) return;
            m_Incoming.Release(part.Data, ref m_Buffers);
            part = default;
            m_Buffers.ActiveAssemblies--;
            if (expired) m_Buffers.FragmentTimeouts++;
        }

        private void ExpireAssemblies(Peer peer, double now)
        {
            for (int i = 0; i < peer.Parts.Length; i++)
                if (peer.Parts[i].Data.Array != null && now - peer.Parts[i].Started >= m_TimeoutSeconds)
                    ReleaseAssembly(ref peer.Parts[i], true);
        }

        private void ReleasePending(Pending pending)
        {
            m_Buffers.PendingReliableBytes -= pending.Data.Count;
            m_Outgoing.Release(pending.Data, ref m_Buffers);
        }
    }
}
