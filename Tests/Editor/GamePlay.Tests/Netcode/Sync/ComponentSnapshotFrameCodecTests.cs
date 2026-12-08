using System;
using System.Buffers.Binary;
using EjoyFramework.GamePlay.Netcode.Sync;
using NUnit.Framework;
using static EjoyFramework.GamePlay.Tests.Netcode.Sync.ComponentSnapshotTestData;

namespace EjoyFramework.GamePlay.Tests.Netcode.Sync
{
    public class ComponentSnapshotFrameCodecTests
    {
        [Test]
        public void EncodeMatchesIndependentGoldenAndPreservesUnusedDestination()
        {
            var destination = new byte[80];
            Array.Fill(destination, (byte)0xCC);
            var header = Header();
            Assert.That(Codec().TryEncode(in header, Records(), destination, out int written, out var error), Is.True);
            Assert.That(error, Is.EqualTo(ComponentSnapshotError.None));
            Assert.That(written, Is.EqualTo(68));
            Assert.That(destination.AsSpan(0, written).SequenceEqual(Golden()), Is.True);
            for (int i = written; i < destination.Length; i++) Assert.That(destination[i], Is.EqualTo(0xCC));
        }

        [Test]
        public void DecodeIndependentGoldenPublishesHeaderAndOwnedRecordsOnly()
        {
            var frame = Golden();
            var context = Context();
            var sentinel = Record(99, 99, 99, 1);
            var scratch = new[] { sentinel, sentinel, sentinel };
            Assert.That(Codec().TryDecode(frame, in context, scratch, out var header, out int count, out var error), Is.True);
            Assert.That(error, Is.EqualTo(ComponentSnapshotError.None));
            Assert.That(header, Is.EqualTo(Header()));
            Assert.That(header.SnapshotId, Is.Not.EqualTo((ulong)header.ServerTick));
            Assert.That(count, Is.EqualTo(2));
            Assert.That(scratch[0].Entity.NetworkId, Is.EqualTo(0x01020304u));
            Assert.That(scratch[0].Entity.SpawnGeneration, Is.EqualTo(0x05060708u));
            Assert.That(scratch[0].State.Position, Is.EqualTo(211));
            Assert.That(scratch[0].State.Flags, Is.EqualTo(5));
            Assert.That(scratch[1].Entity.NetworkId, Is.EqualTo(0x11223344u));
            Assert.That(scratch[1].Entity.SpawnGeneration, Is.EqualTo(0x99AABBCCu));
            Assert.That(scratch[1].State.Position, Is.EqualTo(-512));
            Assert.That(scratch[1].State.Flags, Is.Zero);
            Assert.That(scratch[2], Is.EqualTo(sentinel));
        }

        [TestCase(0, 0x44, ComponentSnapshotError.InvalidMagic)]
        [TestCase(2, 0x54, ComponentSnapshotError.InvalidMagic)] // EJTI must not be accepted as EJCS.
        [TestCase(4, 2, ComponentSnapshotError.UnsupportedVersion)]
        [TestCase(5, 1, ComponentSnapshotError.UnsupportedVersion)]
        [TestCase(6, 49, ComponentSnapshotError.InvalidHeaderSize)]
        [TestCase(7, 1, ComponentSnapshotError.InvalidHeaderSize)]
        [TestCase(8, 9, ComponentSnapshotError.SessionEpochMismatch)]
        [TestCase(15, 2, ComponentSnapshotError.SessionEpochMismatch)]
        [TestCase(16, 0x45, ComponentSnapshotError.WorldEpochMismatch)]
        [TestCase(36, 0x35, ComponentSnapshotError.ComponentSchemaMismatch)]
        [TestCase(38, 0x79, ComponentSnapshotError.CodecRevisionMismatch)]
        [TestCase(40, 12, ComponentSnapshotError.StateBitCountMismatch)]
        [TestCase(44, 1, ComponentSnapshotError.FrameLengthMismatch)]
        [TestCase(44, 3, ComponentSnapshotError.FrameLengthMismatch)]
        [TestCase(57, 0x96, ComponentSnapshotError.NonCanonicalPadding)]
        [TestCase(67, 0x20, ComponentSnapshotError.NonCanonicalPadding)]
        public void MalformedFramesNeverPublishSuccessOutputs(int offset, byte value, ComponentSnapshotError expected)
        {
            var frame = Golden();
            frame[offset] = value;
            RejectDecode(frame, expected);
        }

