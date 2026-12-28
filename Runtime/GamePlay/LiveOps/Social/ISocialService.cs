//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.GamePlay.Social
{
    public enum Presence { Offline, Online, InGame, Away }
    public enum FriendRelationship { None, Incoming, Outgoing, Friends, Blocked }
    public enum InvitationKind { Friend, Party, Room }
    public enum InvitationState { Pending, Accepted, Declined, Revoked, Expired }

    public readonly struct FriendStatus
    {
        public string PlayerId { get; }
        public FriendRelationship Relationship { get; }
        public Presence Presence { get; }

        public FriendStatus(string playerId, FriendRelationship relationship, Presence presence)
        {
            PlayerId = playerId;
            Relationship = relationship;
            Presence = presence;
        }
    }

    /// <summary>服务端串行处理邀请。使用服务端时钟，接受时与实际入队、入房或建立好友关系共同提交。</summary>
    public sealed class Invitation
    {
        private bool m_Accepting;

        public string Id { get; }
        public InvitationKind Kind { get; }
        public string SenderId { get; }
        public string RecipientId { get; }
        public string TargetId { get; }
        public DateTimeOffset ExpiresAt { get; }
        public InvitationState State { get; private set; }

        public Invitation(string id, InvitationKind kind, string senderId, string recipientId,
            string targetId, DateTimeOffset expiresAt, InvitationState state = InvitationState.Pending)
        {
            if (string.IsNullOrWhiteSpace(id) || string.IsNullOrWhiteSpace(senderId) ||
                string.IsNullOrWhiteSpace(recipientId) || senderId == recipientId ||
                (kind != InvitationKind.Friend && string.IsNullOrWhiteSpace(targetId)))
                throw new ArgumentException("Invalid invitation identifiers.");
            Id = id;
            Kind = kind;
            SenderId = senderId;
            RecipientId = recipientId;
            TargetId = targetId;
            ExpiresAt = expiresAt;
            State = state;
        }

        public InvitationState Refresh(DateTimeOffset now)
        {
            if (!m_Accepting && State == InvitationState.Pending && now >= ExpiresAt) State = InvitationState.Expired;
            return State;
        }

        public OnlineError Respond(string actorId, InvitationState response, DateTimeOffset now,
            Func<OnlineError> accept = null)
        {
            if (response != InvitationState.Accepted && response != InvitationState.Declined &&
                response != InvitationState.Revoked) throw new ArgumentOutOfRangeException(nameof(response));
            if (actorId != (response == InvitationState.Revoked ? SenderId : RecipientId))
                return OnlineError.Forbidden;
            if (m_Accepting) return OnlineError.Conflict;
            if (Refresh(now) == InvitationState.Expired) return OnlineError.Expired;
            if (State == response) return OnlineError.None;
            if (State != InvitationState.Pending) return OnlineError.Conflict;
            if (response == InvitationState.Accepted)
            {
                if (accept == null) throw new ArgumentNullException(nameof(accept));
                m_Accepting = true;
                try
                {
                    var error = accept();
                    if (error != OnlineError.None) return error;
                }
                finally { m_Accepting = false; }
            }
            State = response;
            return OnlineError.None;
        }
    }

    /// <summary>每个实例绑定一个已认证玩家。订阅首次及重连推送完整列表，版本在各自流内递增。</summary>
    public interface ISocialService
    {
        string PlayerId { get; }
        IDisposable SubscribeFriends(Action<long, IReadOnlyList<FriendStatus>> receive);
        IDisposable SubscribeInvitations(Action<long, IReadOnlyList<Invitation>> receive);
        GameOperation<OnlineError> RemoveFriendAsync(string playerId, Guid requestId, CancellationToken cancellationToken);
        GameOperation<OnlineResult<Invitation>> InviteAsync(InvitationKind kind, string recipientId, string targetId,
            Guid requestId, CancellationToken cancellationToken);
        GameOperation<OnlineError> RespondAsync(string invitationId, InvitationState response, Guid requestId,
            CancellationToken cancellationToken);
    }
}
