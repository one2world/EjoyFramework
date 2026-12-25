using System;
using System.Buffers.Binary;

namespace EjoyFramework.GamePlay.Netcode.Session
{
    /// <summary>EJTB v1. Each length-prefixed entry is a complete EJTI frame.
    /// The envelope is validated before admission. Individual ticks remain independent.</summary>
    public static class TickInputBatchCodec
    {
        private const uint Magic = 0x42544A45;
        private const int HeaderSize = 6;
        public const int MaxBytes = 1100;
        public const int MaxFrames = 32;

        public ref struct Writer
        {
            private readonly Span<byte> buffer;
            public int BytesWritten { get; private set; }
            public int Count { get; private set; }

            public Writer(Span<byte> destination)
            {
                buffer = destination.Slice(0, Math.Min(destination.Length, MaxBytes));
                BytesWritten = Count = 0;
            }

            /// <summary>False leaves the current batch intact. Flush and retry, or send a large frame singly.</summary>
            public bool TryAppend(ReadOnlySpan<byte> frame)
            {
                int start = Count == 0 ? HeaderSize : BytesWritten;
                if (Count >= MaxFrames || frame.Length < TickInputFrameCodec.HeaderSize ||
                    frame.Length > buffer.Length - start - 2 || BinaryPrimitives.ReadUInt32LittleEndian(frame) != TickInputFrameCodec.Magic)
                    return false;
                frame.CopyTo(buffer.Slice(start + 2));
                BinaryPrimitives.WriteUInt16LittleEndian(buffer.Slice(start), (ushort)frame.Length);
                if (Count == 0)
                {
                    BinaryPrimitives.WriteUInt32LittleEndian(buffer, Magic);
                    buffer[4] = 1;
                }
                buffer[5] = (byte)++Count;
                BytesWritten = start + 2 + frame.Length;
                return true;
            }
        }

        internal static bool IsBatch(ReadOnlySpan<byte> packet) =>
            packet.Length >= 4 && BinaryPrimitives.ReadUInt32LittleEndian(packet) == Magic;

        public static bool TryOpen(ReadOnlySpan<byte> packet, out Reader reader)
        {
            reader = default;
            if (packet.Length < HeaderSize || packet.Length > MaxBytes || !IsBatch(packet) ||
                packet[4] != 1 || packet[5] == 0 || packet[5] > MaxFrames) return false;
            var body = packet.Slice(HeaderSize);
            var rest = body;
            for (int i = 0; i < packet[5]; i++)
            {
                if (rest.Length < 2) return false;
                int length = BinaryPrimitives.ReadUInt16LittleEndian(rest);
                if (length < TickInputFrameCodec.HeaderSize || length > rest.Length - 2) return false;
                rest = rest.Slice(2 + length);
            }
            if (!rest.IsEmpty) return false;
            reader = new Reader(body, packet[5]);
            return true;
        }

        public ref struct Reader
        {
            private ReadOnlySpan<byte> remaining;
            public int Count { get; }
            internal Reader(ReadOnlySpan<byte> body, int count) { remaining = body; Count = count; }
            public bool TryRead(out ReadOnlySpan<byte> frame)
            {
                frame = default;
                if (remaining.IsEmpty) return false;
                int length = BinaryPrimitives.ReadUInt16LittleEndian(remaining);
                frame = remaining.Slice(2, length);
                remaining = remaining.Slice(2 + length);
                return true;
            }
        }
    }
}
