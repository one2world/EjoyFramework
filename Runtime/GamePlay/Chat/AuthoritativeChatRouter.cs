//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Text;

namespace EjoyFramework.GamePlay.Chat
{
    /// <summary>
    /// 服务器侧权威多频道聊天路由器与会话成员名册同步器（对齐 UI04 / NET02）。
    /// 支持：
    /// <list type="bullet">
    /// <item>All / Team（按阵营过滤）/ Whisper（私聊 + 记录最近私聊发送方以支持 Reply）/ System（系统公告）路由；</item>
    /// <item>每连接令牌桶发言频率限制；</item>
    /// <item>玩家昵称清洗、不区分大小写重名自动编号（如 <c>Player (2)</c>），以及成员名册（PlayerId、TeamId、PingMs、PlayerName）增量标记与全员广播。</item>
    /// </list>
    /// </summary>
    public sealed class AuthoritativeChatRouter
    {
        private sealed class MemberState
        {
            public int ConnectionId;
            public int PlayerId;
            public int TeamId;
            public ushort PingMs;
            public string UniqueName = string.Empty;
            public int LastWhisperSenderPlayerId;
            public bool HasWhisperSender;
            public double RateTokens;
            public double LastTokenRefillSeconds;
        }

        private readonly Dictionary<int, MemberState> m_ByConnection = new Dictionary<int, MemberState>();
        private readonly Dictionary<int, MemberState> m_ByPlayerId = new Dictionary<int, MemberState>();
        private readonly List<MemberState> m_ScratchMembers = new List<MemberState>();
        private readonly byte[] m_SendScratch = new byte[16 * 1024];

        private readonly Action<int, ArraySegment<byte>> m_SendToConnection;
        private readonly double m_MaxBurstTokens;
        private readonly double m_RefillTokensPerSecond;
        private readonly int m_MaxMessageChars;
        private readonly bool m_AllowClientTeamSelection;

        private uint m_NextMessageId;
        private bool m_RosterDirty;

        public int MemberCount => m_ByConnection.Count;
        public bool IsRosterDirty => m_RosterDirty;

        public AuthoritativeChatRouter(
            Action<int, ArraySegment<byte>> sendToConnection,
            double maxBurstMessages = 4.0,
            double refillMessagesPerSecond = 1.5,
            int maxMessageChars = 200,
            bool allowClientTeamSelection = false)
        {
            m_SendToConnection = sendToConnection ?? throw new ArgumentNullException(nameof(sendToConnection));
            if (maxBurstMessages < 1.0) throw new ArgumentOutOfRangeException(nameof(maxBurstMessages));
            if (refillMessagesPerSecond <= 0.0) throw new ArgumentOutOfRangeException(nameof(refillMessagesPerSecond));
            if (maxMessageChars < 1 || maxMessageChars > 500) throw new ArgumentOutOfRangeException(nameof(maxMessageChars));

            m_MaxBurstTokens = maxBurstMessages;
            m_RefillTokensPerSecond = refillMessagesPerSecond;
            m_MaxMessageChars = maxMessageChars;
            m_AllowClientTeamSelection = allowClientTeamSelection;
        }

        public string RegisterOrUpdateMember(
            int connectionId,
            int playerId,
            string requestedName,
            int teamId = 0,
            ushort pingMs = 0,
            double nowSeconds = 0.0)
        {
            if (playerId <= 0) throw new ArgumentOutOfRangeException(nameof(playerId), "PlayerId must be positive.");

            if (!m_ByConnection.TryGetValue(connectionId, out var member))
            {
                if (m_ByPlayerId.TryGetValue(playerId, out var stale))
                {
                    m_ByConnection.Remove(stale.ConnectionId);
                    m_ByPlayerId.Remove(playerId);
                }

                member = new MemberState
                {
                    ConnectionId = connectionId,
                    PlayerId = playerId,
                    TeamId = teamId,
                    PingMs = pingMs,
                    RateTokens = m_MaxBurstTokens,
                    LastTokenRefillSeconds = nowSeconds,
                };
                member.UniqueName = AllocateUniqueName(requestedName, connectionId);
                m_ByConnection[connectionId] = member;
                m_ByPlayerId[playerId] = member;
                m_RosterDirty = true;
                return member.UniqueName;
            }

            if (member.PlayerId != playerId)
            {
                m_ByPlayerId.Remove(member.PlayerId);
                member.PlayerId = playerId;
                m_ByPlayerId[playerId] = member;
                m_RosterDirty = true;
            }

            string newUnique = AllocateUniqueName(requestedName, connectionId);
            if (!string.Equals(member.UniqueName, newUnique, StringComparison.Ordinal))
            {
                member.UniqueName = newUnique;
                m_RosterDirty = true;
            }
            if (member.TeamId != teamId)
            {
                member.TeamId = teamId;
                m_RosterDirty = true;
            }
            if (member.PingMs != pingMs)
            {
                member.PingMs = pingMs;
                m_RosterDirty = true;
            }
            return member.UniqueName;
        }

