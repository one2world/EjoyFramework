//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

#nullable enable
using System;
using System.Buffers;
using System.Buffers.Binary;
using EjoyFramework.GamePlay.Netcode.Messages;

namespace EjoyFramework.GamePlay.Netcode.Sync
{
    public readonly partial struct ComponentSnapshotFrameCodec<TState, TCodec>
        where TState : unmanaged
        where TCodec : struct, IComponentStateCodec<TState>
    {
        public const uint DeltaMagic = 0x44434A45; // ASCII EJCD in little-endian wire order.
        public const int DeltaHeaderSize = 56;

        private const int BaselineTickOffset = 48;
        private const int DespawnCountOffset = 52;
        private const byte DeltaModeFull = 0;
        private const byte DeltaModeFieldMask = 1;
        private const int FieldMaskHeaderBytes = 12; // 8B ulong mask + 4B uint bitCount

        private static readonly bool s_SupportsFieldDelta = default(TCodec) is IComponentDeltaStateCodec<TState>;

        /// <summary>
        /// Encodes a baseline-relative delta snapshot frame (<c>EJCD</c>) against an acknowledged client
        /// <paramref name="baselineRecords"/> at <paramref name="baselineServerTick"/>:
        /// <list type="bullet">
        /// <item>Unchanged entities (canonical wire payload identical to baseline) consume 0 wire bytes.</item>
        /// <item>Removed entities are emitted in the compact despawn key list.</item>
        /// <item>Modified entities use <see cref="IComponentDeltaStateCodec{TState}"/> field-mask encoding when
        /// supported and strictly smaller than full-state encoding, falling back to full-state otherwise.</item>
        /// </list>
        /// </summary>
        public bool TryEncodeDelta(
            in ComponentSnapshotHeader currentHeader,
            uint baselineServerTick,
            ReadOnlySpan<ComponentStateRecord<TState>> baselineRecords,
            ReadOnlySpan<ComponentStateRecord<TState>> currentRecords,
            Span<byte> destination,
            out ComponentDeltaSnapshotHeader writtenHeader,
            out int bytesWritten,
            out ComponentSnapshotError error)
        {
            var value = currentHeader;
            writtenHeader = default;
            bytesWritten = 0;
            error = ComponentSnapshotError.None;

            if (!m_Limits.IsValid) return Reject(ComponentSnapshotError.InvalidLimits, out error);
            if (!ValidHeader(in value)) return Reject(ComponentSnapshotError.InvalidHeader, out error);
            if (baselineServerTick == 0 || baselineServerTick >= value.ServerTick)
                return Reject(ComponentSnapshotError.InvalidHeader, out error);
            if (value.EntityCount != (uint)currentRecords.Length)
                return Reject(ComponentSnapshotError.EntityCountMismatch, out error);
            if ((uint)baselineRecords.Length > (uint)m_Limits.MaxRecords || (uint)currentRecords.Length > (uint)m_Limits.MaxRecords)
                return Reject(ComponentSnapshotError.TooManyRecords, out error);
            if (value.StateBitCount > (uint)m_Limits.MaxStateBits)
                return Reject(ComponentSnapshotError.StateTooLarge, out error);

            var codec = m_Codec;
            if (!MatchesCodec(ref codec, in value, out error)) return false;
            if (!ValidateKeys(baselineRecords, out error)) return false;
            if (!ValidateKeys(currentRecords, out error)) return false;
            if (destination.Length < DeltaHeaderSize) return Reject(ComponentSnapshotError.DestinationTooSmall, out error);

            int maxAllowedBytes = Math.Min(destination.Length, m_Limits.MaxFrameBytes);
            int stateBytes = (int)(((ulong)value.StateBitCount + 7) / 8);

            // Count despawns first in O(N + M) so despawn section can precede variable-length changed records.
            int despawnCount = CountDespawns(baselineRecords, currentRecords);
            ulong afterDespawns = (ulong)DeltaHeaderSize + (ulong)despawnCount * EntityKeySize;
            if (afterDespawns > (ulong)maxAllowedBytes)
            {
                return Reject(afterDespawns > (ulong)m_Limits.MaxFrameBytes
                    ? ComponentSnapshotError.FrameTooLarge
                    : ComponentSnapshotError.DestinationTooSmall, out error);
            }

            byte[]? rentedScratch = null;
            Span<byte> scratchPool = stateBytes * 3 <= 768
                ? stackalloc byte[768]
                : (rentedScratch = ArrayPool<byte>.Shared.Rent(stateBytes * 3));

            try
            {
                Span<byte> baseBuf = scratchPool.Slice(0, stateBytes);
                Span<byte> currBuf = scratchPool.Slice(stateBytes, stateBytes);
                Span<byte> deltaBuf = scratchPool.Slice(stateBytes * 2, stateBytes);

                int despawnOffset = DeltaHeaderSize;
                int recordOffset = (int)afterDespawns;
                uint changedCount = 0;

                int bi = 0, ci = 0;
                while (bi < baselineRecords.Length || ci < currentRecords.Length)
                {
                    if (ci >= currentRecords.Length ||
                        (bi < baselineRecords.Length && baselineRecords[bi].Entity.NetworkId < currentRecords[ci].Entity.NetworkId))
                    {
                        WriteKey(baselineRecords[bi].Entity, destination.Slice(despawnOffset, EntityKeySize));
                        despawnOffset += EntityKeySize;
                        bi++;
                        continue;
                    }

                    if (bi >= baselineRecords.Length ||
                        currentRecords[ci].Entity.NetworkId < baselineRecords[bi].Entity.NetworkId)
                    {
                        // Newly spawned entity -> full state record
                        if (!TryAppendFullDeltaRecord(ref codec, in currentRecords[ci], value.StateBitCount, stateBytes,
                            destination, maxAllowedBytes, ref recordOffset, out error))
                        {
                            return false;
                        }
                        changedCount++;
                        ci++;
                        continue;
                    }

                    // Matching NetworkId
                    var baseRec = baselineRecords[bi++];
                    var currRec = currentRecords[ci++];

                    if (baseRec.Entity.SpawnGeneration != currRec.Entity.SpawnGeneration)
                    {
                        // Generation replaced on same NetworkId -> emit full state replacement
                        if (!TryAppendFullDeltaRecord(ref codec, in currRec, value.StateBitCount, stateBytes,
                            destination, maxAllowedBytes, ref recordOffset, out error))
                        {
                            return false;
                        }
                        changedCount++;
                        continue;
                    }

                    baseBuf.Clear();
                    currBuf.Clear();
                    var baseState = baseRec.State;
                    var currState = currRec.State;
                    if (!WriteState(ref codec, in baseState, baseBuf, value.StateBitCount, out error)) return false;
                    if (!WriteState(ref codec, in currState, currBuf, value.StateBitCount, out error)) return false;

                    if (baseBuf.SequenceEqual(currBuf))
                    {
                        // Canonical wire representation unchanged -> skip completely (0 wire bytes!)
                        continue;
                    }

                    bool wroteFieldDelta = false;
                    if (s_SupportsFieldDelta && stateBytes > FieldMaskHeaderBytes)
                    {
                        deltaBuf.Clear();
                        var deltaCodec = (IComponentDeltaStateCodec<TState>)(object)codec;
                        var writer = new NetBitWriter(deltaBuf, value.StateBitCount);
                        if (deltaCodec.TryWriteDelta(ref writer, in baseState, in currState, out ulong mask, out uint bitsWritten))
                        {
                            if (mask == 0 && bitsWritten == 0)
                            {
                                continue;
                            }
                            int deltaBytes = (int)(((ulong)bitsWritten + 7) / 8);
                            if (mask != 0 && writer.BitPosition == bitsWritten
                                && CanonicalPadding(deltaBuf.Slice(0, deltaBytes), bitsWritten)
                                && (FieldMaskHeaderBytes + deltaBytes) < stateBytes)
                            {
                                int needed = EntityKeySize + 1 + FieldMaskHeaderBytes + deltaBytes;
                                if (recordOffset + needed > maxAllowedBytes)
                                {
                                    return Reject(recordOffset + needed > m_Limits.MaxFrameBytes
                                        ? ComponentSnapshotError.FrameTooLarge
                                        : ComponentSnapshotError.DestinationTooSmall, out error);
                                }
                                WriteKey(currRec.Entity, destination.Slice(recordOffset, EntityKeySize));
                                destination[recordOffset + EntityKeySize] = DeltaModeFieldMask;
                                BinaryPrimitives.WriteUInt64LittleEndian(destination.Slice(recordOffset + EntityKeySize + 1, 8), mask);
                                BinaryPrimitives.WriteUInt32LittleEndian(destination.Slice(recordOffset + EntityKeySize + 9, 4), bitsWritten);
                                if (deltaBytes > 0)
                                {
                                    deltaBuf.Slice(0, deltaBytes).CopyTo(destination.Slice(recordOffset + EntityKeySize + 1 + FieldMaskHeaderBytes, deltaBytes));
                                }
                                recordOffset += needed;
                                changedCount++;
                                wroteFieldDelta = true;
                            }
                        }
                    }

                    if (!wroteFieldDelta)
                    {
                        int needed = EntityKeySize + 1 + stateBytes;
                        if (recordOffset + needed > maxAllowedBytes)
                        {
                            return Reject(recordOffset + needed > m_Limits.MaxFrameBytes
                                ? ComponentSnapshotError.FrameTooLarge
                                : ComponentSnapshotError.DestinationTooSmall, out error);
                        }
                        WriteKey(currRec.Entity, destination.Slice(recordOffset, EntityKeySize));
                        destination[recordOffset + EntityKeySize] = DeltaModeFull;
                        if (stateBytes > 0)
                        {
                            currBuf.CopyTo(destination.Slice(recordOffset + EntityKeySize + 1, stateBytes));
                        }
                        recordOffset += needed;
                        changedCount++;
                    }
                }

                var deltaHeader = new ComponentDeltaSnapshotHeader(
                    value.SessionEpoch,
                    value.WorldEpoch,
                    value.SnapshotId,
                    value.ServerTick,
                    baselineServerTick,
                    value.LastProcessedCommandTick,
                    value.ComponentSchemaId,
                    value.CodecRevision,
                    value.StateBitCount,
                    changedCount,
                    (uint)despawnCount);

                WriteDeltaHeader(in deltaHeader, destination);
                writtenHeader = deltaHeader;
                bytesWritten = recordOffset;
                error = ComponentSnapshotError.None;
                return true;
            }
            finally
            {
                if (rentedScratch != null) ArrayPool<byte>.Shared.Return(rentedScratch);
            }
        }

        /// <summary>
        /// Decodes a baseline-relative delta snapshot frame (<c>EJCD</c>) against <paramref name="baselineRecords"/>
        /// at <paramref name="expectedBaselineServerTick"/>, reconstructing the full sorted authoritative record set
        /// into <paramref name="outputRecords"/>.
        /// </summary>
        public bool TryDecodeDelta(
            ReadOnlySpan<byte> frame,
            in ComponentSnapshotContext expected,
            uint expectedBaselineServerTick,
            ReadOnlySpan<ComponentStateRecord<TState>> baselineRecords,
            Span<ComponentStateRecord<TState>> outputRecords,
            out ComponentDeltaSnapshotHeader header,
            out int outputCount,
            out ComponentSnapshotError error)
        {
            var context = expected;
            header = default;
            outputCount = 0;
            error = ComponentSnapshotError.None;

            if (!m_Limits.IsValid) return Reject(ComponentSnapshotError.InvalidLimits, out error);
            if (!ValidContext(in context)) return Reject(ComponentSnapshotError.InvalidContext, out error);
            if ((uint)frame.Length > (uint)m_Limits.MaxFrameBytes) return Reject(ComponentSnapshotError.FrameTooLarge, out error);
            if (!TryReadDeltaHeader(frame, out var value, out error)) return false;
            if (value.BaselineServerTick != expectedBaselineServerTick)
                return Reject(ComponentSnapshotError.BaselineTickMismatch, out error);

            var equivHeader = new ComponentSnapshotHeader(
                value.SessionEpoch, value.WorldEpoch, value.SnapshotId, value.ServerTick,
                value.LastProcessedCommandTick, value.ComponentSchemaId, value.CodecRevision,
                value.StateBitCount, value.ChangedEntityCount);
            if (!MatchesContext(in equivHeader, in context, out error)) return false;

            var codec = m_Codec;
            if (!MatchesCodec(ref codec, in equivHeader, out error)) return false;
            if (value.ChangedEntityCount > (uint)m_Limits.MaxRecords || value.DespawnedEntityCount > (uint)m_Limits.MaxRecords)
                return Reject(ComponentSnapshotError.TooManyRecords, out error);
            if (value.StateBitCount > (uint)m_Limits.MaxStateBits)
                return Reject(ComponentSnapshotError.StateTooLarge, out error);
            if ((uint)baselineRecords.Length > (uint)m_Limits.MaxRecords)
                return Reject(ComponentSnapshotError.TooManyRecords, out error);
            if (!ValidateKeys(baselineRecords, out error)) return false;

            int despawnCount = (int)value.DespawnedEntityCount;
            int changedCount = (int)value.ChangedEntityCount;
            ulong despawnEnd = (ulong)DeltaHeaderSize + (ulong)despawnCount * EntityKeySize;
            if (despawnEnd > (ulong)frame.Length) return Reject(ComponentSnapshotError.FrameLengthMismatch, out error);

            // Validate strictly ascending despawn keys
            uint prevDespawnId = 0;
            for (int d = 0; d < despawnCount; d++)
            {
                var dKey = ReadKey(frame.Slice(DeltaHeaderSize + d * EntityKeySize, EntityKeySize));
                if (!ValidateKey(dKey, prevDespawnId, out var keyErr))
                {
                    return Reject(keyErr == ComponentSnapshotError.EntityOrderViolation
                        ? ComponentSnapshotError.DespawnOrderViolation
                        : keyErr, out error);
                }
                prevDespawnId = dKey.NetworkId;
            }

            int stateBytes = (int)(((ulong)value.StateBitCount + 7) / 8);
            int offset = (int)despawnEnd;
            int bi = 0;
            int di = 0;
            int outIdx = 0;
            uint prevChangedId = 0;

            IComponentDeltaStateCodec<TState>? deltaCodec = s_SupportsFieldDelta
                ? (IComponentDeltaStateCodec<TState>)(object)codec
                : null;

            for (int c = 0; c < changedCount; c++)
            {
                if (offset + EntityKeySize + 1 > frame.Length)
                    return Reject(ComponentSnapshotError.FrameLengthMismatch, out error);

                var cKey = ReadKey(frame.Slice(offset, EntityKeySize));
                if (!ValidateKey(cKey, prevChangedId, out error)) return false;
                prevChangedId = cKey.NetworkId;
                byte mode = frame[offset + EntityKeySize];
                offset += EntityKeySize + 1;

                // Emit all untouched baseline records strictly preceding cKey (filtering despawned keys)
                while (bi < baselineRecords.Length && baselineRecords[bi].Entity.NetworkId < cKey.NetworkId)
                {
                    if (!TryAdvanceBaselineOrSkipDespawn(baselineRecords[bi], frame, despawnCount, ref di,
                        outputRecords, ref outIdx, out error))
                    {
                        return false;
                    }
                    bi++;
                }

                // A key cannot simultaneously be despawned and updated in the same delta frame
                if (di < despawnCount)
                {
                    var dKey = ReadKey(frame.Slice(DeltaHeaderSize + di * EntityKeySize, EntityKeySize));
                    if (dKey.NetworkId <= cKey.NetworkId)
                    {
                        return Reject(ComponentSnapshotError.DespawnOrderViolation, out error);
                    }
                }

                bool hasMatchingBaseline = false;
                TState baselineState = default;
                if (bi < baselineRecords.Length && baselineRecords[bi].Entity.NetworkId == cKey.NetworkId)
                {
                    if (baselineRecords[bi].Entity.SpawnGeneration == cKey.SpawnGeneration)
                    {
                        hasMatchingBaseline = true;
                        baselineState = baselineRecords[bi].State;
                    }
                    bi++;
                }

                TState decodedState;
                if (mode == DeltaModeFull)
                {
                    if (offset + stateBytes > frame.Length)
                        return Reject(ComponentSnapshotError.FrameLengthMismatch, out error);
                    var payload = frame.Slice(offset, stateBytes);
                    if (!CanonicalPadding(payload, value.StateBitCount))
                        return Reject(ComponentSnapshotError.NonCanonicalPadding, out error);
                    var reader = new NetBitReader(payload, value.StateBitCount);
                    if (!codec.TryRead(ref reader, out decodedState))
                        return Reject(ComponentSnapshotError.StateRejected, out error);
                    if (reader.BitPosition != value.StateBitCount || reader.RemainingBits != 0)
                        return Reject(ComponentSnapshotError.CodecBitCountMismatch, out error);
                    offset += stateBytes;
                }
                else if (mode == DeltaModeFieldMask)
                {
                    if (deltaCodec == null)
                        return Reject(ComponentSnapshotError.InvalidDeltaRecordMode, out error);
                    if (!hasMatchingBaseline)
                        return Reject(ComponentSnapshotError.BaselineEntityMissing, out error);
                    if (offset + FieldMaskHeaderBytes > frame.Length)
                        return Reject(ComponentSnapshotError.FrameLengthMismatch, out error);

                    ulong mask = BinaryPrimitives.ReadUInt64LittleEndian(frame.Slice(offset, 8));
                    uint bitCount = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(offset + 8, 4));
                    offset += FieldMaskHeaderBytes;
                    if (mask == 0 || bitCount > value.StateBitCount)
                        return Reject(ComponentSnapshotError.InvalidDeltaRecordMode, out error);

                    int deltaBytes = (int)(((ulong)bitCount + 7) / 8);
                    if (offset + deltaBytes > frame.Length)
                        return Reject(ComponentSnapshotError.FrameLengthMismatch, out error);
                    var payload = frame.Slice(offset, deltaBytes);
                    if (!CanonicalPadding(payload, bitCount))
                        return Reject(ComponentSnapshotError.NonCanonicalPadding, out error);
                    var reader = new NetBitReader(payload, bitCount);
                    if (!deltaCodec.TryReadDelta(ref reader, in baselineState, mask, out decodedState))
                        return Reject(ComponentSnapshotError.StateRejected, out error);
                    if (reader.BitPosition != bitCount || reader.RemainingBits != 0)
                        return Reject(ComponentSnapshotError.CodecBitCountMismatch, out error);
                    offset += deltaBytes;
                }
                else
                {
                    return Reject(ComponentSnapshotError.InvalidDeltaRecordMode, out error);
                }

                if (outIdx >= m_Limits.MaxRecords) return Reject(ComponentSnapshotError.TooManyRecords, out error);
                if (outIdx >= outputRecords.Length) return Reject(ComponentSnapshotError.ScratchTooSmall, out error);
                outputRecords[outIdx++] = new ComponentStateRecord<TState>(cKey, decodedState);
            }

            if (offset != frame.Length) return Reject(ComponentSnapshotError.FrameLengthMismatch, out error);

            // Emit remaining untouched baseline records after the last changed key
            while (bi < baselineRecords.Length)
            {
                if (!TryAdvanceBaselineOrSkipDespawn(baselineRecords[bi], frame, despawnCount, ref di,
                    outputRecords, ref outIdx, out error))
                {
                    return false;
                }
                bi++;
            }

            // Every wire despawn key must have matched an actual baseline entity
            if (di != despawnCount) return Reject(ComponentSnapshotError.BaselineEntityMissing, out error);

            header = value;
            outputCount = outIdx;
            error = ComponentSnapshotError.None;
            return true;
        }

