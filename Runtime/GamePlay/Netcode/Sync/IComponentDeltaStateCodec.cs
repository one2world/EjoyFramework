//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

#nullable enable
using EjoyFramework.GamePlay.Netcode.Messages;

namespace EjoyFramework.GamePlay.Netcode.Sync
{
    /// <summary>
    /// Optional sub-entity field-mask delta codec extension for <see cref="ComponentSnapshotFrameCodec{TState, TCodec}"/>.
    /// Codecs that only implement <see cref="IComponentStateCodec{TState}"/> automatically receive entity-level
    /// baseline delta compression (unchanged entities skipped with 0 wire bytes); implementing this interface
    /// additionally enables sub-entity field-mask compression when only a subset of component fields changed.
    /// </summary>
    public interface IComponentDeltaStateCodec<TState> : IComponentStateCodec<TState>
        where TState : unmanaged
    {
        /// <summary>
        /// Writes only the fields of <paramref name="current"/> that differ from <paramref name="baseline"/>.
        /// Sets <paramref name="changedFieldMask"/> to the non-zero bitmask of encoded fields and
        /// <paramref name="payloadBitsWritten"/> to the exact number of bits written to <paramref name="writer"/>.
        /// If <paramref name="changedFieldMask"/> is 0, the entity is treated as unchanged and omitted.
        /// </summary>
        bool TryWriteDelta(ref NetBitWriter writer, in TState baseline, in TState current,
            out ulong changedFieldMask, out uint payloadBitsWritten);

        /// <summary>
        /// Reconstructs <paramref name="current"/> by starting from <paramref name="baseline"/> and reading
        /// the fields indicated by <paramref name="changedFieldMask"/> from <paramref name="reader"/>.
        /// </summary>
        bool TryReadDelta(ref NetBitReader reader, in TState baseline, ulong changedFieldMask, out TState current);
    }

    /// <summary>
    /// Metadata header for a baseline-compressed delta snapshot frame (<c>EJCD</c>).
    /// </summary>
    public readonly struct ComponentDeltaSnapshotHeader
    {
        public ulong SessionEpoch { get; }
        public uint WorldEpoch { get; }
        public ulong SnapshotId { get; }
        public uint ServerTick { get; }
        public uint BaselineServerTick { get; }
        public uint LastProcessedCommandTick { get; }
        public ushort ComponentSchemaId { get; }
        public ushort CodecRevision { get; }
        public uint StateBitCount { get; }
        public uint ChangedEntityCount { get; }
        public uint DespawnedEntityCount { get; }

        public ComponentDeltaSnapshotHeader(
            ulong sessionEpoch,
            uint worldEpoch,
            ulong snapshotId,
            uint serverTick,
            uint baselineServerTick,
            uint lastProcessedCommandTick,
            ushort componentSchemaId,
            ushort codecRevision,
            uint stateBitCount,
            uint changedEntityCount,
            uint despawnedEntityCount)
        {
            SessionEpoch = sessionEpoch;
            WorldEpoch = worldEpoch;
            SnapshotId = snapshotId;
            ServerTick = serverTick;
            BaselineServerTick = baselineServerTick;
            LastProcessedCommandTick = lastProcessedCommandTick;
            ComponentSchemaId = componentSchemaId;
            CodecRevision = codecRevision;
            StateBitCount = stateBitCount;
            ChangedEntityCount = changedEntityCount;
            DespawnedEntityCount = despawnedEntityCount;
        }
    }
}
