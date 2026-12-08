//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Buffers.Binary;
using System.Net;
using System.Text;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>
    /// SQP（Server Query Protocol）查询块掩码。
    /// </summary>
    [Flags]
    public enum SqpChunkFlags : byte
    {
        None = 0,
        ServerInfo = 1 << 0,
        ServerRules = 1 << 1,
        PlayerInfo = 1 << 2,
        TeamInfo = 1 << 3,
    }

    /// <summary>
    /// SQP 报文类型（网络字节序 Big-Endian 头部第 0 字节）。
    /// </summary>
    public enum SqpMessageType : byte
    {
        Challenge = 0,
        Query = 1,
    }

    /// <summary>
    /// 通用游戏服务器公开查询元数据（对齐 NET09 / Unity SQP ServerInfo 块）。
    /// </summary>
    public struct ServerQueryInfo : IEquatable<ServerQueryInfo>
    {
        public string ServerName;
        public string GameType;
        public string BuildId;
        public string Map;
        public ushort CurrentPlayers;
        public ushort MaxPlayers;
        public ushort Port;

        public ServerQueryInfo(
            string serverName,
            string gameType,
            string map,
            string buildId,
            ushort currentPlayers,
            ushort maxPlayers,
            ushort port)
        {
            ServerName = serverName ?? string.Empty;
            GameType = gameType ?? string.Empty;
            Map = map ?? string.Empty;
            BuildId = buildId ?? string.Empty;
            CurrentPlayers = currentPlayers;
            MaxPlayers = maxPlayers;
            Port = port;
        }

        public bool Equals(ServerQueryInfo other)
        {
            return CurrentPlayers == other.CurrentPlayers
                && MaxPlayers == other.MaxPlayers
                && Port == other.Port
                && string.Equals(ServerName ?? string.Empty, other.ServerName ?? string.Empty, StringComparison.Ordinal)
                && string.Equals(GameType ?? string.Empty, other.GameType ?? string.Empty, StringComparison.Ordinal)
                && string.Equals(BuildId ?? string.Empty, other.BuildId ?? string.Empty, StringComparison.Ordinal)
                && string.Equals(Map ?? string.Empty, other.Map ?? string.Empty, StringComparison.Ordinal);
        }

        public override bool Equals(object obj) => obj is ServerQueryInfo other && Equals(other);

        public override int GetHashCode()
        {
            unchecked
            {
                int hash = CurrentPlayers;
                hash = (hash * 397) ^ MaxPlayers;
                hash = (hash * 397) ^ Port;
                hash = (hash * 397) ^ (ServerName?.GetHashCode() ?? 0);
                hash = (hash * 397) ^ (GameType?.GetHashCode() ?? 0);
                hash = (hash * 397) ^ (BuildId?.GetHashCode() ?? 0);
                hash = (hash * 397) ^ (Map?.GetHashCode() ?? 0);
                return hash;
            }
        }
    }

    /// <summary>
    /// 客户端单次 SQP 服务器查询结果快照（含测算往返 PingMs）。
    /// </summary>
    public readonly struct ServerQueryResult
    {
        public IPEndPoint EndPoint { get; }
        public ServerQueryInfo Info { get; }
        public float PingMs { get; }
        public double ReceivedAtSeconds { get; }

        public ServerQueryResult(IPEndPoint endPoint, ServerQueryInfo info, float pingMs, double receivedAtSeconds)
        {
            EndPoint = endPoint;
            Info = info;
            PingMs = pingMs;
            ReceivedAtSeconds = receivedAtSeconds;
        }
    }

    /// <summary>
    /// 零反射、无 unsafe、纯 Big-Endian 的 SQP 二进制报文编解码器（兼容 Unity SQP 头部与 ServerInfo 块布局）。
    /// </summary>
    public static class ServerQueryCodec
    {
        public const ushort ProtocolVersion = 1;
        public const int HeaderBytes = 5;            // [Type:1][ChallengeId:4 BE]
        public const int QueryRequestBytes = 8;      // [Header:5][Version:2 BE][RequestedChunks:1]
        public const int QueryResponseHeaderBytes = 11; // [Header:5][Version:2 BE][CurrentPacket:1][LastPacket:1][Length:2 BE]
        public const int MaxDatagramBytes = 1400;

        public static bool TryWriteChallengeRequest(Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (destination.Length < HeaderBytes) return false;
            destination[0] = (byte)SqpMessageType.Challenge;
            BinaryPrimitives.WriteUInt32BigEndian(destination.Slice(1, 4), 0u);
            bytesWritten = HeaderBytes;
            return true;
        }

        public static bool TryReadChallengeRequest(ReadOnlySpan<byte> packet)
        {
            return packet.Length == HeaderBytes
                && packet[0] == (byte)SqpMessageType.Challenge
                && BinaryPrimitives.ReadUInt32BigEndian(packet.Slice(1, 4)) == 0u;
        }

        public static bool TryWriteChallengeResponse(uint challengeId, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (challengeId == 0 || destination.Length < HeaderBytes) return false;
            destination[0] = (byte)SqpMessageType.Challenge;
            BinaryPrimitives.WriteUInt32BigEndian(destination.Slice(1, 4), challengeId);
            bytesWritten = HeaderBytes;
            return true;
        }

        public static bool TryReadChallengeResponse(ReadOnlySpan<byte> packet, out uint challengeId)
        {
            challengeId = 0;
            if (packet.Length != HeaderBytes || packet[0] != (byte)SqpMessageType.Challenge) return false;
            challengeId = BinaryPrimitives.ReadUInt32BigEndian(packet.Slice(1, 4));
            return challengeId != 0;
        }

        public static bool TryWriteQueryRequest(uint challengeId, SqpChunkFlags chunks, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (challengeId == 0 || destination.Length < QueryRequestBytes) return false;
            destination[0] = (byte)SqpMessageType.Query;
            BinaryPrimitives.WriteUInt32BigEndian(destination.Slice(1, 4), challengeId);
            BinaryPrimitives.WriteUInt16BigEndian(destination.Slice(5, 2), ProtocolVersion);
            destination[7] = (byte)(chunks == SqpChunkFlags.None ? SqpChunkFlags.ServerInfo : chunks);
            bytesWritten = QueryRequestBytes;
            return true;
        }

        public static bool TryReadQueryRequest(ReadOnlySpan<byte> packet, out uint challengeId, out ushort version, out SqpChunkFlags chunks)
        {
            challengeId = 0;
            version = 0;
            chunks = SqpChunkFlags.None;
            if (packet.Length != QueryRequestBytes || packet[0] != (byte)SqpMessageType.Query) return false;
            challengeId = BinaryPrimitives.ReadUInt32BigEndian(packet.Slice(1, 4));
            version = BinaryPrimitives.ReadUInt16BigEndian(packet.Slice(5, 2));
            chunks = (SqpChunkFlags)packet[7];
            return challengeId != 0 && version == ProtocolVersion;
        }

        public static bool TryWriteQueryResponse(uint challengeId, in ServerQueryInfo info, Span<byte> destination, out int bytesWritten)
        {
            bytesWritten = 0;
            if (challengeId == 0 || destination.Length < QueryResponseHeaderBytes + 4 + 10) return false;

            destination[0] = (byte)SqpMessageType.Query;
            BinaryPrimitives.WriteUInt32BigEndian(destination.Slice(1, 4), challengeId);
            BinaryPrimitives.WriteUInt16BigEndian(destination.Slice(5, 2), ProtocolVersion);
            destination[7] = 0; // CurrentPacket
            destination[8] = 0; // LastPacket

            int bodyStart = QueryResponseHeaderBytes;
            int chunkStart = bodyStart + 4; // reserve 4B Big-Endian ChunkLen
            int offset = chunkStart;

            if (offset + 4 > destination.Length) return false;
            BinaryPrimitives.WriteUInt16BigEndian(destination.Slice(offset, 2), info.CurrentPlayers);
            BinaryPrimitives.WriteUInt16BigEndian(destination.Slice(offset + 2, 2), info.MaxPlayers);
            offset += 4;

            if (!TryWriteUtf8String(info.ServerName, destination, ref offset)) return false;
            if (!TryWriteUtf8String(info.GameType, destination, ref offset)) return false;
            if (!TryWriteUtf8String(info.BuildId, destination, ref offset)) return false;
            if (!TryWriteUtf8String(info.Map, destination, ref offset)) return false;

            if (offset + 2 > destination.Length) return false;
            BinaryPrimitives.WriteUInt16BigEndian(destination.Slice(offset, 2), info.Port);
            offset += 2;

            uint chunkLen = (uint)(offset - chunkStart);
            int totalPayloadLen = offset - bodyStart;
            if (totalPayloadLen > ushort.MaxValue) return false;

            BinaryPrimitives.WriteUInt16BigEndian(destination.Slice(9, 2), (ushort)totalPayloadLen);
            BinaryPrimitives.WriteUInt32BigEndian(destination.Slice(bodyStart, 4), chunkLen);
            bytesWritten = offset;
            return true;
        }

        public static bool TryReadQueryResponse(ReadOnlySpan<byte> packet, out uint challengeId, out ServerQueryInfo info)
        {
            challengeId = 0;
            info = default;
            if (packet.Length < QueryResponseHeaderBytes + 4 + 10) return false;
            if (packet[0] != (byte)SqpMessageType.Query) return false;

            challengeId = BinaryPrimitives.ReadUInt32BigEndian(packet.Slice(1, 4));
            ushort version = BinaryPrimitives.ReadUInt16BigEndian(packet.Slice(5, 2));
            byte currentPacket = packet[7];
            byte lastPacket = packet[8];
            ushort bodyLength = BinaryPrimitives.ReadUInt16BigEndian(packet.Slice(9, 2));

            if (challengeId == 0 || version != ProtocolVersion || currentPacket != 0 || lastPacket != 0)
                return false;
            if (QueryResponseHeaderBytes + bodyLength != packet.Length || bodyLength < 4)
                return false;

            uint chunkLen = BinaryPrimitives.ReadUInt32BigEndian(packet.Slice(QueryResponseHeaderBytes, 4));
            int chunkStart = QueryResponseHeaderBytes + 4;
            if (chunkLen != (uint)(bodyLength - 4)) return false;

            int offset = chunkStart;
            if (offset + 4 > packet.Length) return false;
            ushort currentPlayers = BinaryPrimitives.ReadUInt16BigEndian(packet.Slice(offset, 2));
            ushort maxPlayers = BinaryPrimitives.ReadUInt16BigEndian(packet.Slice(offset + 2, 2));
            offset += 4;

            if (!TryReadUtf8String(packet, ref offset, out string serverName)) return false;
            if (!TryReadUtf8String(packet, ref offset, out string gameType)) return false;
            if (!TryReadUtf8String(packet, ref offset, out string buildId)) return false;
            if (!TryReadUtf8String(packet, ref offset, out string map)) return false;

            if (offset + 2 != packet.Length) return false;
            ushort port = BinaryPrimitives.ReadUInt16BigEndian(packet.Slice(offset, 2));

            info = new ServerQueryInfo(serverName, gameType, map, buildId, currentPlayers, maxPlayers, port);
            return true;
        }

        private static bool TryWriteUtf8String(string value, Span<byte> destination, ref int offset)
        {
            if (offset >= destination.Length) return false;
            if (string.IsNullOrEmpty(value))
            {
                destination[offset++] = 0;
                return true;
            }

            Span<byte> temp = stackalloc byte[255];
            Encoder encoder = Encoding.UTF8.GetEncoder();
            encoder.Convert(value.AsSpan(), temp, flush: true, out _, out int bytesUsed, out _);
            if (offset + 1 + bytesUsed > destination.Length) return false;
            destination[offset++] = (byte)bytesUsed;
            temp.Slice(0, bytesUsed).CopyTo(destination.Slice(offset, bytesUsed));
            offset += bytesUsed;
            return true;
        }

        private static bool TryReadUtf8String(ReadOnlySpan<byte> packet, ref int offset, out string value)
        {
            value = string.Empty;
            if (offset >= packet.Length) return false;
            int byteLen = packet[offset++];
            if (byteLen == 0) return true;
            if (offset + byteLen > packet.Length) return false;
            value = Encoding.UTF8.GetString(packet.Slice(offset, byteLen));
            offset += byteLen;
            return true;
        }
    }
}
