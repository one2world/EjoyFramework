using System;
using System.Net.Sockets;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    public sealed partial class UdpNetTransport
    {
        private static bool Newer(uint value, uint previous) => unchecked((int)(value - previous)) > 0;
        private static uint Read32(byte[] bytes, int offset) => (uint)(bytes[offset] | bytes[offset + 1] << 8 | bytes[offset + 2] << 16 | bytes[offset + 3] << 24);
        private static ulong Read64(byte[] bytes, int offset) => Read32(bytes, offset) | ((ulong)Read32(bytes, offset + 4) << 32);
        private static void Write32(byte[] bytes, int offset, uint value)
        { for (int i = 0; i < 4; i++) bytes[offset + i] = (byte)(value >> (8 * i)); }
        private static void Write64(byte[] bytes, int offset, ulong value)
        { Write32(bytes, offset, (uint)value); Write32(bytes, offset + 4, (uint)(value >> 32)); }
        private void Packet(Peer peer, Kind kind, NetDeliveryMethod method = NetDeliveryMethod.ReliableOrdered,
            uint sequence = 0, ArraySegment<byte> data = default, int fragment = 0, int fragments = 0)
            => PacketTo(peer.Endpoint, kind, peer.Nonce, peer.Token, method, sequence, data, fragment, fragments, peer);
        private void PacketTo(DatagramEndpoint endpoint, Kind kind, ulong nonce, ulong token,
            NetDeliveryMethod method = NetDeliveryMethod.ReliableOrdered,
            uint sequence = 0, ArraySegment<byte> data = default, int fragment = 0, int fragments = 0, Peer statsPeer = null)
        {
            if (m_Socket == null) return;
            Array.Clear(m_Send, 0, HeaderBytes);
            Write32(m_Send, 0, Magic); m_Send[4] = 1; m_Send[5] = (byte)kind; m_Send[6] = (byte)method;
            Write64(m_Send, 8, nonce); Write64(m_Send, 16, token); Write32(m_Send, 24, sequence);
            int length = data.Count, offset = fragment * FragmentBytes;
            int size = Math.Min(FragmentBytes, length - offset);
            Write32(m_Send, 28, (uint)length);
            m_Send[32] = (byte)fragment; m_Send[34] = (byte)fragments;
            m_Send[36] = (byte)size; m_Send[37] = (byte)(size >> 8);
            if (size > 0) Buffer.BlockCopy(data.Array, data.Offset + offset, m_Send, HeaderBytes, size);
            int wireBytes = HeaderBytes + size;
            try
            {
                if (!m_Socket.Send(m_Send, wireBytes, endpoint)) return;
                statsPeer?.Telemetry.RecordOut(Now, wireBytes);
            }
            catch (SocketException e) when (e.SocketErrorCode == SocketError.WouldBlock || e.SocketErrorCode == SocketError.NoBufferSpaceAvailable || e.SocketErrorCode == SocketError.ConnectionRefused || e.SocketErrorCode == SocketError.ConnectionReset) { }
        }
        private long CookieBucket() => (long)(Now / Math.Max(0.25, m_TimeoutSeconds * 0.5));
        private uint GetEndpointEpoch(DatagramEndpoint endpoint) => m_EndpointEpochs.TryGetValue(endpoint, out uint epoch) ? epoch : 0u;
        private void AdvanceEndpointEpoch(DatagramEndpoint endpoint)
        {
            if (!m_EndpointEpochs.TryGetValue(endpoint, out uint epoch) && m_EndpointEpochs.Count >= 1024)
                m_EndpointEpochs.Clear();
            m_EndpointEpochs[endpoint] = unchecked(epoch + 1u);
        }
        private ulong ComputeCookie(DatagramEndpoint endpoint, ulong nonce, int activePeerId, uint endpointEpoch, long bucket)
        {
            Span<byte> input = stackalloc byte[32];
            Span<byte> hash = stackalloc byte[32];
            input.Clear();
            System.Buffers.Binary.BinaryPrimitives.WriteUInt32LittleEndian(input, endpoint.Address);
            input[4] = (byte)endpoint.Port;
            input[5] = (byte)(endpoint.Port >> 8);
            for (int i = 0; i < 8; i++) input[8 + i] = (byte)(nonce >> (8 * i));
            uint session = (uint)activePeerId;
            for (int i = 0; i < 4; i++) input[16 + i] = (byte)(session >> (8 * i));
            for (int i = 0; i < 4; i++) input[20 + i] = (byte)(endpointEpoch >> (8 * i));
            ulong bucketBits = (ulong)bucket;
            for (int i = 0; i < 8; i++) input[24 + i] = (byte)(bucketBits >> (8 * i));
            m_CookieHmac.TryComputeHash(input, hash, out _);
            ulong value = 0;
            for (int i = 0; i < 8; i++) value |= (ulong)hash[i] << (8 * i);
            return value == 0 ? 1UL : value;
        }
        private bool IsValidCookie(DatagramEndpoint endpoint, ulong nonce, int activePeerId, ulong token)
        {
            if (token == 0) return false;
            uint epoch = GetEndpointEpoch(endpoint);
            long bucket = CookieBucket();
            return token == ComputeCookie(endpoint, nonce, activePeerId, epoch, bucket)
                || (bucket > 0 && token == ComputeCookie(endpoint, nonce, activePeerId, epoch, bucket - 1));
        }
        private void Control(Peer peer, Kind kind) { Packet(peer, kind); peer.ControlSent = Now; }
        private void SendFragments(Peer peer, NetDeliveryMethod method, uint sequence, ArraySegment<byte> data)
        {
            int count = Math.Max(1, (data.Count + FragmentBytes - 1) / FragmentBytes);
            for (int i = 0; i < count; i++) Packet(peer, Kind.Data, method, sequence, data, i, count);
        }

        private void Transmit(Peer peer, ref Pending pending)
        {
            SendFragments(peer, NetDeliveryMethod.ReliableOrdered, pending.Sequence, pending.Data);
            pending.Sent = Now;
            if (pending.FirstSent < 0) pending.FirstSent = pending.Sent;
        }
        private void Connected(Peer peer)
        {
            if (peer.Connected) return;
            peer.Connected = true;
            if (peer == m_Client) ClientState = NetConnectionState.Connected;
            if (!Enqueue(new Event { Kind = Kind.Ready, Id = peer.Id })) Drop(peer, true, NetDisconnectReason.TransportError);
        }
        private void Receive(DatagramEndpoint endpoint, int length)
        {
            if (length >= HeaderBytes && Read32(m_Receive, 0) == Magic && m_Receive[4] != 1)
            {
                RejectedDatagrams++;
                // Only treat a version mismatch as fatal when it echoes our session nonce: the server learned it
                // from our Hello, so an off-path attacker spoofing the server address cannot abort the handshake.
                if (IsClient && m_Client != null && !m_Client.Connected && m_Client.Endpoint.Equals(endpoint) &&
                    Read64(m_Receive, 8) == m_Client.Nonce)
                {
                    Drop(m_Client, false, NetDisconnectReason.ProtocolMismatch);
                }
                return;
            }
            if (length < HeaderBytes || Read32(m_Receive, 0) != Magic || m_Receive[4] != 1 ||
                m_Receive[7] != 0 || m_Receive[33] != 0 || m_Receive[35] != 0 || m_Receive[38] != 0 || m_Receive[39] != 0)
            { RejectedDatagrams++; return; }
            var kind = (Kind)m_Receive[5]; var method = (NetDeliveryMethod)m_Receive[6];
            ulong nonce = Read64(m_Receive, 8), token = Read64(m_Receive, 16);
            uint sequence = Read32(m_Receive, 24), total = Read32(m_Receive, 28);
            int fragment = m_Receive[32], count = m_Receive[34], size = m_Receive[36] | m_Receive[37] << 8;
            if (kind < Kind.Hello || kind > Kind.Pong || method > NetDeliveryMethod.UnreliableSequenced || nonce == 0 ||
                (kind != Kind.Data && (length != HeaderBytes || total != 0 || size != 0 || fragment != 0 || count != 0 || method != NetDeliveryMethod.ReliableOrdered || (kind != Kind.Ack && kind != Kind.Ping && kind != Kind.Pong && sequence != 0))))
            { RejectedDatagrams++; return; }
            Peer peer = null;
            Peer endpointPeer = null;
            foreach (var candidate in m_Peers.Values)
            {
                if (!candidate.Endpoint.Equals(endpoint)) continue;
                if (candidate.Nonce == nonce) peer = candidate;
                if (!candidate.Connected || endpointPeer == null) endpointPeer = candidate;
            }
            if (kind == Kind.Hello && IsServer && token == 0)
            {
                // Stateless pre-authentication challenge: never allocate Peer state or occupy m_Peers
                // slots on unverified Hello datagrams, preventing spoofed-source slot exhaustion and
                // retry/Bye amplification.
                if (peer != null)
                {
                    Control(peer, Kind.Challenge);
                    return;
                }
                if ((endpointPeer == null && m_Peers.Count >= m_MaxPeers) || m_Events.Count >= 256) return;
                ulong cookie = ComputeCookie(endpoint, nonce, endpointPeer?.Id ?? 0, GetEndpointEpoch(endpoint), CookieBucket());
                PacketTo(endpoint, Kind.Challenge, nonce, cookie);
                return;
            }
            if (kind == Kind.Confirm && IsServer && peer == null)
            {
                if (!IsValidCookie(endpoint, nonce, endpointPeer?.Id ?? 0, token))
                {
                    RejectedDatagrams++;
                    return;
                }
                if ((endpointPeer == null && m_Peers.Count >= m_MaxPeers) || m_Events.Count >= 256) return;
                if (endpointPeer != null)
                {
                    // Only a round trip with a valid stateless cookie can replace the previous session.
                    // Queue its disconnect before the new connect.
                    SnapshotPeers();
                    foreach (var previous in m_Scratch)
                        if (previous.Endpoint.Equals(endpoint)) Drop(previous, true, NetDisconnectReason.RemoteClosed);
                }
                else
                {
                    AdvanceEndpointEpoch(endpoint);
                }
                double nowConfirm = Now;
                peer = new Peer { Id = NextId(), Endpoint = endpoint, Nonce = nonce, Token = token, Seen = nowConfirm };
                peer.Telemetry.Reset(nowConfirm);
                peer.Telemetry.RecordIn(nowConfirm, length);
                m_Peers.Add(peer.Id, peer);
                Connected(peer);
                if (peer.Connected) Control(peer, Kind.Ready);
                return;
            }
            if (peer == null || peer.Nonce != nonce) { RejectedDatagrams++; return; }
            if (kind == Kind.Challenge && IsClient && !peer.Connected && token != 0 && (peer.Token == 0 || peer.Token == token))
            {
                double nowChal = Now;
                peer.Telemetry.RecordIn(nowChal, length);
                if (peer.HelloSent >= 0)
                {
                    peer.Telemetry.RecordRttSample((nowChal - peer.HelloSent) * 1000.0);
                    peer.Telemetry.RecordOutcome(true);
                    peer.HelloSent = -1;
                }
                peer.Token = token; peer.Seen = nowChal; Control(peer, Kind.Confirm); return;
            }
            if (token == 0 || peer.Token != token) { RejectedDatagrams++; return; }
            double now = Now;
            peer.Telemetry.RecordIn(now, length);
            if (kind == Kind.Confirm && IsServer)
            {
                peer.Seen = now;
                Connected(peer);
                if (peer.Connected) Control(peer, Kind.Ready);
                return;
            }
            if (kind == Kind.Ready && IsClient) { peer.Seen = now; Connected(peer); return; }
            if (kind == Kind.Bye) { Drop(peer, false, NetDisconnectReason.RemoteClosed); return; }
            if (!peer.Connected) return;
            if (kind == Kind.Ping)
            {
                peer.Seen = now;
                if (sequence != 0) Packet(peer, Kind.Pong, sequence: sequence);
                return;
            }
            if (kind == Kind.Pong)
            {
                peer.Seen = now;
                if (sequence != 0) peer.Telemetry.AcknowledgePing(sequence, now);
                return;
            }
            if (kind == Kind.Ack)
            {
                if (peer.Outgoing.Count > 0 && peer.Outgoing.PeekFront().Sequence == sequence)
                {
                    var acked = peer.Outgoing.PopFront();
                    peer.OutgoingBytes -= acked.Data.Count;
                    ReleasePending(acked); peer.Seen = now;
                    if (acked.FirstSent >= 0 && acked.Sent == acked.FirstSent)
                    {
                        peer.Telemetry.RecordRttSample((now - acked.FirstSent) * 1000.0);
                        peer.Telemetry.RecordOutcome(true);
                    }
                    if (peer.Outgoing.Count > 0) Transmit(peer, ref peer.Outgoing.PeekFront());
                }
                return;
            }
            if (kind != Kind.Data || total > MaximumMessageBytes || count != Math.Max(1, ((int)total + FragmentBytes - 1) / FragmentBytes) ||
                fragment >= count || size != Math.Min(FragmentBytes, (int)total - fragment * FragmentBytes) || length != HeaderBytes + size)
            { RejectedDatagrams++; return; }
            peer.Seen = now;
            bool reliable = method == NetDeliveryMethod.ReliableOrdered;
            if (reliable && sequence == peer.ReceiveReliable) { Packet(peer, Kind.Ack, sequence: sequence); return; }
            if (reliable && sequence != unchecked(peer.ReceiveReliable + 1)) return;
            bool unordered = method == NetDeliveryMethod.Unreliable;
            int slot = reliable ? Peer.Reliable : Peer.Sequenced;
            if (unordered)
            {
                if (!peer.Unordered.TryStart(sequence, peer.Parts, count, out slot)) return;
            }
            else if (!reliable && peer.HasSequenced && !Newer(sequence, peer.LastSequenced)) return;

            if (slot >= 0)
            {
                ref var previous = ref peer.Parts[slot];
                if (previous.Data.Array != null && previous.Sequence != sequence)
                {
                    if (!Newer(sequence, previous.Sequence)) return;
                    ReleaseAssembly(ref previous);
                }
                if (previous.Data.Array != null && previous.Data.Count != total) { RejectedDatagrams++; return; }
            }

            ArraySegment<byte> payload;
            if (count == 1)
            {
                if (!m_Incoming.TryRent(size, ref m_Buffers, out payload)) { m_Buffers.CapacityDrops++; return; }
                if (size != 0) Buffer.BlockCopy(m_Receive, HeaderBytes, payload.Array, 0, size);
            }
            else
            {
                ref var part = ref peer.Parts[slot];
                if (part.Data.Array == null)
                {
                    if (!m_Incoming.TryRent((int)total, ref m_Buffers, out var storage)) { m_Buffers.CapacityDrops++; return; }
                    part = new FragmentAssembly { Sequence = sequence, Data = storage, Started = now };
                    m_Buffers.ActiveAssemblies++;
                }
                ulong bit = 1UL << fragment;
                if ((part.Mask & bit) != 0) return;
                Buffer.BlockCopy(m_Receive, HeaderBytes, part.Data.Array, fragment * FragmentBytes, size);
                part.Mask |= bit;
                if (part.Mask != (1UL << count) - 1) return;
                payload = part.Data;
                part = default;
                m_Buffers.ActiveAssemblies--;
            }

            // Transfer ownership only when admitted. Retransmission can retry a refused reliable message.
            if (m_Events.Count >= 256 || !Enqueue(new Event { Kind = Kind.Data, Id = peer.Id, Data = payload }))
            {
                m_Incoming.Release(payload, ref m_Buffers);
                m_Buffers.CapacityDrops++;
                return;
            }
            if (reliable)
            {
                peer.ReceiveReliable = sequence;
                peer.Telemetry.RecordOutcome(true);
                Packet(peer, Kind.Ack, sequence: sequence);
            }
            else
            {
                if (unordered) peer.Unordered.Commit(sequence, peer, this);
                else
                {
                    peer.LastSequenced = sequence;
                    peer.HasSequenced = true;
                }
                if (!peer.HasLoose || Newer(sequence, peer.LatestLoose))
                {
                    if (!unordered && peer.HasLoose)
                    {
                        uint gap = unchecked(sequence - peer.LatestLoose - 1u);
                        if (gap > 0) peer.Telemetry.RecordLosses((int)Math.Min(gap, 64u));
                    }
                    peer.LatestLoose = sequence;
                    peer.HasLoose = true;
                }
                peer.Telemetry.RecordOutcome(true);
            }
        }
    }
}
