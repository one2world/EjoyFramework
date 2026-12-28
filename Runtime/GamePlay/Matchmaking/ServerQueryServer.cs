//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>
    /// 通用非阻塞 UDP SQP 服务器查询响应端（NET09）。
    /// 采用无状态 HMAC Challenge-Response 两步防反射放大握手：
    /// 5 字节 ChallengeRequest 仅回复 5 字节 ChallengeResponse（1:1 零放大、零槽位分配），
    /// 仅携带合法时间窗内 ChallengeId 的 QueryRequest 才会返回完整 ServerQueryInfo。
    /// </summary>
    public sealed class ServerQueryServer : IDisposable
    {
        private const double ChallengeBucketSeconds = 5.0;

        private readonly byte[] m_ReceiveBuffer = new byte[ServerQueryCodec.MaxDatagramBytes];
        private readonly byte[] m_SendBuffer = new byte[ServerQueryCodec.MaxDatagramBytes];
        private readonly Stopwatch m_Clock = Stopwatch.StartNew();
        private readonly HMACSHA256 m_CookieHmac;
        private Socket m_Socket;
        private ServerQueryInfo m_ServerInfo;

        public bool IsRunning => m_Socket != null;
        public int LocalPort => m_Socket == null ? 0 : ((IPEndPoint)m_Socket.LocalEndPoint).Port;
        public long ChallengeCount { get; private set; }
        public long QueryCount { get; private set; }
        public long RejectedDatagrams { get; private set; }

        public ServerQueryInfo ServerInfo
        {
            get => m_ServerInfo;
            set => m_ServerInfo = value;
        }

        public ServerQueryServer(ServerQueryInfo initialInfo = default)
        {
            m_ServerInfo = initialInfo;
            var key = new byte[32];
            using (var rng = RandomNumberGenerator.Create())
            {
                rng.GetBytes(key);
            }
            m_CookieHmac = new HMACSHA256(key);
        }

        public void Start(int port, IPAddress bindAddress = null)
        {
            if (m_Socket != null) throw new InvalidOperationException("ServerQueryServer is already running.");
            if (port < 0 || port > 65535) throw new ArgumentOutOfRangeException(nameof(port));

            IPAddress bind = bindAddress ?? IPAddress.Any;
            if (bind.AddressFamily != AddressFamily.InterNetwork)
                throw new ArgumentException("IPv4 bind address is required.", nameof(bindAddress));

            var socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
            try
            {
                socket.Bind(new IPEndPoint(bind, port));
                socket.Blocking = false;
            }
            catch
            {
                socket.Dispose();
                throw;
            }
            m_Socket = socket;
        }

        public void Stop()
        {
            m_Socket?.Dispose();
            m_Socket = null;
        }

        public void Dispose()
        {
            Stop();
            m_CookieHmac.Dispose();
        }

        public void Poll(int maxDatagrams = 64)
        {
            if (m_Socket == null || maxDatagrams <= 0) return;

            for (int i = 0; i < maxDatagrams && m_Socket != null; i++)
            {
                EndPoint remote;
                int length;
                try
                {
                    // 空队列是逐帧轮询的常态。就绪后仍可能发生 WouldBlock。
                    if (!m_Socket.Poll(0, SelectMode.SelectRead)) break;
                    remote = new IPEndPoint(IPAddress.Any, 0);
                    length = m_Socket.ReceiveFrom(m_ReceiveBuffer, ref remote);
                }
                catch (SocketException ex) when (ex.SocketErrorCode == SocketError.WouldBlock)
                {
                    break;
                }
                catch (SocketException ex) when (
                    ex.SocketErrorCode == SocketError.ConnectionReset ||
                    ex.SocketErrorCode == SocketError.ConnectionRefused ||
                    ex.SocketErrorCode == SocketError.MessageSize)
                {
                    continue;
                }

                if (!(remote is IPEndPoint endpoint) || length <= 0)
                {
                    RejectedDatagrams++;
                    continue;
                }

                HandleDatagram(endpoint, m_ReceiveBuffer.AsSpan(0, length));
            }
        }

        private void HandleDatagram(IPEndPoint endpoint, ReadOnlySpan<byte> packet)
        {
            if (ServerQueryCodec.TryReadChallengeRequest(packet))
            {
                uint challengeId = ComputeChallenge(endpoint, CurrentBucket());
                if (ServerQueryCodec.TryWriteChallengeResponse(challengeId, m_SendBuffer, out int written))
                {
                    ChallengeCount++;
                    SendRaw(endpoint, written);
                }
                return;
            }

            if (ServerQueryCodec.TryReadQueryRequest(packet, out uint clientChallenge, out _, out SqpChunkFlags chunks))
            {
                if (!IsValidChallenge(endpoint, clientChallenge))
                {
                    RejectedDatagrams++;
                    return;
                }

                if ((chunks & SqpChunkFlags.ServerInfo) != 0 || chunks == SqpChunkFlags.None)
                {
                    if (ServerQueryCodec.TryWriteQueryResponse(clientChallenge, in m_ServerInfo, m_SendBuffer, out int written))
                    {
                        QueryCount++;
                        SendRaw(endpoint, written);
                    }
                }
                return;
            }

            RejectedDatagrams++;
        }

        private void SendRaw(IPEndPoint endpoint, int length)
        {
            if (m_Socket == null) return;
            try
            {
                m_Socket.SendTo(m_SendBuffer, 0, length, SocketFlags.None, endpoint);
            }
            catch (SocketException ex) when (
                ex.SocketErrorCode == SocketError.WouldBlock ||
                ex.SocketErrorCode == SocketError.NoBufferSpaceAvailable ||
                ex.SocketErrorCode == SocketError.ConnectionReset ||
                ex.SocketErrorCode == SocketError.ConnectionRefused)
            {
            }
        }

        private long CurrentBucket() => (long)(m_Clock.Elapsed.TotalSeconds / ChallengeBucketSeconds);

        private bool IsValidChallenge(IPEndPoint endpoint, uint challengeId)
        {
            if (challengeId == 0) return false;
            long bucket = CurrentBucket();
            return challengeId == ComputeChallenge(endpoint, bucket)
                || (bucket > 0 && challengeId == ComputeChallenge(endpoint, bucket - 1));
        }

        private uint ComputeChallenge(IPEndPoint endpoint, long bucket)
        {
            Span<byte> input = stackalloc byte[16];
            Span<byte> hash = stackalloc byte[32];
            input.Clear();
            endpoint.Address.TryWriteBytes(input.Slice(0, 4), out _);
            input[4] = (byte)endpoint.Port;
            input[5] = (byte)(endpoint.Port >> 8);
            ulong b = (ulong)bucket;
            for (int i = 0; i < 8; i++) input[8 + i] = (byte)(b >> (8 * i));

            m_CookieHmac.TryComputeHash(input, hash, out _);
            uint token = (uint)(hash[0] | (hash[1] << 8) | (hash[2] << 16) | (hash[3] << 24));
            return token == 0u ? 1u : token;
        }
    }
}
