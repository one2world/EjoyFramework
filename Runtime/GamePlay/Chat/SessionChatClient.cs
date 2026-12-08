//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;

namespace EjoyFramework.GamePlay.Chat
{
    /// <summary>
    /// 客户端侧局内聊天与在线成员名册状态容器（对齐 UI04 / NET02）。
    /// 自动维护同步名册、最近私聊发送方（支持一键 Reply）与有界历史消息队列。
    /// </summary>
    public sealed class SessionChatClient
    {
        private readonly Action<ArraySegment<byte>> m_SendToServer;
        private readonly List<SessionRosterEntry> m_Roster = new List<SessionRosterEntry>();
        private readonly Dictionary<int, SessionRosterEntry> m_RosterById = new Dictionary<int, SessionRosterEntry>();
        private readonly Queue<SessionChatMessage> m_History;
        private readonly int m_HistoryCapacity;
        private readonly byte[] m_SendScratch = new byte[1024];

        public int LocalPlayerId { get; set; }
        public int LastWhisperSenderPlayerId { get; private set; }
        public bool HasRecentWhisperSender { get; private set; }
        public IReadOnlyList<SessionRosterEntry> Roster => m_Roster;
        public IReadOnlyCollection<SessionChatMessage> History => m_History;

        public event Action<SessionChatMessage> OnMessageReceived;
        public event Action<IReadOnlyList<SessionRosterEntry>> OnRosterUpdated;
        public event Action<SessionChatRejectReason> OnChatRejected;

        public SessionChatClient(Action<ArraySegment<byte>> sendToServer, int historyCapacity = 100)
        {
            m_SendToServer = sendToServer ?? throw new ArgumentNullException(nameof(sendToServer));
            if (historyCapacity < 1) throw new ArgumentOutOfRangeException(nameof(historyCapacity));
            m_HistoryCapacity = historyCapacity;
            m_History = new Queue<SessionChatMessage>(historyCapacity);
        }

        public bool RegisterProfile(string requestedName, int preferredTeamId = 0)
        {
            if (!SessionChatCodec.TryWriteRegisterProfile(requestedName, preferredTeamId, m_SendScratch, out int written))
                return false;
            m_SendToServer(new ArraySegment<byte>(m_SendScratch, 0, written));
            return true;
        }

        public bool SendAll(string content)
            => SendRequest(new SessionChatRequest(SessionChatChannel.All, content));

        public bool SendTeam(string content)
            => SendRequest(new SessionChatRequest(SessionChatChannel.Team, content));

        public bool SendWhisper(int targetPlayerId, string content)
            => SendRequest(new SessionChatRequest(SessionChatChannel.Whisper, content, targetPlayerId: targetPlayerId));

        public bool SendWhisper(string targetPlayerName, string content)
            => SendRequest(new SessionChatRequest(SessionChatChannel.Whisper, content, targetPlayerName: targetPlayerName));

        public bool SendReply(string content)
            => SendRequest(new SessionChatRequest(SessionChatChannel.Whisper, content, isReply: true));

        public bool TryGetMember(int playerId, out SessionRosterEntry entry)
            => m_RosterById.TryGetValue(playerId, out entry);

        public void Clear()
        {
            m_Roster.Clear();
            m_RosterById.Clear();
            m_History.Clear();
            LastWhisperSenderPlayerId = 0;
            HasRecentWhisperSender = false;
        }

        public bool HandleServerPacket(ReadOnlySpan<byte> packet)
        {
            if (!SessionChatCodec.TryPeekKind(packet, out var kind)) return false;

            switch (kind)
            {
                case SessionChatPacketKind.ServerChatDelivery:
                {
                    if (!SessionChatCodec.TryReadChatDelivery(packet, out var msg)) return false;
                    if (msg.Channel == SessionChatChannel.Whisper
                        && (LocalPlayerId == 0 || msg.SenderPlayerId != LocalPlayerId))
                    {
                        LastWhisperSenderPlayerId = msg.SenderPlayerId;
                        HasRecentWhisperSender = true;
                    }
                    if (m_History.Count >= m_HistoryCapacity) m_History.Dequeue();
                    m_History.Enqueue(msg);
                    OnMessageReceived?.Invoke(msg);
                    return true;
                }
                case SessionChatPacketKind.ServerRosterSnapshot:
                {
                    if (!SessionChatCodec.TryReadRosterSnapshot(packet, m_Roster)) return false;
                    m_RosterById.Clear();
                    for (int i = 0; i < m_Roster.Count; i++)
                    {
                        m_RosterById[m_Roster[i].PlayerId] = m_Roster[i];
                    }
                    OnRosterUpdated?.Invoke(m_Roster);
                    return true;
                }
                case SessionChatPacketKind.ServerChatRejected:
                {
                    if (!SessionChatCodec.TryReadChatRejected(packet, out var reason)) return false;
                    OnChatRejected?.Invoke(reason);
                    return true;
                }
                default:
                    return false;
            }
        }

        private bool SendRequest(in SessionChatRequest req)
        {
            if (!SessionChatCodec.TryWriteChatRequest(in req, m_SendScratch, out int written))
                return false;
            m_SendToServer(new ArraySegment<byte>(m_SendScratch, 0, written));
            return true;
        }
    }
}