        private bool TryAdvanceBaselineOrSkipDespawn(
            in ComponentStateRecord<TState> baseRec,
            ReadOnlySpan<byte> frame,
            int despawnCount,
            ref int despawnIdx,
            Span<ComponentStateRecord<TState>> outputRecords,
            ref int outIdx,
            out ComponentSnapshotError error)
        {
            error = ComponentSnapshotError.None;
            if (despawnIdx < despawnCount)
            {
                var dKey = ReadKey(frame.Slice(DeltaHeaderSize + despawnIdx * EntityKeySize, EntityKeySize));
                if (dKey.NetworkId < baseRec.Entity.NetworkId)
                {
                    return Reject(ComponentSnapshotError.BaselineEntityMissing, out error);
                }
                if (dKey.NetworkId == baseRec.Entity.NetworkId)
                {
                    if (dKey.SpawnGeneration != baseRec.Entity.SpawnGeneration)
                    {
                        return Reject(ComponentSnapshotError.BaselineEntityMissing, out error);
                    }
                    despawnIdx++;
                    return true;
                }
            }

            if (outIdx >= m_Limits.MaxRecords) return Reject(ComponentSnapshotError.TooManyRecords, out error);
            if (outIdx >= outputRecords.Length) return Reject(ComponentSnapshotError.ScratchTooSmall, out error);
            outputRecords[outIdx++] = baseRec;
            return true;
        }