        public bool RemoveMember(int connectionId)
        {
            if (!m_ByConnection.TryGetValue(connectionId, out var member)) return false;
            m_ByConnection.Remove(connectionId);
            m_ByPlayerId.Remove(member.PlayerId);
            m_RosterDirty = true;
            return true;
        }

        public bool SetMemberTeam(int connectionId, int teamId)
        {
            if (!m_ByConnection.TryGetValue(connectionId, out var member)) return false;
            if (member.TeamId != teamId)
            {
                member.TeamId = teamId;
                m_RosterDirty = true;
            }
            return true;
        }

        public bool UpdateMemberPing(int connectionId, float pingMs)
        {
            if (!m_ByConnection.TryGetValue(connectionId, out var member)) return false;
            ushort quantized = float.IsNaN(pingMs) || float.IsInfinity(pingMs) || pingMs <= 0f
                ? (ushort)0
                : (pingMs >= ushort.MaxValue ? ushort.MaxValue : (ushort)Math.Round(pingMs));
            if (member.PingMs != quantized)
            {
                member.PingMs = quantized;
                m_RosterDirty = true;
            }
            return true;
        }

        public bool TryGetRosterEntry(int playerId, out SessionRosterEntry entry)
        {
            if (m_ByPlayerId.TryGetValue(playerId, out var member))
            {
                entry = new SessionRosterEntry(member.PlayerId, member.TeamId, member.PingMs, member.UniqueName);
                return true;
            }
            entry = default;
            return false;
        }

        public void BuildRosterSnapshot(List<SessionRosterEntry> into)
        {
            if (into == null) throw new ArgumentNullException(nameof(into));
            into.Clear();
            foreach (var m in m_ByConnection.Values)
            {
                into.Add(new SessionRosterEntry(m.PlayerId, m.TeamId, m.PingMs, m.UniqueName));
            }
            into.Sort((a, b) => a.PlayerId.CompareTo(b.PlayerId));
        }

        public void FlushRosterIfDirty(bool force = false)
        {
            if (!force && !m_RosterDirty) return;
            m_RosterDirty = false;
            if (m_ByConnection.Count == 0) return;

            var entries = new SessionRosterEntry[Math.Min(m_ByConnection.Count, SessionChatCodec.MaxRosterEntries)];
            int idx = 0;
            foreach (var m in m_ByConnection.Values)
            {
                if (idx >= entries.Length) break;
                entries[idx++] = new SessionRosterEntry(m.PlayerId, m.TeamId, m.PingMs, m.UniqueName);
            }
            Array.Sort(entries, 0, idx, Comparer<SessionRosterEntry>.Create((a, b) => a.PlayerId.CompareTo(b.PlayerId)));

            if (!SessionChatCodec.TryWriteRosterSnapshot(entries.AsSpan(0, idx), m_SendScratch, out int written))
                return;

            SnapshotMembers();
            for (int i = 0; i < m_ScratchMembers.Count; i++)
            {
                SendPacket(m_ScratchMembers[i].ConnectionId, written);
            }
        }

        public bool SendRosterToConnection(int connectionId)
        {
            if (!m_ByConnection.ContainsKey(connectionId)) return false;
            var entries = new SessionRosterEntry[Math.Min(m_ByConnection.Count, SessionChatCodec.MaxRosterEntries)];
            int idx = 0;
            foreach (var m in m_ByConnection.Values)
            {
                if (idx >= entries.Length) break;
                entries[idx++] = new SessionRosterEntry(m.PlayerId, m.TeamId, m.PingMs, m.UniqueName);
            }
            Array.Sort(entries, 0, idx, Comparer<SessionRosterEntry>.Create((a, b) => a.PlayerId.CompareTo(b.PlayerId)));
            if (!SessionChatCodec.TryWriteRosterSnapshot(entries.AsSpan(0, idx), m_SendScratch, out int written))
                return false;
            SendPacket(connectionId, written);
            return true;
        }

