using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using EjoyFramework.Core;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    /// <summary>Owner-thread, bounded UDP transport. Defaults to IPv4 loopback.
    /// Reliable messages use stop-and-wait with fragmentation and retransmission; snapshots can use
    /// an independent sequenced channel. Session nonces reject stale traffic, not authenticate users.
    /// No encryption or Internet congestion control is provided.</summary>
    public sealed partial class UdpNetTransport : IBudgetedNetTransport, INetDiagnosticsTransport, IDisposable
    {
        public const int MaximumMessageBytes = 65536;
        internal const int HeaderBytes = 40, FragmentBytes = 1100;
        private const uint Magic = 0x554A5945;
        private enum Kind : byte { Hello = 1, Challenge, Confirm, Ready, Data, Ack, Ping, Bye, Pong }
        private struct FragmentAssembly
        {
            public uint Sequence;
            public ArraySegment<byte> Data;
            public double Started;
            public ulong Mask;
        }
        private struct Pending
        {
            public uint Sequence;
            public ArraySegment<byte> Data;
            public double Sent, FirstSent;
        }

        private sealed class Peer
        {
            public int Id;
            public DatagramEndpoint Endpoint;
            public ulong Nonce, Token;
            public bool Connected;
            public double Seen, ControlSent = -1, HelloSent = -1;
            // Keep the v1 wire counter shared for older receivers.
            public uint SendReliable, ReceiveReliable, SendLoose, LastSequenced, LatestLoose;
            public bool HasSequenced, HasLoose;
            public readonly ReceiveWindow Unordered = new ReceiveWindow();
            public readonly RingBuffer<Pending> Outgoing = new RingBuffer<Pending>(64, RingBufferOverflow.Reject);
            public int OutgoingBytes;
            public const int UnorderedSlots = 4;
            public const int Reliable = UnorderedSlots, Sequenced = Reliable + 1;
            public readonly FragmentAssembly[] Parts = new FragmentAssembly[Sequenced + 1];
            public readonly PeerTelemetry Telemetry = new PeerTelemetry();
        }
        private struct Event
        {
            public Kind Kind;
            public int Id;
            public ArraySegment<byte> Data;
            public NetDisconnectReason Reason;
        }

        private readonly int m_OwnerThreadId = Environment.CurrentManagedThreadId;
        private readonly IPAddress m_BindAddress;
        private readonly double m_RetryIntervalSeconds, m_TimeoutSeconds;
        private readonly int m_MaxPeers;
        private readonly Stopwatch m_Time = Stopwatch.StartNew();
        private readonly Dictionary<int, Peer> m_Peers = new Dictionary<int, Peer>();
        private readonly Dictionary<DatagramEndpoint, uint> m_EndpointEpochs = new Dictionary<DatagramEndpoint, uint>();
        private readonly Queue<Event> m_Events;
        private readonly List<Peer> m_Scratch = new List<Peer>();
        private readonly byte[] m_Receive = new byte[65536], m_Send = new byte[HeaderBytes + FragmentBytes];
        private readonly HMACSHA256 m_CookieHmac;
        private IDatagramSocket m_Socket;
        private Peer m_Client;
        private int m_NextId, m_QueuedBytes, m_Epoch;
        private bool m_Polling;
        public bool IsServer { get; private set; }
        public bool IsClient { get; private set; }
        public NetConnectionState ClientState { get; private set; }
        public NetDisconnectReason LastDisconnectReason { get; private set; }
        public int LocalPort => m_Socket?.LocalPort ?? 0;
        public long Retransmissions { get; private set; }
        public long RejectedDatagrams { get; private set; }
        public long CallbackFailures { get; private set; }
        private readonly EventSubscribers<Action<int>> m_OnClientConnected = new EventSubscribers<Action<int>>();
        public event Action<int> OnClientConnected
        {
            add => m_OnClientConnected.Add(value);
            remove => m_OnClientConnected.Remove(value);
        }
        private readonly EventSubscribers<Action<int, NetDisconnectReason>> m_OnClientDisconnectedWithReason = new EventSubscribers<Action<int, NetDisconnectReason>>();
        public event Action<int, NetDisconnectReason> OnClientDisconnectedWithReason
        {
            add => m_OnClientDisconnectedWithReason.Add(value);
            remove => m_OnClientDisconnectedWithReason.Remove(value);
        }
        private readonly EventSubscribers<Action<int>> m_OnClientDisconnected = new EventSubscribers<Action<int>>();
        public event Action<int> OnClientDisconnected
        {
            add => m_OnClientDisconnected.Add(value);
            remove => m_OnClientDisconnected.Remove(value);
        }
        private readonly EventSubscribers<Action<int, ArraySegment<byte>>> m_OnData = new EventSubscribers<Action<int, ArraySegment<byte>>>();
        public event Action<int, ArraySegment<byte>> OnData
        {
            add => m_OnData.Add(value);
            remove => m_OnData.Remove(value);
        }

        public UdpNetTransport(IPAddress bindAddress = null, int maxPeers = 8, double retrySeconds = 0.1, double timeoutSeconds = 10,
            UdpBufferOptions buffers = null)
        {
            m_BindAddress = bindAddress ?? IPAddress.Loopback;
            if (m_BindAddress.AddressFamily != AddressFamily.InterNetwork) throw new ArgumentException("IPv4 address required.", nameof(bindAddress));
            if (maxPeers < 1 || maxPeers > 128) throw new ArgumentOutOfRangeException(nameof(maxPeers));
            if (double.IsNaN(retrySeconds) || double.IsInfinity(retrySeconds) || retrySeconds < 0.01 || retrySeconds > 2) throw new ArgumentOutOfRangeException(nameof(retrySeconds));
            if (double.IsNaN(timeoutSeconds) || double.IsInfinity(timeoutSeconds) || timeoutSeconds < retrySeconds * 4 || timeoutSeconds > 120) throw new ArgumentOutOfRangeException(nameof(timeoutSeconds));
            m_MaxPeers = maxPeers; m_RetryIntervalSeconds = retrySeconds; m_TimeoutSeconds = timeoutSeconds;
            buffers ??= new UdpBufferOptions(strict: false);
            m_Incoming = new PayloadStorage(buffers);
            m_Outgoing = new PayloadStorage(buffers);
            m_Events = new Queue<Event>(512 + maxPeers * 2 + 4);
            m_Scratch.Capacity = maxPeers;
            var cookieKey = new byte[32];
            using (var rng = RandomNumberGenerator.Create()) rng.GetBytes(cookieKey);
            m_CookieHmac = new HMACSHA256(cookieKey);
        }
        private double Now => m_Time.Elapsed.TotalSeconds;
        private void EnsureOwnerThread() { if (Environment.CurrentManagedThreadId != m_OwnerThreadId) throw new InvalidOperationException("Use the transport on its owner thread."); }
        private void Open(int port)
        {
            if (port < 0 || port > 65535) throw new ArgumentOutOfRangeException(nameof(port));
            m_Socket = OpenDatagramSocket(m_BindAddress, port);
            m_Incoming.Warm(ref m_Buffers);
            m_Outgoing.Warm(ref m_Buffers);
        }
        public void StartServer(int port)
        {
            EnsureOwnerThread(); if (m_Socket != null) throw new InvalidOperationException("Transport is already started.");
            Open(port); IsServer = true; LastDisconnectReason = NetDisconnectReason.None;
        }
        public void Connect(string host, int port)
        {
            EnsureOwnerThread(); if (m_Socket != null) throw new InvalidOperationException("Transport is already started.");
            if (!IPAddress.TryParse(host, out var address) || address.AddressFamily != AddressFamily.InterNetwork || port < 1 || port > 65535)
                throw new ArgumentException("An IPv4 literal and valid destination port are required.");
            Open(0); IsClient = true; ClientState = NetConnectionState.Connecting; LastDisconnectReason = NetDisconnectReason.None;
            double now = Now;
            m_Client = new Peer { Id = NextId(), Endpoint = new DatagramEndpoint(address, port), Nonce = RandomId(), Seen = now, HelloSent = now };
            m_Client.Telemetry.Reset(now);
            m_Peers.Add(m_Client.Id, m_Client); Control(m_Client, Kind.Hello);
        }
        private int NextId() { if (m_NextId == int.MaxValue) throw new InvalidOperationException("Connection ID space exhausted."); return ++m_NextId; }
        private static ulong RandomId()
        {
            var bytes = new byte[8]; using (var rng = RandomNumberGenerator.Create()) rng.GetBytes(bytes);
            ulong value = BitConverter.ToUInt64(bytes, 0); return value == 0 ? 1 : value;
        }
        public void Send(int connectionId, ArraySegment<byte> data, NetDeliveryMethod method = NetDeliveryMethod.ReliableOrdered)
        {
            if (!TrySend(connectionId, data, method))
                throw new InvalidOperationException("Peer unavailable or reliable send budget exhausted.");
        }

        /// <summary>Returns false when disconnected or backpressured. Invalid payloads still throw.</summary>
        public bool TrySend(int connectionId, ArraySegment<byte> data, NetDeliveryMethod method = NetDeliveryMethod.ReliableOrdered)
        {
            EnsureOwnerThread();
            if (data.Count > MaximumMessageBytes) throw new ArgumentOutOfRangeException(nameof(data));
            if (method < NetDeliveryMethod.ReliableOrdered || method > NetDeliveryMethod.UnreliableSequenced)
                throw new ArgumentOutOfRangeException(nameof(method));
            Peer peer = m_Client;
            if (IsServer) m_Peers.TryGetValue(connectionId, out peer);
            if (peer == null || !peer.Connected) return false;
            if (method != NetDeliveryMethod.ReliableOrdered)
            {
                SendFragments(peer, method, unchecked(++peer.SendLoose), data);
                return true;
            }

            if (peer.Outgoing.Count == peer.Outgoing.Capacity || peer.OutgoingBytes + data.Count > 1024 * 1024)
                return false;
            if (!m_Outgoing.TryRent(data.Count, ref m_Buffers, out var copy)) return false;
            if (data.Count != 0) Buffer.BlockCopy(data.Array, data.Offset, copy.Array, 0, data.Count);
            peer.Outgoing.Push(new Pending { Sequence = unchecked(++peer.SendReliable), Data = copy, FirstSent = -1 });
            peer.OutgoingBytes += copy.Count;
            m_Buffers.PendingReliableBytes += copy.Count;
            if (peer.Outgoing.Count == 1) Transmit(peer, ref peer.Outgoing.PeekFront());
            return true;
        }

        public void Broadcast(ArraySegment<byte> data, NetDeliveryMethod method = NetDeliveryMethod.ReliableOrdered)
        {
            EnsureOwnerThread(); if (!IsServer) throw new InvalidOperationException("Server role required.");
            // Each peer owns a separate delivery budget. A full queue must not starve later peers.
            foreach (var peer in m_Peers.Values)
                if (peer.Connected) TrySend(peer.Id, data, method);
        }
        public void Kick(int connectionId) { EnsureOwnerThread(); if (IsServer && m_Peers.TryGetValue(connectionId, out var peer)) Drop(peer, true, NetDisconnectReason.LocalRequest); }
        public void Disconnect()
        {
            EnsureOwnerThread(); if (!IsClient) return;
            LastDisconnectReason = NetDisconnectReason.LocalRequest;
            if (m_Client != null) Drop(m_Client, true, NetDisconnectReason.LocalRequest);
            CloseSocket();
        }
        public void StopServer()
        {
            EnsureOwnerThread(); if (!IsServer) return;
            SnapshotPeers(); foreach (var peer in m_Scratch) Drop(peer, true, NetDisconnectReason.LocalRequest);
            m_EndpointEpochs.Clear();
            CloseSocket();
        }
        public void Shutdown()
        {
            EnsureOwnerThread();
            StopServer();
            Disconnect();
            m_EndpointEpochs.Clear();
            while (m_Events.Count != 0) m_Incoming.Release(m_Events.Dequeue().Data, ref m_Buffers);
            m_Incoming.Close(ref m_Buffers);
            m_Outgoing.Close(ref m_Buffers);
            m_Scratch.Clear();
            m_QueuedBytes = 0;
            m_Epoch++;
        }
        public void Dispose() => Shutdown();
        private void CloseSocket() { m_Socket?.Dispose(); m_Socket = null; IsServer = IsClient = false; ClientState = NetConnectionState.Disconnected; }
        private void Drop(Peer peer, bool notifyRemote, NetDisconnectReason reason = NetDisconnectReason.KeepAliveTimeout)
        {
            if (!m_Peers.Remove(peer.Id)) return;
            for (int i = 0; i < peer.Parts.Length; i++) ReleaseAssembly(ref peer.Parts[i]);
            while (peer.Outgoing.TryPopFront(out var pending)) ReleasePending(pending);
            bool connected = peer.Connected; peer.Connected = false;
            LastDisconnectReason = reason;
            if (IsServer && connected) AdvanceEndpointEpoch(peer.Endpoint);
            if (notifyRemote && (connected || (peer == m_Client && peer.Token != 0))) Control(peer, Kind.Bye);
            if (connected || peer == m_Client) Enqueue(new Event { Kind = Kind.Bye, Id = peer.Id, Reason = reason }, allowReserve: true);
            if (peer == m_Client) { m_Client = null; CloseSocket(); }
        }
        private void SnapshotPeers() { m_Scratch.Clear(); foreach (var peer in m_Peers.Values) m_Scratch.Add(peer); }
        public void Poll() => Poll(256, 4 * 1024 * 1024);
        public void Poll(int maxEvents, int maxDataBytes)
        {
            EnsureOwnerThread(); if (maxEvents < 0 || maxDataBytes < 0) throw new ArgumentOutOfRangeException();
            if (m_Polling) throw new InvalidOperationException("Poll cannot overlap or reenter.");
            m_Polling = true;
            try
            {
                int count = Math.Min(maxEvents, m_Events.Count), bytes = 0, epoch = m_Epoch;
                for (int i = 0; i < count && m_Events.Count > 0 && epoch == m_Epoch; i++)
                {
                    var evt = m_Events.Peek(); int size = evt.Data.Count;
                    // IBudgetedNetTransport discards individual oversize events but defers a partially spent budget.
                    bool oversized = maxDataBytes > 0 && size > maxDataBytes;
                    if (size > maxDataBytes - bytes && !oversized) break;
                    m_Events.Dequeue();
                    m_QueuedBytes -= size;
                    try
                    {
                        if (oversized) { m_Buffers.OversizedDrops++; continue; }
                        bytes += size;
                        Dispatch(evt);
                    }
                    finally
                    {
                        // Shutdown can reopen the transport from a subscriber. Never add the
                        // previous generation's outstanding loan to the new strict inventory.
                        m_Incoming.Release(evt.Data, ref m_Buffers, epoch != m_Epoch);
                    }
                }
                // Incoming events wait until the next Poll; callbacks cannot expand the captured queue.
                if (m_Socket == null) return;
                for (int i = 0; i < 256 && m_Socket != null; i++)
                {
                    DatagramEndpoint remote;
                    int length;
                    try { length = m_Socket.Receive(m_Receive, out remote); }
                    catch (SocketException e) when (e.SocketErrorCode == SocketError.WouldBlock) { break; }
                    catch (SocketException e) when (e.SocketErrorCode == SocketError.ConnectionReset || e.SocketErrorCode == SocketError.ConnectionRefused || e.SocketErrorCode == SocketError.MessageSize) { continue; }
                    if (length < 0) break;
                    Receive(remote, length);
                }
                if (m_Socket == null) return;
                SnapshotPeers(); double now = Now;
                foreach (var peer in m_Scratch)
                {
                    ExpireAssemblies(peer, now);
                    if (now - peer.Seen > m_TimeoutSeconds)
                    {
                        Drop(peer, true, peer.Connected ? NetDisconnectReason.KeepAliveTimeout : NetDisconnectReason.ConnectTimeout);
                        continue;
                    }
                    double pingIntervalSeconds = Math.Min(m_TimeoutSeconds / 4,
                        !peer.Telemetry.HasSentPing ? 0.02 : peer.Telemetry.RttSampleCount == 0 ? 0.1 : 0.25);
                    if (now - peer.ControlSent >= (peer.Connected ? pingIntervalSeconds : m_RetryIntervalSeconds))
                    {
                        if (peer.Connected) SendPing(peer, now);
                        else if (IsClient)
                        {
                            if (peer.Token == 0) peer.HelloSent = now;
                            Control(peer, peer.Token == 0 ? Kind.Hello : Kind.Confirm);
                        }
                    }
                    if (peer.Outgoing.Count > 0 && peer.Outgoing.PeekFront().FirstSent >= 0 && now - peer.Outgoing.PeekFront().FirstSent > m_TimeoutSeconds)
                    { Drop(peer, true, NetDisconnectReason.KeepAliveTimeout); continue; }
                    if (peer.Connected && peer.Outgoing.Count > 0 && now - peer.Outgoing.PeekFront().Sent >= m_RetryIntervalSeconds)
                    { Retransmissions++; peer.Telemetry.RecordOutcome(false); Transmit(peer, ref peer.Outgoing.PeekFront()); }
                }
            }
            finally { m_Polling = false; }
        }
        private bool Enqueue(Event evt, bool allowReserve = false)
        {
            int size = evt.Data.Count;
            int maxQueue = allowReserve ? 512 + m_MaxPeers * 2 + 4 : 512;
            if (m_Events.Count >= maxQueue || size > 4 * 1024 * 1024 - m_QueuedBytes) return false;
            m_Events.Enqueue(evt); m_QueuedBytes += size; return true;
        }
        private void Dispatch(Event evt)
        {
            if (evt.Kind == Kind.Bye)
            {
                LastDisconnectReason = evt.Reason;
                foreach (var handler in m_OnClientDisconnectedWithReason.Snapshot)
                {
                    try { ((Action<int, NetDisconnectReason>)handler)(evt.Id, evt.Reason); }
                    catch { CallbackFailures++; }
                }
            }

            var handlers = evt.Kind == Kind.Data ? m_OnData.Snapshot :
                evt.Kind == Kind.Ready ? m_OnClientConnected.Snapshot : m_OnClientDisconnected.Snapshot;
            foreach (var handler in handlers)
            {
                try
                {
                    if (evt.Kind == Kind.Data) ((Action<int, ArraySegment<byte>>)handler)(evt.Id, evt.Data);
                    else ((Action<int>)handler)(evt.Id);
                }
                catch { CallbackFailures++; }
            }
        }
    }
}
