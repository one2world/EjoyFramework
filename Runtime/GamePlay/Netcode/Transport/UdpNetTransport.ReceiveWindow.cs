namespace EjoyFramework.GamePlay.Netcode.Transport
{
    public sealed partial class UdpNetTransport
    {
        public readonly struct UnreliableStats
        {
            public readonly long Reordered, Duplicates, TooOld, FragmentEvictions;
            internal UnreliableStats(long reordered, long duplicates, long tooOld, long evictions)
            {
                Reordered = reordered;
                Duplicates = duplicates;
                TooOld = tooOld;
                FragmentEvictions = evictions;
            }
        }

        public bool TryGetUnreliableStats(int connectionId, out UnreliableStats stats)
        {
            EnsureOwnerThread();
            var peer = m_Client;
            if (IsServer) m_Peers.TryGetValue(connectionId, out peer);
            stats = default;
            if (peer == null || !peer.Connected) return false;
            stats = peer.Unordered.Stats;
            return true;
        }

        // Bit zero represents the newest enqueued message. Partial assemblies never
        // advance the window, so losing a fragment cannot suppress another message.
        private sealed class ReceiveWindow
        {
            private uint newest;
            private ulong delivered;
            private long reordered, duplicates, tooOld, evictions;

            public UnreliableStats Stats => new UnreliableStats(reordered, duplicates, tooOld, evictions);

            public bool TryStart(uint sequence, FragmentAssembly[] fragments, int count, out int slot)
            {
                slot = -1;
                if (delivered != 0 && !Newer(sequence, newest))
                {
                    uint age = unchecked(newest - sequence);
                    if (age >= 64) { tooOld++; return false; }
                    if ((delivered & (1UL << (int)age)) != 0) { duplicates++; return false; }
                }

                int oldest = -1;
                for (int i = 0; i < Peer.UnorderedSlots; i++)
                {
                    ref var part = ref fragments[i];
                    if (part.Data.Array == null) { slot = i; continue; }
                    if (part.Sequence == sequence) { slot = i; return true; }
                    if (oldest < 0 || Newer(fragments[oldest].Sequence, part.Sequence)) oldest = i;
                }
                if (count == 1) slot = -1;
                else if (slot < 0)
                {
                    evictions++;
                    if (!Newer(sequence, fragments[oldest].Sequence)) return false;
                    slot = oldest;
                }
                return true;
            }

            public void Commit(uint sequence, Peer peer, UdpNetTransport owner)
            {
                if (delivered == 0 || Newer(sequence, newest))
                {
                    uint distance = unchecked(sequence - newest);
                    delivered = distance >= 64 ? 1UL : (delivered << (int)distance) | 1UL;
                    newest = sequence;
                }
                else
                {
                    delivered |= 1UL << unchecked((int)(newest - sequence));
                    reordered++;
                }
                for (int i = 0; i < Peer.UnorderedSlots; i++)
                {
                    ref var part = ref peer.Parts[i];
                    if (part.Data.Array == null) continue;
                    if (!Newer(part.Sequence, newest) && unchecked(newest - part.Sequence) >= 64)
                    {
                        owner.ReleaseAssembly(ref part);
                        evictions++;
                    }
                }
            }
        }
    }
}
