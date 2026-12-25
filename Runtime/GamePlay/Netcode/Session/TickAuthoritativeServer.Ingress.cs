using System;

namespace EjoyFramework.GamePlay.Netcode.Session
{
    public sealed partial class TickAuthoritativeServer<TCommand, TCodec>
        where TCommand : unmanaged where TCodec : struct, ITickCommandCodec<TCommand>
    {
        private void ResetIngressBudgets()
        {
            m_PollEvents = m_PollBytes = 0;
            for (int i = 0; i < m_Peers.Length; i++)
            {
                m_Peers[i].Packets = m_Peers[i].Bytes = m_Peers[i].QuotaDrops = m_Peers[i].Inputs = 0;
            }
        }

        private bool EnterTransportHandler(int dataBytes)
        {
            if (m_Disposed || m_Faulted || m_Terminating) return false;
            if (Environment.CurrentManagedThreadId != m_OwnerThreadId || !m_OwnedPoll || m_TickActive
                || m_HandlerDepth != 0 || m_ApplyingRevokes || m_Authorizing)
            {
                LatchFailure(new InvalidOperationException("Transport callbacks must originate from the exclusive server-owned poll."));
                return false;
            }
            if (m_PollEvents >= m_Options.MaxPollEvents || dataBytes > m_Options.MaxPollDataBytes - m_PollBytes)
            {
                LatchFailure(new InvalidOperationException("Transport exceeded its advertised poll budget."));
                return false;
            }
            m_PollEvents++;
            m_PollBytes += dataBytes;
            m_HandlerDepth++;
            return true;
        }

        private void HandleConnected(int connectionId)
        {
            if (!EnterTransportHandler(0)) return;
            try
            {
                if (connectionId < 0) throw new InvalidOperationException("Transport supplied a negative connection ID.");
                // Retire earlier disconnects before admitting any replacement ID. Otherwise
                // observers see ghost peers and a full server can reject a valid reconnect.
                ApplyPendingRevocations();
                ThrowLatched();
                int existing = FindConnected(connectionId);
                if (existing >= 0) throw new InvalidOperationException("Transport reused an active connection ID.");
                int index = -1;
                for (int i = 0; i < m_Peers.Length; i++)
                    if (!m_Peers[i].Connected && m_Peers[i].Generation != ulong.MaxValue) { index = i; break; }
                if (index < 0) { m_Transport.Kick(connectionId); return; }
                ulong generation = m_Peers[index].Generation + 1;
                m_Peers[index] = new PeerSlot { Generation = generation, ConnectionId = connectionId, Connected = true };
                m_ConnectedCount++;
                m_ConnectionNotification = true;
                m_NotificationDepth++;
                try { ConnectionObserved?.Invoke(HandleAt(index)); }
                finally { m_NotificationDepth--; m_ConnectionNotification = false; }
            }
            catch (Exception error) { LatchFailure(error); }
            finally { m_HandlerDepth--; }
        }

        private void HandleDisconnected(int connectionId)
        {
            if (!EnterTransportHandler(0)) return;
            try
            {
                int index = FindConnected(connectionId);
                if (index < 0) return;
                m_Peers[index].PendingRevoke = true;
                m_Peers[index].KickOnRemove = false;
                m_Peers[index].NotifyClosed = true;
            }
            catch (Exception error) { LatchFailure(error); }
            finally { m_HandlerDepth--; }
        }

        private static void Admit(ref PeerSlot peer, ReadOnlySpan<byte> frame)
        {
            peer.LastAdmission = default;
            peer.LastAdmission = peer.Inbox.TryAdmit(frame);
            switch (peer.LastAdmission.Status)
            {
                case TickCommandAdmissionStatus.Accepted:
                    peer.InputStats.Accepted++;
                    peer.InputStats.LastAcceptedLead = peer.Inbox.LastAcceptedLead;
                    break;
                case TickCommandAdmissionStatus.StaleTick: peer.InputStats.Stale++; break;
                case TickCommandAdmissionStatus.Duplicate: peer.InputStats.Duplicates++; break;
                case TickCommandAdmissionStatus.OutsideWindow: peer.InputStats.OutsideWindow++; break;
                default: peer.InputStats.Rejected++; break;
            }
        }

        private void HandleData(int connectionId, ArraySegment<byte> payload)
        {
            if (!EnterTransportHandler(payload.Count)) return;
            try
            {
                int index = FindConnected(connectionId);
                if (index < 0) return;
                ref PeerSlot peer = ref m_Peers[index];
                // Untrusted traffic is globally charged, but never allocates an inbox or runs a codec.
                if (!peer.Authorized || peer.PendingRevoke) return;
                if (peer.Packets >= m_Options.MaxPeerPacketsPerFrame
                    || payload.Count > m_Options.MaxPeerDataBytesPerFrame - peer.Bytes)
                {
                    peer.QuotaDrops++;
                    return;
                }
                peer.Packets++;
                peer.Bytes += payload.Count;
                var packet = payload.AsSpan();
                bool batched = m_Options.MaxInputsPerPacket > 1 && TickInputBatchCodec.IsBatch(packet);
                TickInputBatchCodec.Reader reader = default;
                if (batched && !TickInputBatchCodec.TryOpen(packet, out reader))
                {
                    peer.InputStats.Rejected++;
                    peer.LastAdmission = new TickCommandAdmissionResult(TickCommandAdmissionStatus.FrameRejected,
                        TickInputFrameError.InvalidBatch);
                    return;
                }
                int count = batched ? reader.Count : 1;
                if (count > m_Options.MaxInputsPerPacket || count > m_Options.MaxPeerInputsPerFrame - peer.Inputs)
                {
                    peer.QuotaDrops++;
                    return;
                }
                peer.Inputs += count;
                if (!batched) Admit(ref peer, packet);
                else
                {
                    peer.InputStats.Batches++;
                    peer.InputStats.BatchedInputs += count;
                    while (reader.TryRead(out var frame)) Admit(ref peer, frame);
                }
            }
            catch (Exception error) { LatchFailure(error); }
            finally { m_HandlerDepth--; }
        }
    }
}