        private bool TryAppendFullDeltaRecord(
            ref TCodec codec,
            in ComponentStateRecord<TState> record,
            uint stateBits,
            int stateBytes,
            Span<byte> destination,
            int maxAllowedBytes,
            ref int offset,
            out ComponentSnapshotError error)
        {
            int needed = EntityKeySize + 1 + stateBytes;
            if (offset + needed > maxAllowedBytes)
            {
                return Reject(offset + needed > m_Limits.MaxFrameBytes
                    ? ComponentSnapshotError.FrameTooLarge
                    : ComponentSnapshotError.DestinationTooSmall, out error);
            }
            WriteKey(record.Entity, destination.Slice(offset, EntityKeySize));
            destination[offset + EntityKeySize] = DeltaModeFull;
            var payload = destination.Slice(offset + EntityKeySize + 1, stateBytes);
            payload.Clear();
            var state = record.State;
            if (!WriteState(ref codec, in state, payload, stateBits, out error)) return false;
            offset += needed;
            return true;
        }

        private static int CountDespawns(
            ReadOnlySpan<ComponentStateRecord<TState>> baseline,
            ReadOnlySpan<ComponentStateRecord<TState>> current)
        {
            int despawns = 0, bi = 0, ci = 0;
            while (bi < baseline.Length)
            {
                if (ci >= current.Length || baseline[bi].Entity.NetworkId < current[ci].Entity.NetworkId)
                {
                    despawns++;
                    bi++;
                }
                else if (current[ci].Entity.NetworkId < baseline[bi].Entity.NetworkId)
                {
                    ci++;
                }
                else
                {
                    bi++;
                    ci++;
                }
            }
            return despawns;
        }

