using System;

namespace EjoyFramework.GamePlay.Netcode.Session
{
    /// <summary>Immutable server work budgets. Byte budgets must permit one maximum configured frame.</summary>
    public sealed class TickServerOptions
    {
        public int MaxPeers { get; }
        public int CommandWindowSize { get; }
        public int MaxPayloadBits { get; }
        public int MaxPollEvents { get; }
        public int MaxPollDataBytes { get; }
        public int MaxPeerPacketsPerFrame { get; }
        public int MaxPeerDataBytesPerFrame { get; }
        public int MaxInputsPerPacket { get; }
        public int MaxPeerInputsPerFrame { get; }
        public int TickRate { get; }
        public int MaxTicksPerFrame { get; }
        public double MaxFrameDeltaSeconds { get; }
        public uint InitialTick { get; }
        public int MaxInputFrameBytes { get; }

        public TickServerOptions(int maxPeers = 32, int commandWindowSize = 32,
            int maxPayloadBits = TickInputFrameCodec.DefaultMaxPayloadBits, int maxPollEvents = 512,
            int maxPollDataBytes = 1024 * 1024, int maxPeerPacketsPerFrame = 64,
            int maxPeerDataBytesPerFrame = 64 * 1024, int tickRate = 30, int maxTicksPerFrame = 4,
            double maxFrameDeltaSeconds = 0.25, uint initialTick = 0,
            int maxInputsPerPacket = 1, int? maxPeerInputsPerFrame = null)
        {
            Range(maxPeers, 1, 1024, nameof(maxPeers));
            Range(commandWindowSize, 1, 1024, nameof(commandWindowSize));
            Range(maxPayloadBits, 0, TickInputFrameCodec.MaximumPayloadBits, nameof(maxPayloadBits));
            Range(maxPollEvents, 1, 65536, nameof(maxPollEvents));
            Range(maxPeerPacketsPerFrame, 1, maxPollEvents, nameof(maxPeerPacketsPerFrame));
            int inputFrameBytes = checked(TickInputFrameCodec.HeaderSize + (int)(((long)maxPayloadBits + 7) / 8));
            Range(maxPollDataBytes, inputFrameBytes, 16 * 1024 * 1024, nameof(maxPollDataBytes));
            Range(maxPeerDataBytesPerFrame, inputFrameBytes, maxPollDataBytes, nameof(maxPeerDataBytesPerFrame));
            Range(maxInputsPerPacket, 1, TickInputBatchCodec.MaxFrames, nameof(maxInputsPerPacket));
            MaxInputsPerPacket = maxInputsPerPacket;
            MaxPeerInputsPerFrame = maxPeerInputsPerFrame ?? maxPeerPacketsPerFrame;
            Range(MaxPeerInputsPerFrame, maxInputsPerPacket, 65536, nameof(maxPeerInputsPerFrame));
            Range(tickRate, 1, 1000, nameof(tickRate));
            Range(maxTicksPerFrame, 1, 128, nameof(maxTicksPerFrame));
            if (!Finite(maxFrameDeltaSeconds) || maxFrameDeltaSeconds <= 0 || !Finite(maxFrameDeltaSeconds * tickRate))
                throw new ArgumentOutOfRangeException(nameof(maxFrameDeltaSeconds));
            MaxPeers = maxPeers; CommandWindowSize = commandWindowSize; MaxPayloadBits = maxPayloadBits;
            MaxPollEvents = maxPollEvents; MaxPollDataBytes = maxPollDataBytes;
            MaxPeerPacketsPerFrame = maxPeerPacketsPerFrame; MaxPeerDataBytesPerFrame = maxPeerDataBytesPerFrame;
            TickRate = tickRate; MaxTicksPerFrame = maxTicksPerFrame; MaxFrameDeltaSeconds = maxFrameDeltaSeconds;
            InitialTick = initialTick; MaxInputFrameBytes = inputFrameBytes;
        }

        private static bool Finite(double value) => !double.IsNaN(value) && !double.IsInfinity(value);
        private static void Range(int value, int minimum, int maximum, string name)
        {
            if (value < minimum || value > maximum) throw new ArgumentOutOfRangeException(name);
        }

        [System.Obsolete("Use MaxFrameDeltaSeconds.")]
        public double MaxFrameDelta => MaxFrameDeltaSeconds;

        [System.Obsolete("Use MaxInputFrameBytes.")]
        public int MaximumFrameBytes => MaxInputFrameBytes;

        [System.Obsolete("Use CommandWindowSize.")]
        public int CommandWindow => CommandWindowSize;
    }
}
