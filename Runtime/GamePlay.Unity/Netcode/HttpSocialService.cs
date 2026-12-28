using System;
using System.Collections.Generic;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.GamePlay.Online
{
    /// <summary>Call PollAsync periodically on the Unity thread. Mutations do not overwrite newer polls.</summary>
    public sealed class HttpSocialService : ISocialService, IDisposable
    {
        private readonly OnlineSession m_Session;
        private readonly CancellationTokenSource m_Lifetime = new CancellationTokenSource();
        private event Action<long, IReadOnlyList<FriendStatus>> Friends;
        private event Action<long, IReadOnlyList<Invitation>> Invitations;
        private long m_Revision;
        private bool m_Polling;
        public string PlayerId => m_Session.PlayerId;
        public HttpSocialService(OnlineSession session) => m_Session = session ?? throw new ArgumentNullException(nameof(session));

        public IDisposable SubscribeFriends(Action<long, IReadOnlyList<FriendStatus>> receive)
        {
            Friends += receive;
            return new Subscription(() => Friends -= receive);
        }

        public IDisposable SubscribeInvitations(Action<long, IReadOnlyList<Invitation>> receive)
        {
            Invitations += receive;
            return new Subscription(() => Invitations -= receive);
        }

        private sealed class Subscription : IDisposable
        {
            private Action m_Release;
            public Subscription(Action release) => m_Release = release;
            public void Dispose() => Interlocked.Exchange(ref m_Release, null)?.Invoke();
        }

        public async GameOperation<OnlineError> PollAsync(CancellationToken token = default)
        {
            if (m_Polling) return OnlineError.Conflict;
            m_Polling = true;
            try
            {
                var result = await Send("sync", null, null, Guid.Empty, token);
                if (result.Error != OnlineError.None) return result.Error;
                var snapshot = result.Value;
                var friends = Array.ConvertAll(snapshot.contacts, c => new FriendStatus(c.id, FriendRelationship.Friends,
                    c.online ? Presence.Online : Presence.Offline));
                var invitations = Array.ConvertAll(Array.FindAll(snapshot.pending, x => !x.room || !string.IsNullOrEmpty(x.groupId)),
                    ConvertInvite);
                long revision = ++m_Revision;
                Friends?.Invoke(revision, friends);
                if (!m_Lifetime.IsCancellationRequested && !m_Session.IsDisposed) Invitations?.Invoke(revision, invitations);
                return OnlineError.None;
            }
            finally { m_Polling = false; }
        }

        private Invitation ConvertInvite(Pending item) =>
            new Invitation(item.id, Enum.TryParse(item.kind, out InvitationKind kind) ? kind : InvitationKind.Friend,
                item.outgoing ? PlayerId : item.peer, item.outgoing ? item.peer : PlayerId, item.groupId,
                DateTimeOffset.FromUnixTimeMilliseconds(item.expiresAt));

        public async GameOperation<OnlineResult<Invitation>> InviteAsync(InvitationKind kind, string recipientId, string targetId,
            Guid requestId, CancellationToken token = default)
        {
            var reply = await Send(kind == InvitationKind.Friend ? "friend" : "inviteGroup", recipientId, targetId, requestId, token);
            if (reply.Error != OnlineError.None) return new OnlineResult<Invitation>(reply.Error);
            var item = Array.Find(reply.Value.pending, p => p.outgoing && p.peer == recipientId);
            if (item == null) return new OnlineResult<Invitation>(OnlineError.Unavailable);
            var invite = ConvertInvite(item);
            return invite.Kind == kind ? new OnlineResult<Invitation>(invite) : new OnlineResult<Invitation>(OnlineError.Conflict);
        }

        public async GameOperation<OnlineError> RespondAsync(string invitationId, InvitationState response, Guid requestId,
            CancellationToken token = default)
        {
            string action = response switch
            {
                InvitationState.Accepted => "accept",
                InvitationState.Declined => "decline",
                InvitationState.Revoked => "revoke",
                _ => throw new ArgumentOutOfRangeException(nameof(response))
            };
            return (await Send(action, invitationId, null, requestId, token)).Error;
        }

        public async GameOperation<OnlineError> RemoveFriendAsync(string playerId, Guid requestId, CancellationToken token = default) =>
            (await Send("remove", playerId, null, requestId, token)).Error;

        private async GameOperation<OnlineResult<Snapshot>> Send(string action, string target, string group, Guid id, CancellationToken token)
        {
            if (m_Lifetime.IsCancellationRequested) return new OnlineResult<Snapshot>(OnlineError.Cancelled);
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(m_Lifetime.Token, token);
            var result = await m_Session.CallAsync<Snapshot>(OnlineEndpoint.Social, new Request
                { action = action, target = target, groupId = group, requestId = id.ToString() }, linked.Token);
            if (linked.IsCancellationRequested) return new OnlineResult<Snapshot>(OnlineError.Cancelled);
            if (result.Error == OnlineError.None && (result.Value.contacts == null || result.Value.pending == null))
                return new OnlineResult<Snapshot>(OnlineError.Unavailable);
            return result;
        }

        public void Dispose()
        {
            if (m_Lifetime.IsCancellationRequested) return;
            m_Lifetime.Cancel();
            m_Lifetime.Dispose();
            Friends = null;
            Invitations = null;
        }

        [Serializable] private sealed class Request { public string action, target, groupId, requestId; }
#pragma warning disable CS0649
        [Serializable] private sealed class Snapshot : ServiceReply { public Contact[] contacts; public Pending[] pending; }
        [Serializable] private sealed class Contact { public string id; public bool online; }
        [Serializable] private sealed class Pending { public string id, peer, kind, groupId; public bool outgoing, room; public long expiresAt; }
#pragma warning restore CS0649
    }
}