        private static bool TryReadDeltaHeader(ReadOnlySpan<byte> frame, out ComponentDeltaSnapshotHeader value,
            out ComponentSnapshotError error)
        {
            value = default;
            if (frame.Length < DeltaHeaderSize) return Reject(ComponentSnapshotError.HeaderTruncated, out error);
            if (BinaryPrimitives.ReadUInt32LittleEndian(frame) != DeltaMagic) return Reject(ComponentSnapshotError.InvalidMagic, out error);
            if (BinaryPrimitives.ReadUInt16LittleEndian(frame.Slice(VersionOffset)) != CurrentVersion)
                return Reject(ComponentSnapshotError.UnsupportedVersion, out error);
            if (BinaryPrimitives.ReadUInt16LittleEndian(frame.Slice(HeaderSizeOffset)) != DeltaHeaderSize)
                return Reject(ComponentSnapshotError.InvalidHeaderSize, out error);

            ulong sessionEpoch = BinaryPrimitives.ReadUInt64LittleEndian(frame.Slice(SessionEpochOffset));
            uint worldEpoch = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(WorldEpochOffset));
            ulong snapshotId = BinaryPrimitives.ReadUInt64LittleEndian(frame.Slice(SnapshotIdOffset));
            uint serverTick = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(ServerTickOffset));
            uint processedTick = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(ProcessedCommandTickOffset));
            ushort schemaId = BinaryPrimitives.ReadUInt16LittleEndian(frame.Slice(ComponentSchemaOffset));
            ushort codecRev = BinaryPrimitives.ReadUInt16LittleEndian(frame.Slice(CodecRevisionOffset));
            uint stateBits = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(StateBitsOffset));
            uint changedCount = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(EntityCountOffset));
            uint baselineTick = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(BaselineTickOffset));
            uint despawnCount = BinaryPrimitives.ReadUInt32LittleEndian(frame.Slice(DespawnCountOffset));

            if (sessionEpoch == 0 || worldEpoch == 0 || snapshotId == 0 || serverTick == 0 || baselineTick == 0
                || baselineTick >= serverTick || schemaId == 0 || codecRev == 0 || processedTick > serverTick)
            {
                return Reject(ComponentSnapshotError.InvalidHeader, out error);
            }

            value = new ComponentDeltaSnapshotHeader(
                sessionEpoch, worldEpoch, snapshotId, serverTick, baselineTick,
                processedTick, schemaId, codecRev, stateBits, changedCount, despawnCount);
            error = ComponentSnapshotError.None;
            return true;
        }

        private static void WriteDeltaHeader(in ComponentDeltaSnapshotHeader value, Span<byte> bytes)
        {
            BinaryPrimitives.WriteUInt32LittleEndian(bytes, DeltaMagic);
            BinaryPrimitives.WriteUInt16LittleEndian(bytes.Slice(VersionOffset), CurrentVersion);
            BinaryPrimitives.WriteUInt16LittleEndian(bytes.Slice(HeaderSizeOffset), DeltaHeaderSize);
            BinaryPrimitives.WriteUInt64LittleEndian(bytes.Slice(SessionEpochOffset), value.SessionEpoch);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(WorldEpochOffset), value.WorldEpoch);
            BinaryPrimitives.WriteUInt64LittleEndian(bytes.Slice(SnapshotIdOffset), value.SnapshotId);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(ServerTickOffset), value.ServerTick);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(ProcessedCommandTickOffset), value.LastProcessedCommandTick);
            BinaryPrimitives.WriteUInt16LittleEndian(bytes.Slice(ComponentSchemaOffset), value.ComponentSchemaId);
            BinaryPrimitives.WriteUInt16LittleEndian(bytes.Slice(CodecRevisionOffset), value.CodecRevision);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(StateBitsOffset), value.StateBitCount);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(EntityCountOffset), value.ChangedEntityCount);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(BaselineTickOffset), value.BaselineServerTick);
            BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(DespawnCountOffset), value.DespawnedEntityCount);
        }
    }
}
