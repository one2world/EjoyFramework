//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>
    /// 通用非阻塞 UDP SQP 服务器列表查询客户端（NET09）。
    /// 支持对候选端点集合周期性轮询，执行 Challenge -> Query 两步握手并测算精确往返延迟 <c>PingMs</c>。
    /// </summary>
    public sealed class ServerQueryClient : IDisposable
    {
        private enum ProbeStage : byte
        {
            Idle = 0,
            AwaitingChallenge = 1,
            AwaitingQueryResponse = 2,
        }

        private sealed class EndpointProbe
        {
            public IPEndPoint EndPoint;
            public ProbeStage Stage;
            public uint ChallengeId;
            public double StageSentAtSeconds;
            public double QuerySentAtSeconds;
            public bool HasResult;
            public ServerQueryResult LatestResult;
        }

        private readonly Dictionary<IPEndPoint, EndpointProbe> m_Probes = new Dictionary<IPEndPoint, EndpointProbe>();
        private readonly List<EndpointProbe> m_ScratchProbes = new List<EndpointProbe>();
        private readonly byte[] m_ReceiveBuffer = new byte[ServerQueryCodec.MaxDatagramBytes];
        private readonly byte[] m_SendBuffer = new byte[32];
        private readonly Stopwatch m_Clock = Stopwatch.StartNew();

        private Socket m_Socket;
        private double m_PollIntervalSeconds;
        private double m_RequestTimeoutSeconds;
        private double m_RefreshElapsedSeconds;

        public bool IsRunning => m_Socket != null;
        public int LocalPort => m_Socket == null ? 0 : ((IPEndPoint)m_Socket.LocalEndPoint).Port;
        public int EndpointCount => m_Probes.Count;

        public double PollIntervalSeconds
        {
            get => m_PollIntervalSeconds;
            set
            {
                if (double.IsNaN(value) || double.IsInfinity(value) || value < 0.1)
                    throw new ArgumentOutOfRangeException(nameof(value));
                m_PollIntervalSeconds = value;
            }
        }

        public double RequestTimeoutSeconds
        {
            get => m_RequestTimeoutSeconds;
            set
            {
                if (double.IsNaN(value) || double.IsInfinity(value) || value < 0.05)
                    throw new ArgumentOutOfRangeException(nameof(value));
                m_RequestTimeoutSeconds = value;
            }
        }

        public event Action<ServerQueryResult> OnServerResponded;
        public event Action<IPEndPoint> OnServerTimedOut;

        public ServerQueryClient(double pollIntervalSeconds = 2.0, double requestTimeoutSeconds = 1.0)
        {
            PollIntervalSeconds = pollIntervalSeconds;
            RequestTimeoutSeconds = requestTimeoutSeconds;
        }

        public void Start(int localPort = 0)
        {
            if (m_Socket != null) throw new InvalidOperationException("ServerQueryClient is already started.");
            if (localPort < 0 || localPort > 65535) throw new ArgumentOutOfRangeException(nameof(localPort));

            var socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
            try
            {
                socket.Bind(new IPEndPoint(IPAddress.Any, localPort));
                socket.Blocking = false;
            }
            catch
            {
                socket.Dispose();
                throw;
            }
            m_Socket = socket;
            m_RefreshElapsedSeconds = m_PollIntervalSeconds; // 首次 Update 立即触发一轮探测
        }

        public void Stop()
        {
            m_Socket?.Dispose();
            m_Socket = null;
            foreach (var probe in m_Probes.Values)
            {
                probe.Stage = ProbeStage.Idle;
                probe.ChallengeId = 0;
            }
        }

        public void Dispose() => Stop();

        public void SetEndpoints(IEnumerable<IPEndPoint> endpoints)
        {
            m_Probes.Clear();
            if (endpoints == null) return;
            foreach (var ep in endpoints)
            {
                if (ep != null) AddEndpoint(ep);
            }
        }

        public bool AddEndpoint(IPEndPoint endpoint)
        {
            if (endpoint == null) throw new ArgumentNullException(nameof(endpoint));
            if (endpoint.AddressFamily != AddressFamily.InterNetwork || endpoint.Port <= 0 || endpoint.Port > 65535)
                throw new ArgumentException("Valid IPv4 endpoint is required.", nameof(endpoint));
            if (m_Probes.ContainsKey(endpoint)) return false;
            m_Probes.Add(endpoint, new EndpointProbe { EndPoint = endpoint });
            return true;
        }

        public bool RemoveEndpoint(IPEndPoint endpoint)
        {
            return endpoint != null && m_Probes.Remove(endpoint);
        }

        public void ClearEndpoints() => m_Probes.Clear();

        public void RefreshAll()
        {
            if (m_Socket == null) throw new InvalidOperationException("Call Start() before RefreshAll().");
            double now = NowSeconds;
            foreach (var probe in m_Probes.Values)
            {
                BeginChallenge(probe, now);
            }
            m_RefreshElapsedSeconds = 0.0;
        }

        /// <summary>启动服务器信息查询。由 Poll 或 Update 接收响应，并通过 OnServerResponded 通知。</summary>
        public void RequestServerInfo(IPEndPoint endpoint)
        {
            if (m_Socket == null) throw new InvalidOperationException("Call Start() before RequestServerInfo().");
            if (endpoint == null) throw new ArgumentNullException(nameof(endpoint));
            if (!m_Probes.TryGetValue(endpoint, out var probe))
            {
                AddEndpoint(endpoint);
                probe = m_Probes[endpoint];
            }
            BeginChallenge(probe, NowSeconds);
        }

        [Obsolete("Use RequestServerInfo. The return value does not indicate delivery.")]
        public bool QueryEndpoint(IPEndPoint endpoint)
        {
            RequestServerInfo(endpoint);
            return true;
        }

        public void Update(double deltaSeconds, int maxPackets = 64)
        {
            if (m_Socket == null) return;
            if (deltaSeconds > 0.0 && !double.IsNaN(deltaSeconds) && !double.IsInfinity(deltaSeconds))
            {
                m_RefreshElapsedSeconds += deltaSeconds;
            }

            Poll(maxPackets);

            double now = NowSeconds;
            SnapshotProbes();
            for (int i = 0; i < m_ScratchProbes.Count; i++)
            {
                var probe = m_ScratchProbes[i];
                if (probe.Stage != ProbeStage.Idle && now - probe.StageSentAtSeconds > m_RequestTimeoutSeconds)
                {
                    probe.Stage = ProbeStage.Idle;
                    probe.ChallengeId = 0;
                    OnServerTimedOut?.Invoke(probe.EndPoint);
                }
            }

            if (m_RefreshElapsedSeconds >= m_PollIntervalSeconds)
            {
                m_RefreshElapsedSeconds = 0.0;
                for (int i = 0; i < m_ScratchProbes.Count; i++)
                {
                    var probe = m_ScratchProbes[i];
                    if (probe.Stage == ProbeStage.Idle)
                    {
                        BeginChallenge(probe, now);
                    }
                }
            }
        }

        public void Poll(int maxPackets = 64)
        {
            if (m_Socket == null || maxPackets <= 0) return;

            for (int i = 0; i < maxPackets && m_Socket != null; i++)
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

                if (!(remote is IPEndPoint endpoint) || length <= 0) continue;
                if (!m_Probes.TryGetValue(endpoint, out var probe)) continue;

                double now = NowSeconds;
                var span = m_ReceiveBuffer.AsSpan(0, length);
                if (probe.Stage == ProbeStage.AwaitingChallenge
                    && ServerQueryCodec.TryReadChallengeResponse(span, out uint challengeId))
                {
                    probe.ChallengeId = challengeId;
                    probe.Stage = ProbeStage.AwaitingQueryResponse;
                    probe.StageSentAtSeconds = now;
                    probe.QuerySentAtSeconds = now;
                    if (ServerQueryCodec.TryWriteQueryRequest(challengeId, SqpChunkFlags.ServerInfo, m_SendBuffer, out int written))
                    {
                        SendRaw(probe.EndPoint, written);
                    }
                }
                else if (probe.Stage == ProbeStage.AwaitingQueryResponse
                    && ServerQueryCodec.TryReadQueryResponse(span, out uint respChallenge, out ServerQueryInfo info)
                    && respChallenge == probe.ChallengeId)
                {
                    float pingMs = (float)Math.Max(0.0, (now - probe.QuerySentAtSeconds) * 1000.0);
                    var result = new ServerQueryResult(probe.EndPoint, info, pingMs, now);
                    probe.HasResult = true;
                    probe.LatestResult = result;
                    probe.Stage = ProbeStage.Idle;
                    probe.ChallengeId = 0;
                    OnServerResponded?.Invoke(result);
                }
            }
        }

        [Obsolete("Use TryGetLatestResult.")]
        public bool TryGetResult(IPEndPoint endpoint, out ServerQueryResult result)
            => TryGetLatestResult(endpoint, out result);

        /// <summary>读取最近一次成功响应。后续超时不会清除缓存，可通过 ReceivedAtSeconds 比较响应先后。</summary>
        public bool TryGetLatestResult(IPEndPoint endpoint, out ServerQueryResult result)
        {
            result = default;
            if (endpoint != null && m_Probes.TryGetValue(endpoint, out var probe) && probe.HasResult)
            {
                result = probe.LatestResult;
                return true;
            }
            return false;
        }

        public void GetResults(List<ServerQueryResult> into)
        {
            if (into == null) throw new ArgumentNullException(nameof(into));
            into.Clear();
            foreach (var probe in m_Probes.Values)
            {
                if (probe.HasResult)
                {
                    into.Add(probe.LatestResult);
                }
            }
        }

        private double NowSeconds => m_Clock.Elapsed.TotalSeconds;

        private void SnapshotProbes()
        {
            m_ScratchProbes.Clear();
            foreach (var p in m_Probes.Values) m_ScratchProbes.Add(p);
        }

        private void BeginChallenge(EndpointProbe probe, double now)
        {
            if (ServerQueryCodec.TryWriteChallengeRequest(m_SendBuffer, out int written))
            {
                probe.Stage = ProbeStage.AwaitingChallenge;
                probe.ChallengeId = 0;
                probe.StageSentAtSeconds = now;
                SendRaw(probe.EndPoint, written);
            }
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
    }
}
