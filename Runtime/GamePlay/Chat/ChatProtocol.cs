//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Text;

namespace EjoyFramework.GamePlay.Chat
{
    /// <summary>
    /// 实时局内会话聊天频道枚举（对齐 UI04：All / Team / Whisper / System；与 LiveOps 大厅字符串房间频道并存无冲突）。
    /// </summary>
    public enum SessionChatChannel : byte
    {
        All = 0,
        Team = 1,
        Whisper = 2,
        System = 3,
    }

    public enum SessionChatPacketKind : byte
    {
        ClientRegisterProfile = 1,
        ClientChatRequest = 2,
        ServerChatDelivery = 3,
        ServerRosterSnapshot = 4,
        ServerChatRejected = 5,
    }

    public enum SessionChatRejectReason : byte
    {
        None = 0,
        RateLimited = 1,
        EmptyMessage = 2,
        TargetNotFound = 3,
        NoRecentWhisperSender = 4,
        Unauthorized = 5,
    }

    /// <summary>
    /// 会话在线成员名册条目（对齐 UI04 / NET02：PlayerId、TeamId、PingMs、去重后唯一 PlayerName）。
    /// </summary>
    public readonly struct SessionRosterEntry : IEquatable<SessionRosterEntry>
    {
        public int PlayerId { get; }
        public int TeamId { get; }
        public ushort PingMs { get; }
        public string PlayerName { get; }

        public SessionRosterEntry(int playerId, int teamId, ushort pingMs, string playerName)
        {
            PlayerId = playerId;
            TeamId = teamId;
            PingMs = pingMs;
            PlayerName = playerName ?? string.Empty;
        }

        public bool Equals(SessionRosterEntry other)
        {
            return PlayerId == other.PlayerId
                && TeamId == other.TeamId
                && PingMs == other.PingMs
                && string.Equals(PlayerName, other.PlayerName, StringComparison.Ordinal);
        }

        public override bool Equals(object obj) => obj is SessionRosterEntry other && Equals(other);

        public override int GetHashCode()
        {
            unchecked
            {
                int h = PlayerId;
                h = (h * 397) ^ TeamId;
                h = (h * 397) ^ PingMs;
                h = (h * 397) ^ (PlayerName?.GetHashCode() ?? 0);
                return h;
            }
        }
    }

    /// <summary>
    /// 权威下发的局内聊天消息载体。
    /// </summary>
    public readonly struct SessionChatMessage
    {
        public uint MessageId { get; }
        public SessionChatChannel Channel { get; }
        public int SenderPlayerId { get; }
        public int TargetPlayerId { get; }
        public int TeamId { get; }
        public string SenderName { get; }
        public string Content { get; }

        public SessionChatMessage(
            uint messageId,
            SessionChatChannel channel,
            int senderPlayerId,
            int targetPlayerId,
            int teamId,
            string senderName,
            string content)
        {
            MessageId = messageId;
            Channel = channel;
            SenderPlayerId = senderPlayerId;
            TargetPlayerId = targetPlayerId;
            TeamId = teamId;
            SenderName = senderName ?? string.Empty;
            Content = content ?? string.Empty;
        }
    }

    /// <summary>
    /// 客户端上行的局内聊天请求载荷。
    /// </summary>
    public readonly struct SessionChatRequest
    {
        public SessionChatChannel Channel { get; }
        public bool IsReply { get; }
        public int TargetPlayerId { get; }
        public string TargetPlayerName { get; }
        public string Content { get; }

        public SessionChatRequest(
            SessionChatChannel channel,
            string content,
            int targetPlayerId = 0,
            string targetPlayerName = null,
            bool isReply = false)
        {
            Channel = channel;
            IsReply = isReply;
            TargetPlayerId = targetPlayerId;
            TargetPlayerName = targetPlayerName ?? string.Empty;
            Content = content ?? string.Empty;
        }
    }

    /// <summary>
    /// 零反射紧凑二进制编解码器（Magic <c>ECHT</c>，Little-Endian）。
    /// </summary>
    public static class SessionChatCodec
    {
        public const uint Magic = 0x54484345; // "ECHT"
        public const byte Version = 1;
        public const int HeaderBytes = 6;     // [Magic:4][Version:1][Kind:1]
        public const int MaxNameBytes = 64;
        public const int MaxContentBytes = 512;
        public const int MaxRosterEntries = 128;

        public static bool TryPeekKind(ReadOnlySpan<byte> packet, out SessionChatPacketKind kind)
        {
            kind = default;
            if (packet.Length < HeaderBytes) return false;
            if (BinaryPrimitives.ReadUInt32LittleEndian(packet) != Magic || packet[4] != Version) return false;
            byte raw = packet[5];
            if (raw < (byte)SessionChatPacketKind.ClientRegisterProfile || raw > (byte)SessionChatPacketKind.ServerChatRejected)
                return false;
            kind = (SessionChatPacketKind)raw;
            return true;
        }

