using EjoyFramework.GamePlay.Netcode.Transport;

namespace EjoyFramework.GamePlay.Netcode.Session
{
    /// <summary>Per-connection totals. Lead is measured before simulation, in ticks.</summary>
    public struct TickInputStats
    {
        public long Accepted { get; internal set; }
        public long Duplicates { get; internal set; }
        public long Stale { get; internal set; }
        public long OutsideWindow { get; internal set; }
        public long Rejected { get; internal set; }
        public long Missing { get; internal set; }
        public long Batches { get; internal set; }
        public long BatchedInputs { get; internal set; }
        public int LastAcceptedLead { get; internal set; }
        public double AverageBatchSize => Batches == 0 ? 0 : (double)BatchedInputs / Batches;
    }

    /// <summary>Copied diagnostics. Processed tick is published only after the complete peer batch commits, not packet acknowledgment.</summary>
    public readonly struct TickPeerDiagnostics
    {
        public TickPeerHandle Peer { get; }
        public bool IsConnected { get; }
        public bool IsAuthorized { get; }
        public bool RevocationPending { get; }
        public uint LastProcessedCommandTick { get; }
        public int PendingCommandCount { get; }
        public TickInputStats InputStats { get; }
        public int InputsThisFrame { get; }
        public int PacketsThisFrame { get; }
        public int DataBytesThisFrame { get; }
        public int QuotaDropsThisFrame { get; }
        public TickCommandAdmissionResult LastAdmission { get; }
        public float RttMs { get; }
        public float JitterMs { get; }
        public float PacketLossRate { get; }
        public float BytesInPerSec { get; }
        public float BytesOutPerSec { get; }
        public float PacketsInPerSec { get; }
        public float PacketsOutPerSec { get; }

        internal TickPeerDiagnostics(TickPeerHandle peer, bool connected, bool authorized, bool pending,
            uint processedTick, int commands, int packets, int bytes, int drops, TickCommandAdmissionResult admission,
            int inputs, in TickInputStats inputStats, in NetConnectionStats transportStats)
        {
            InputsThisFrame = inputs; InputStats = inputStats;
            Peer = peer; IsConnected = connected; IsAuthorized = authorized; RevocationPending = pending;
            LastProcessedCommandTick = processedTick; PendingCommandCount = commands;
            PacketsThisFrame = packets; DataBytesThisFrame = bytes; QuotaDropsThisFrame = drops; LastAdmission = admission;
            RttMs = transportStats.RttMs; JitterMs = transportStats.JitterMs; PacketLossRate = transportStats.PacketLossRate;
            BytesInPerSec = transportStats.BytesInPerSec; BytesOutPerSec = transportStats.BytesOutPerSec;
            PacketsInPerSec = transportStats.PacketsInPerSec; PacketsOutPerSec = transportStats.PacketsOutPerSec;
        }
    }
}