        public bool HandleClientPacket(int connectionId, ReadOnlySpan<byte> packet, double nowSeconds)
        {
            if (!m_ByConnection.TryGetValue(connectionId, out var sender)) return false;
            if (!SessionChatCodec.TryPeekKind(packet, out var kind)) return false;

            if (kind == SessionChatPacketKind.ClientRegisterProfile)
            {
                if (!SessionChatCodec.TryReadRegisterProfile(packet, out string requestedName, out int preferredTeam))
                    return false;
                if (!ConsumeRateToken(sender, nowSeconds))
                {
                    SendReject(connectionId, SessionChatRejectReason.RateLimited);
                    return true;
                }
                int newTeam = m_AllowClientTeamSelection ? preferredTeam : sender.TeamId;
                RegisterOrUpdateMember(connectionId, sender.PlayerId, requestedName, newTeam, sender.PingMs, nowSeconds);
                FlushRosterIfDirty();
                return true;
            }

            if (kind == SessionChatPacketKind.ClientChatRequest)
            {
                if (!SessionChatCodec.TryReadChatRequest(packet, out var req)) return false;
                SubmitClientChat(sender, in req, nowSeconds);
                return true;
            }

            return false;
        }

        public void BroadcastSystemMessage(string content, int? teamFilter = null)
        {
            string sanitized = SanitizeContent(content);
            if (string.IsNullOrEmpty(sanitized)) return;

            var msg = new SessionChatMessage(
                NextMessageId(),
                SessionChatChannel.System,
                senderPlayerId: 0,
                targetPlayerId: 0,
                teamId: teamFilter ?? 0,
                senderName: "SYSTEM",
                content: sanitized);

            if (!SessionChatCodec.TryWriteChatDelivery(in msg, m_SendScratch, out int written)) return;

            SnapshotMembers();
            for (int i = 0; i < m_ScratchMembers.Count; i++)
            {
                var m = m_ScratchMembers[i];
                if (!teamFilter.HasValue || m.TeamId == teamFilter.Value)
                {
                    SendPacket(m.ConnectionId, written);
                }
            }
        }

        private void SubmitClientChat(MemberState sender, in SessionChatRequest req, double nowSeconds)
        {
            if (req.Channel != SessionChatChannel.All &&
                req.Channel != SessionChatChannel.Team &&
                req.Channel != SessionChatChannel.Whisper)
            {
                SendReject(sender.ConnectionId, SessionChatRejectReason.Unauthorized);
                return;
            }

            if (!ConsumeRateToken(sender, nowSeconds))
            {
                SendReject(sender.ConnectionId, SessionChatRejectReason.RateLimited);
                return;
            }

            string cleanText = SanitizeContent(req.Content);
            if (string.IsNullOrEmpty(cleanText))
            {
                SendReject(sender.ConnectionId, SessionChatRejectReason.EmptyMessage);
                return;
            }

            if (req.Channel == SessionChatChannel.Whisper)
            {
                MemberState target = null;
                if (req.IsReply)
                {
                    if (!sender.HasWhisperSender)
                    {
                        SendReject(sender.ConnectionId, SessionChatRejectReason.NoRecentWhisperSender);
                        return;
                    }
                    m_ByPlayerId.TryGetValue(sender.LastWhisperSenderPlayerId, out target);
                }
                else if (req.TargetPlayerId > 0)
                {
                    m_ByPlayerId.TryGetValue(req.TargetPlayerId, out target);
                }
                else if (!string.IsNullOrWhiteSpace(req.TargetPlayerName))
                {
                    string lookup = req.TargetPlayerName.Trim();
                    foreach (var candidate in m_ByConnection.Values)
                    {
                        if (string.Equals(candidate.UniqueName, lookup, StringComparison.OrdinalIgnoreCase))
                        {
                            target = candidate;
                            break;
                        }
                    }
                }

                if (target == null)
                {
                    SendReject(sender.ConnectionId, SessionChatRejectReason.TargetNotFound);
                    return;
                }

                target.LastWhisperSenderPlayerId = sender.PlayerId;
                target.HasWhisperSender = true;

                var whisperMsg = new SessionChatMessage(
                    NextMessageId(),
                    SessionChatChannel.Whisper,
                    sender.PlayerId,
                    target.PlayerId,
                    sender.TeamId,
                    sender.UniqueName,
                    cleanText);

                if (SessionChatCodec.TryWriteChatDelivery(in whisperMsg, m_SendScratch, out int written))
                {
                    SendPacket(target.ConnectionId, written);
                    if (target.ConnectionId != sender.ConnectionId)
                    {
                        SendPacket(sender.ConnectionId, written);
                    }
                }
                return;
            }

            var outMsg = new SessionChatMessage(
                NextMessageId(),
                req.Channel,
                sender.PlayerId,
                targetPlayerId: 0,
                sender.TeamId,
                sender.UniqueName,
                cleanText);

            if (!SessionChatCodec.TryWriteChatDelivery(in outMsg, m_SendScratch, out int bytes)) return;

            SnapshotMembers();
            for (int i = 0; i < m_ScratchMembers.Count; i++)
            {
                var recipient = m_ScratchMembers[i];
                if (req.Channel == SessionChatChannel.Team && recipient.TeamId != sender.TeamId)
                    continue;
                SendPacket(recipient.ConnectionId, bytes);
            }
        }