        public static bool TryWriteRegisterProfile(string requestedName, int preferredTeamId, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (!TryWriteHeader(SessionChatPacketKind.ClientRegisterProfile, destination, out int offset)) return false;
            if (offset + 4 > destination.Length) return false;
            BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset, 4), preferredTeamId);
            offset += 4;
            if (!TryWriteString(requestedName, MaxNameBytes, destination, ref offset)) return false;
            bytesWritten = offset;
            return true;
        }

        public static bool TryReadRegisterProfile(ReadOnlySpan<byte> packet, out string requestedName, out int preferredTeamId)
        {
            requestedName = string.Empty;
            preferredTeamId = 0;
            if (!TryPeekKind(packet, out var kind) || kind != SessionChatPacketKind.ClientRegisterProfile) return false;
            int offset = HeaderBytes;
            if (offset + 4 > packet.Length) return false;
            preferredTeamId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset, 4));
            offset += 4;
            if (!TryReadString(packet, MaxNameBytes, ref offset, out requestedName)) return false;
            return offset == packet.Length;
        }

        public static bool TryWriteChatRequest(in SessionChatRequest request, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (!TryWriteHeader(SessionChatPacketKind.ClientChatRequest, destination, out int offset)) return false;
            if (offset + 6 > destination.Length) return false;
            destination[offset++] = (byte)request.Channel;
            destination[offset++] = request.IsReply ? (byte)1 : (byte)0;
            BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset, 4), request.TargetPlayerId);
            offset += 4;
            if (!TryWriteString(request.TargetPlayerName, MaxNameBytes, destination, ref offset)) return false;
            if (!TryWriteString(request.Content, MaxContentBytes, destination, ref offset)) return false;
            bytesWritten = offset;
            return true;
        }

        public static bool TryReadChatRequest(ReadOnlySpan<byte> packet, out SessionChatRequest request)
        {
            request = default;
            if (!TryPeekKind(packet, out var kind) || kind != SessionChatPacketKind.ClientChatRequest) return false;
            int offset = HeaderBytes;
            if (offset + 6 > packet.Length) return false;
            byte rawChannel = packet[offset++];
            if (rawChannel > (byte)SessionChatChannel.System) return false;
            bool isReply = packet[offset++] != 0;
            int targetId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset, 4));
            offset += 4;
            if (!TryReadString(packet, MaxNameBytes, ref offset, out string targetName)) return false;
            if (!TryReadString(packet, MaxContentBytes, ref offset, out string content)) return false;
            if (offset != packet.Length) return false;
            request = new SessionChatRequest((SessionChatChannel)rawChannel, content, targetId, targetName, isReply);
            return true;
        }

        public static bool TryWriteChatDelivery(in SessionChatMessage message, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (!TryWriteHeader(SessionChatPacketKind.ServerChatDelivery, destination, out int offset)) return false;
            if (offset + 17 > destination.Length) return false;
            BinaryPrimitives.WriteUInt32LittleEndian(destination.Slice(offset, 4), message.MessageId);
            offset += 4;
            destination[offset++] = (byte)message.Channel;
            BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset, 4), message.SenderPlayerId);
            offset += 4;
            BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset, 4), message.TargetPlayerId);
            offset += 4;
            BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset, 4), message.TeamId);
            offset += 4;
            if (!TryWriteString(message.SenderName, MaxNameBytes, destination, ref offset)) return false;
            if (!TryWriteString(message.Content, MaxContentBytes, destination, ref offset)) return false;
            bytesWritten = offset;
            return true;
        }

        public static bool TryReadChatDelivery(ReadOnlySpan<byte> packet, out SessionChatMessage message)
        {
            message = default;
            if (!TryPeekKind(packet, out var kind) || kind != SessionChatPacketKind.ServerChatDelivery) return false;
            int offset = HeaderBytes;
            if (offset + 17 > packet.Length) return false;
            uint msgId = BinaryPrimitives.ReadUInt32LittleEndian(packet.Slice(offset, 4));
            offset += 4;
            byte rawChannel = packet[offset++];
            if (rawChannel > (byte)SessionChatChannel.System) return false;
            int senderId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset, 4));
            offset += 4;
            int targetId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset, 4));
            offset += 4;
            int teamId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset, 4));
            offset += 4;
            if (!TryReadString(packet, MaxNameBytes, ref offset, out string senderName)) return false;
            if (!TryReadString(packet, MaxContentBytes, ref offset, out string content)) return false;
            if (offset != packet.Length) return false;
            message = new SessionChatMessage(msgId, (SessionChatChannel)rawChannel, senderId, targetId, teamId, senderName, content);
            return true;
        }

        public static bool TryWriteRosterSnapshot(ReadOnlySpan<SessionRosterEntry> entries, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (entries.Length > MaxRosterEntries) return false;
            if (!TryWriteHeader(SessionChatPacketKind.ServerRosterSnapshot, destination, out int offset)) return false;
            if (offset + 2 > destination.Length) return false;
            BinaryPrimitives.WriteUInt16LittleEndian(destination.Slice(offset, 2), (ushort)entries.Length);
            offset += 2;
            for (int i = 0; i < entries.Length; i++)
            {
                if (offset + 10 > destination.Length) return false;
                var e = entries[i];
                BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset, 4), e.PlayerId);
                BinaryPrimitives.WriteInt32LittleEndian(destination.Slice(offset + 4, 4), e.TeamId);
                BinaryPrimitives.WriteUInt16LittleEndian(destination.Slice(offset + 8, 2), e.PingMs);
                offset += 10;
                if (!TryWriteString(e.PlayerName, MaxNameBytes, destination, ref offset)) return false;
            }
            bytesWritten = offset;
            return true;
        }

        public static bool TryReadRosterSnapshot(ReadOnlySpan<byte> packet, List<SessionRosterEntry> output)
        {
            if (output == null) throw new ArgumentNullException(nameof(output));
            output.Clear();
            if (!TryPeekKind(packet, out var kind) || kind != SessionChatPacketKind.ServerRosterSnapshot) return false;
            int offset = HeaderBytes;
            if (offset + 2 > packet.Length) return false;
            ushort count = BinaryPrimitives.ReadUInt16LittleEndian(packet.Slice(offset, 2));
            offset += 2;
            if (count > MaxRosterEntries) return false;

            for (int i = 0; i < count; i++)
            {
                if (offset + 10 > packet.Length) { output.Clear(); return false; }
                int playerId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset, 4));
                int teamId = BinaryPrimitives.ReadInt32LittleEndian(packet.Slice(offset + 4, 4));
                ushort pingMs = BinaryPrimitives.ReadUInt16LittleEndian(packet.Slice(offset + 8, 2));
                offset += 10;
                if (!TryReadString(packet, MaxNameBytes, ref offset, out string name))
                {
                    output.Clear();
                    return false;
                }
                output.Add(new SessionRosterEntry(playerId, teamId, pingMs, name));
            }

            if (offset != packet.Length)
            {
                output.Clear();
                return false;
            }
            return true;
        }

        public static bool TryWriteChatRejected(SessionChatRejectReason reason, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (!TryWriteHeader(SessionChatPacketKind.ServerChatRejected, destination, out int offset)) return false;
            if (offset + 1 > destination.Length) return false;
            destination[offset++] = (byte)reason;
            bytesWritten = offset;
            return true;
        }

        public static bool TryReadChatRejected(ReadOnlySpan<byte> packet, out SessionChatRejectReason reason)
        {
            reason = SessionChatRejectReason.None;
            if (!TryPeekKind(packet, out var kind) || kind != SessionChatPacketKind.ServerChatRejected) return false;
            if (packet.Length != HeaderBytes + 1) return false;
            byte raw = packet[HeaderBytes];
            if (raw > (byte)SessionChatRejectReason.Unauthorized) return false;
            reason = (SessionChatRejectReason)raw;
            return true;
        }

        private static bool TryWriteHeader(SessionChatPacketKind kind, Span<byte> destination, out int offset)
        {
            offset = 0;
            if (destination.Length < HeaderBytes) return false;
            BinaryPrimitives.WriteUInt32LittleEndian(destination, Magic);
            destination[4] = Version;
            destination[5] = (byte)kind;
            offset = HeaderBytes;
            return true;
        }

        private static bool TryWriteString(string text, int maxUtf8Bytes, Span<byte> destination, ref int offset)
        {
            if (offset + 2 > destination.Length) return false;
            if (string.IsNullOrEmpty(text))
            {
                BinaryPrimitives.WriteUInt16LittleEndian(destination.Slice(offset, 2), 0);
                offset += 2;
                return true;
            }

            Span<byte> scratch = stackalloc byte[MaxContentBytes];
            int cap = Math.Min(maxUtf8Bytes, scratch.Length);
            Encoder encoder = Encoding.UTF8.GetEncoder();
            encoder.Convert(text.AsSpan(), scratch.Slice(0, cap), flush: true, out _, out int bytesUsed, out _);
            if (offset + 2 + bytesUsed > destination.Length) return false;
            BinaryPrimitives.WriteUInt16LittleEndian(destination.Slice(offset, 2), (ushort)bytesUsed);
            offset += 2;
            scratch.Slice(0, bytesUsed).CopyTo(destination.Slice(offset, bytesUsed));
            offset += bytesUsed;
            return true;
        }

        private static bool TryReadString(ReadOnlySpan<byte> packet, int maxUtf8Bytes, ref int offset, out string value)
        {
            value = string.Empty;
            if (offset + 2 > packet.Length) return false;
            ushort byteLen = BinaryPrimitives.ReadUInt16LittleEndian(packet.Slice(offset, 2));
            offset += 2;
            if (byteLen > maxUtf8Bytes || offset + byteLen > packet.Length) return false;
            if (byteLen == 0) return true;
            value = Encoding.UTF8.GetString(packet.Slice(offset, byteLen));
            offset += byteLen;
            return true;
        }
    }
}