        [TestCase(8, 8)]
        [TestCase(16, 4)]
        [TestCase(20, 8)]
        [TestCase(28, 4)]
        [TestCase(36, 2)]
        [TestCase(38, 2)]
        public void RequiredHeaderIdentitiesAreNonzero(int offset, int length)
        {
            var frame = Golden();
            Array.Clear(frame, offset, length);
            RejectDecode(frame, ComponentSnapshotError.InvalidHeader);
        }

        [TestCase(0)]
        [TestCase(1)]
        [TestCase(2)]
        [TestCase(3)]
        [TestCase(4)]
        [TestCase(5)]
        public void EncoderRejectsZeroIdentitiesBeforeWriting(int field)
        {
            var header = new ComponentSnapshotHeader(field == 0 ? 0UL : 1UL, field == 1 ? 0u : 1u,
                field == 2 ? 0UL : 1UL, field == 3 ? 0u : 1u, 0,
                (ushort)(field == 4 ? 0 : 0x1234), (ushort)(field == 5 ? 0 : 0x5678), 13, 2);
            RejectEncode(header, Records(), ComponentSnapshotError.InvalidHeader);
        }

        [TestCase(0)]
        [TestCase(1)]
        [TestCase(2)]
        [TestCase(3)]
        public void ContextZeroIsNeverAWildcard(int field)
        {
            var context = new ComponentSnapshotContext(field == 0 ? 0UL : 0x0102030405060708UL,
                field == 1 ? 0u : 0x11223344u, (ushort)(field == 2 ? 0 : 0x1234),
                (ushort)(field == 3 ? 0 : 0x5678), 13);
            RejectDecode(Golden(), ComponentSnapshotError.InvalidContext, context);
            RejectDecode(Golden(), ComponentSnapshotError.InvalidContext, default(ComponentSnapshotContext));
        }

        [TestCase(0, ComponentSnapshotError.SessionEpochMismatch)]
        [TestCase(1, ComponentSnapshotError.WorldEpochMismatch)]
        [TestCase(2, ComponentSnapshotError.ComponentSchemaMismatch)]
        [TestCase(3, ComponentSnapshotError.CodecRevisionMismatch)]
        [TestCase(4, ComponentSnapshotError.StateBitCountMismatch)]
        public void EveryExpectedContextFieldMustMatchExactly(int field, ComponentSnapshotError error)
        {
            var context = new ComponentSnapshotContext(field == 0 ? 9UL : 0x0102030405060708UL,
                field == 1 ? 9u : 0x11223344u, (ushort)(field == 2 ? 9 : 0x1234),
                (ushort)(field == 3 ? 9 : 0x5678), field == 4 ? 0u : 13u);
            RejectDecode(Golden(), error, context);
        }

        [TestCase(0u)]
        [TestCase(1u)]
        [TestCase(0x55667788u)]
        public void ProcessedAckMayBeZeroOrEqualServerTickWithoutBeingSnapshotIdentity(uint ack)
        {
            var header = Header(ack: ack, snapshotId: ulong.MaxValue);
            var frame = new byte[68];
            var context = Context();
            var scratch = new ComponentStateRecord<SnapshotTestState>[2];
            Assert.That(Codec().TryEncode(in header, Records(), frame, out _, out _), Is.True);
            Assert.That(Codec().TryDecode(frame, in context, scratch, out var decoded, out _, out _), Is.True);
            Assert.That(decoded.LastProcessedCommandTick, Is.EqualTo(ack));
            Assert.That(decoded.SnapshotId, Is.EqualTo(ulong.MaxValue));
            Assert.That(decoded.ServerTick, Is.EqualTo(0x55667788u));
        }

        [Test]
        public void ProcessedAckAfterServerTickIsRejectedInBothDirections()
        {
            RejectEncode(Header(tick: 10, ack: 11), Records(), ComponentSnapshotError.InvalidHeader);
            var frame = Golden();
            BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(32), 0x55667789);
            RejectDecode(frame, ComponentSnapshotError.InvalidHeader);
        }

        [TestCase(0)]
        [TestCase(1)]
        [TestCase(47)]
        [TestCase(48)]
        [TestCase(57)]
        [TestCase(58)]
        [TestCase(66)]
        [TestCase(67)]
        [TestCase(69)]
        public void RejectsTruncatedHeadersLastRecordsAndTrailingBytes(int length)
        {
            var frame = new byte[length];
            Array.Copy(Golden(), frame, Math.Min(length, 68));
            RejectDecode(frame, length < 48 ? ComponentSnapshotError.HeaderTruncated : ComponentSnapshotError.FrameLengthMismatch);
        }