        private bool ConsumeRateToken(MemberState sender, double nowSeconds)
        {
            double dt = nowSeconds - sender.LastTokenRefillSeconds;
            if (dt > 0.0 && !double.IsNaN(dt) && !double.IsInfinity(dt))
            {
                sender.RateTokens = Math.Min(m_MaxBurstTokens, sender.RateTokens + dt * m_RefillTokensPerSecond);
                sender.LastTokenRefillSeconds = nowSeconds;
            }
            if (sender.RateTokens < 1.0)
            {
                return false;
            }
            sender.RateTokens -= 1.0;
            return true;
        }

        private string AllocateUniqueName(string rawName, int selfConnectionId)
        {
            string baseName = SanitizeName(rawName);
            if (!IsNameTaken(baseName, selfConnectionId))
            {
                return baseName;
            }

            for (int suffix = 2; suffix < 10000; suffix++)
            {
                string candidate = baseName + " (" + suffix + ")";
                if (!IsNameTaken(candidate, selfConnectionId))
                {
                    return candidate;
                }
            }
            return baseName + "_" + selfConnectionId;
        }

        private bool IsNameTaken(string candidate, int selfConnectionId)
        {
            foreach (var kv in m_ByConnection)
            {
                if (kv.Key == selfConnectionId) continue;
                if (string.Equals(kv.Value.UniqueName, candidate, StringComparison.OrdinalIgnoreCase))
                    return true;
            }
            return false;
        }

        private static string SanitizeName(string raw)
        {
            if (string.IsNullOrWhiteSpace(raw)) return "Player";
            var sb = new StringBuilder(Math.Min(raw.Length, 24));
            for (int i = 0; i < raw.Length && sb.Length < 24; i++)
            {
                char c = raw[i];
                if (!char.IsControl(c)) sb.Append(c);
            }
            string trimmed = sb.ToString().Trim();
            return string.IsNullOrEmpty(trimmed) ? "Player" : trimmed;
        }

        private string SanitizeContent(string raw)
        {
            if (string.IsNullOrWhiteSpace(raw)) return string.Empty;
            var sb = new StringBuilder(Math.Min(raw.Length, m_MaxMessageChars));
            for (int i = 0; i < raw.Length && sb.Length < m_MaxMessageChars; i++)
            {
                char c = raw[i];
                if (c == '\r' || c == '\n' || c == '\t') sb.Append(' ');
                else if (!char.IsControl(c)) sb.Append(c);
            }
            return sb.ToString().Trim();
        }

        private void SendReject(int connectionId, SessionChatRejectReason reason)
        {
            if (SessionChatCodec.TryWriteChatRejected(reason, m_SendScratch, out int written))
            {
                SendPacket(connectionId, written);
            }
        }

        private void SendPacket(int connectionId, int length)
        {
            m_SendToConnection(connectionId, new ArraySegment<byte>(m_SendScratch, 0, length));
        }

        private void SnapshotMembers()
        {
            m_ScratchMembers.Clear();
            foreach (var m in m_ByConnection.Values) m_ScratchMembers.Add(m);
        }

        private uint NextMessageId()
        {
            uint id = unchecked(++m_NextMessageId);
            return id == 0 ? unchecked(++m_NextMessageId) : id;
        }
    }
}