        [Test]
        public void NullAndDefaultSpansHaveEmptySpanSemantics()
        {
            RejectDecode(null, ComponentSnapshotError.HeaderTruncated);
            RejectDecode(Array.Empty<byte>(), ComponentSnapshotError.HeaderTruncated);
            RejectEncode(Header(), null, ComponentSnapshotError.EntityCountMismatch);
            RejectEncode(Header(0), null, ComponentSnapshotError.DestinationTooSmall, capacity: 0);
            RejectDecode(Golden(), ComponentSnapshotError.ScratchTooSmall, capacity: 0);
            RejectDecode(Golden(), ComponentSnapshotError.ScratchTooSmall, capacity: 1);
            RejectEncode(Header(), Records(), ComponentSnapshotError.DestinationTooSmall, capacity: 67);
        }

        [TestCase(0u, 1u, ComponentSnapshotError.InvalidEntityKey)]
        [TestCase(1u, 0u, ComponentSnapshotError.InvalidEntityKey)]
        [TestCase(0x01020304u, 99u, ComponentSnapshotError.EntityOrderViolation)]
        [TestCase(0x01020304u, 0x05060708u, ComponentSnapshotError.EntityOrderViolation)]
        [TestCase(1u, 1u, ComponentSnapshotError.EntityOrderViolation)]
        public void InvalidFinalRecordKeysFailBeforeAnyEncodingOrScratchWrites(uint id, uint generation, ComponentSnapshotError error)
        {
            var records = Records();
            records[1] = Record(id, generation);
            RejectEncode(Header(), records, error);
            var frame = Golden();
            BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(58), id);
            BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(62), generation);
            var sentinel = Record(99, 99, 99, 1);
            var scratch = new[] { sentinel, sentinel };
            var context = Context();
            Assert.That(Codec().TryDecode(frame, in context, scratch, out var header, out int count, out var actual), Is.False);
            Assert.That(actual, Is.EqualTo(error));
            Assert.That(header, Is.EqualTo(default(ComponentSnapshotHeader)));
            Assert.That(count, Is.Zero);
            Assert.That(scratch, Is.EqualTo(new[] { sentinel, sentinel }));
        }

        [Test]
        public void FirstRecordAlsoRequiresNonzeroNetworkIdAndGeneration()
        {
            foreach (int offset in new[] { 48, 52 })
            {
                var frame = Golden();
                Array.Clear(frame, offset, 4);
                RejectDecode(frame, ComponentSnapshotError.InvalidEntityKey);
            }
            RejectEncode(Header(), new[] { Record(0, 1), Record(2, 1) }, ComponentSnapshotError.InvalidEntityKey);
            RejectEncode(Header(), new[] { Record(1, 0), Record(2, 1) }, ComponentSnapshotError.InvalidEntityKey);
        }

        [Test]
        public void IdentityAndTickMaximaRoundTripWithoutSignedComparisons()
        {
            var records = new[] { Record(1, 1, -512, 0), Record(uint.MaxValue, uint.MaxValue, 511, 5) };
            var header = new ComponentSnapshotHeader(ulong.MaxValue, uint.MaxValue, ulong.MaxValue,
                uint.MaxValue, uint.MaxValue, 0x1234, 0x5678, 13, 2);
            var context = new ComponentSnapshotContext(ulong.MaxValue, uint.MaxValue, 0x1234, 0x5678, 13);
            var frame = new byte[68];
            var scratch = new ComponentStateRecord<SnapshotTestState>[2];
            Assert.That(Codec().TryEncode(in header, records, frame, out _, out _), Is.True);
            Assert.That(Codec().TryDecode(frame, in context, scratch, out var decoded, out int count, out _), Is.True);
            Assert.That(decoded, Is.EqualTo(header));
            Assert.That(count, Is.EqualTo(2));
            Assert.That(scratch, Is.EqualTo(records));
        }

        private readonly struct LargeTestState : IEquatable<LargeTestState>
        {
            public readonly uint A, B, C, D, E, F;
            public LargeTestState(uint a, uint b, uint c, uint d, uint e, uint f)
            { A = a; B = b; C = c; D = d; E = e; F = f; }
            public bool Equals(LargeTestState o) => A == o.A && B == o.B && C == o.C && D == o.D && E == o.E && F == o.F;
        }

        private readonly struct LargeFieldDeltaCodec : IComponentDeltaStateCodec<LargeTestState>
        {
            public ushort ComponentSchemaId => 0x2201;
            public ushort CodecRevision => 1;
            public uint StateBitCount => 192;

            public bool TryWrite(ref EjoyFramework.GamePlay.Netcode.Messages.NetBitWriter writer, in LargeTestState s)
            {
                return writer.TryWriteBits(s.A, 32) && writer.TryWriteBits(s.B, 32) && writer.TryWriteBits(s.C, 32)
                    && writer.TryWriteBits(s.D, 32) && writer.TryWriteBits(s.E, 32) && writer.TryWriteBits(s.F, 32);
            }

            public bool TryRead(ref EjoyFramework.GamePlay.Netcode.Messages.NetBitReader reader, out LargeTestState s)
            {
                s = default;
                if (!reader.TryReadBits(32, out uint a) || !reader.TryReadBits(32, out uint b)
                    || !reader.TryReadBits(32, out uint c) || !reader.TryReadBits(32, out uint d)
                    || !reader.TryReadBits(32, out uint e) || !reader.TryReadBits(32, out uint f)) return false;
                s = new LargeTestState(a, b, c, d, e, f);
                return true;
            }

            public bool TryWriteDelta(ref EjoyFramework.GamePlay.Netcode.Messages.NetBitWriter writer,
                in LargeTestState b, in LargeTestState c, out ulong mask, out uint bits)
            {
                mask = 0; bits = 0;
                if (b.A != c.A) { mask |= 1UL << 0; if (!writer.TryWriteBits(c.A, 32)) return false; bits += 32; }
                if (b.B != c.B) { mask |= 1UL << 1; if (!writer.TryWriteBits(c.B, 32)) return false; bits += 32; }
                if (b.C != c.C) { mask |= 1UL << 2; if (!writer.TryWriteBits(c.C, 32)) return false; bits += 32; }
                if (b.D != c.D) { mask |= 1UL << 3; if (!writer.TryWriteBits(c.D, 32)) return false; bits += 32; }
                if (b.E != c.E) { mask |= 1UL << 4; if (!writer.TryWriteBits(c.E, 32)) return false; bits += 32; }
                if (b.F != c.F) { mask |= 1UL << 5; if (!writer.TryWriteBits(c.F, 32)) return false; bits += 32; }
                return true;
            }

            public bool TryReadDelta(ref EjoyFramework.GamePlay.Netcode.Messages.NetBitReader reader,
                in LargeTestState b, ulong mask, out LargeTestState current)
            {
                current = default;
                if ((mask & ~0x3FUL) != 0) return false;
                uint va = b.A, vb = b.B, vc = b.C, vd = b.D, ve = b.E, vf = b.F;
                if ((mask & (1UL << 0)) != 0 && !reader.TryReadBits(32, out va)) return false;
                if ((mask & (1UL << 1)) != 0 && !reader.TryReadBits(32, out vb)) return false;
                if ((mask & (1UL << 2)) != 0 && !reader.TryReadBits(32, out vc)) return false;
                if ((mask & (1UL << 3)) != 0 && !reader.TryReadBits(32, out vd)) return false;
                if ((mask & (1UL << 4)) != 0 && !reader.TryReadBits(32, out ve)) return false;
                if ((mask & (1UL << 5)) != 0 && !reader.TryReadBits(32, out vf)) return false;
                current = new LargeTestState(va, vb, vc, vd, ve, vf);
                return true;
            }
        }

        [Test]
        public void BaselineDeltaOmitsUnchangedEntitiesAndReconstructsSpawnDespawnAndGenerationReplace()
        {
            var baseline = new ComponentStateRecord<SnapshotTestState>[20];
            for (int i = 0; i < 20; i++)
            {
                baseline[i] = Record((uint)(i + 1), 1, i * 10, 1);
            }

            // Current tick: despawn id=2, modify id=5, replace generation on id=10, spawn id=25; 17 entities unchanged!
            var currentList = new System.Collections.Generic.List<ComponentStateRecord<SnapshotTestState>>();
            for (int i = 0; i < 20; i++)
            {
                uint id = (uint)(i + 1);
                if (id == 2) continue;
                if (id == 5) currentList.Add(Record(5, 1, 333, 4));
                else if (id == 10) currentList.Add(Record(10, 2, -120, 1));
                else currentList.Add(baseline[i]);
            }
            currentList.Add(Record(25, 1, 400, 5));
            var current = currentList.ToArray();

            var codec = Codec();
            var proto = Header();
            var fullHeader = new ComponentSnapshotHeader(proto.SessionEpoch, proto.WorldEpoch, 99, 120, 118, proto.ComponentSchemaId, proto.CodecRevision, proto.StateBitCount, (uint)current.Length);
            var fullBuf = new byte[512];
            var deltaBuf = new byte[512];

            Assert.That(codec.TryEncode(in fullHeader, current, fullBuf, out int fullBytes, out _), Is.True);
            Assert.That(codec.TryEncodeDelta(in fullHeader, baselineServerTick: 115, baseline, current, deltaBuf,
                out var deltaHeader, out int deltaBytes, out var encodeErr), Is.True);
            Assert.That(encodeErr, Is.EqualTo(ComponentSnapshotError.None));
            Assert.That(deltaHeader.ChangedEntityCount, Is.EqualTo(3u));
            Assert.That(deltaHeader.DespawnedEntityCount, Is.EqualTo(1u));
            Assert.That(deltaBytes, Is.LessThan(fullBytes / 2), "Unchanged entities must consume 0 wire bytes in delta frames.");

            var context = Context();
            var reconstructed = new ComponentStateRecord<SnapshotTestState>[32];

            // Wrong baseline tick must fail closed
            Assert.That(codec.TryDecodeDelta(deltaBuf.AsSpan(0, deltaBytes), in context, expectedBaselineServerTick: 114,
                baseline, reconstructed, out _, out int badCount, out var badErr), Is.False);
            Assert.That(badErr, Is.EqualTo(ComponentSnapshotError.BaselineTickMismatch));
            Assert.That(badCount, Is.Zero);

            // Matching baseline tick reconstructs exact authoritative world
            Assert.That(codec.TryDecodeDelta(deltaBuf.AsSpan(0, deltaBytes), in context, expectedBaselineServerTick: 115,
                baseline, reconstructed, out var decodedHeader, out int outCount, out var decodeErr), Is.True);
            Assert.That(decodeErr, Is.EqualTo(ComponentSnapshotError.None));
            Assert.That(decodedHeader, Is.EqualTo(deltaHeader));
            Assert.That(outCount, Is.EqualTo(current.Length));
            Assert.That(reconstructed.AsSpan(0, outCount).ToArray(), Is.EqualTo(current));
        }

        [Test]
        public void FieldMaskDeltaCodecCompressesSingleFieldChangeBelowFullStateRecord()
        {
            var codec = new ComponentSnapshotFrameCodec<LargeTestState, LargeFieldDeltaCodec>(new LargeFieldDeltaCodec());
            var baseline = new[]
            {
                new ComponentStateRecord<LargeTestState>(new NetworkEntityKey(1, 1), new LargeTestState(10, 20, 30, 40, 50, 60)),
                new ComponentStateRecord<LargeTestState>(new NetworkEntityKey(2, 1), new LargeTestState(1, 2, 3, 4, 5, 6)),
            };
            var current = new[]
            {
                new ComponentStateRecord<LargeTestState>(new NetworkEntityKey(1, 1), new LargeTestState(10, 999, 30, 40, 50, 60)),
                baseline[1],
            };
            var header = new ComponentSnapshotHeader(1, 1, 7, 50, 49, 0x2201, 1, 192, 2);
            var context = new ComponentSnapshotContext(1, 1, 0x2201, 1, 192);
            var deltaBuf = new byte[256];

            Assert.That(codec.TryEncodeDelta(in header, 48, baseline, current, deltaBuf, out var writtenHeader, out int bytesWritten, out var err), Is.True);
            Assert.That(err, Is.EqualTo(ComponentSnapshotError.None));
            Assert.That(writtenHeader.ChangedEntityCount, Is.EqualTo(1u));
            // 56B header + 8B key + 1B mode + 12B maskHeader + 4B single field = 81B (< 56 + 8 + 1 + 24 = 89B full single record, << 112B full snapshot)
            Assert.That(bytesWritten, Is.EqualTo(81));

            var output = new ComponentStateRecord<LargeTestState>[4];
            Assert.That(codec.TryDecodeDelta(deltaBuf.AsSpan(0, bytesWritten), in context, 48, baseline, output, out _, out int count, out var decErr), Is.True);
            Assert.That(decErr, Is.EqualTo(ComponentSnapshotError.None));
            Assert.That(count, Is.EqualTo(2));
            Assert.That(output[0].State, Is.EqualTo(current[0].State));
            Assert.That(output[1].State, Is.EqualTo(current[1].State));
        }
    }
}
