using System.Net;
using System.Net.Sockets;
using System.Text.Json.Serialization;
using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

internal record SocialCommand(string Action, string Target, string Room, int? Look = null);
internal record Contact(string Id, bool Online,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? Look);
internal record PendingInvitation(string Id, string Peer, bool Outgoing, bool Room,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? Look);
internal record SocialSnapshot(string Actor, string Error, Contact[] Contacts, PendingInvitation[] Pending, string Join);

/// <summary>One authority per host. Polls renew presence and advertise the current LAN endpoint.</summary>
internal sealed class SocialService
{
    private readonly record struct Player(DateTimeOffset Seen, string Room, int Look = 0);
    private readonly Dictionary<string, Player> m_Players;
    private readonly Dictionary<string, Invitation> m_Invitations = new();
    private readonly object m_Gate = new();
    private readonly FriendshipStore m_Friends;
    private readonly TimeProvider m_Clock;

    public SocialService(IEnumerable<string> players, FriendshipStore friends, TimeProvider clock)
    {
        m_Players = players.ToDictionary(id => id, _ => new Player(DateTimeOffset.MinValue, ""));
        m_Friends = friends;
        m_Clock = clock;
    }

    private bool Online(string player, DateTimeOffset now) =>
        now - m_Players[player].Seen < TimeSpan.FromSeconds(20);

    public SocialSnapshot Execute(string actor, SocialCommand command)
    {
        string room = "";
        if (!string.IsNullOrEmpty(command.Room))
        {
            if (!IPEndPoint.TryParse(command.Room, out var endpoint) ||
                endpoint.Port == 0 || endpoint.AddressFamily != AddressFamily.InterNetwork)
                return new(actor, "InvalidRoom", [], [], "");
            room = endpoint.ToString();
        }

        lock (m_Gate)
        {
            var now = m_Clock.GetUtcNow();
            Expire(now);
            var previous = m_Players[actor];
            m_Players[actor] = new Player(now, room, command.Look ?? previous.Look);
            if (previous.Room != room)
                foreach (var item in m_Invitations.Values)
                    if (item.SenderId == actor && item.Kind == InvitationKind.Room)
                        item.Respond(actor, InvitationState.Revoked, now);

            string join = "";
            OnlineError error;
            try { error = Dispatch(actor, command, now, out join); }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                error = OnlineError.Unavailable;
            }
            // Older clients omit look. Keep their exact payload and treat appearance IDs as opaque.
            int? Appearance(string player) => command.Look.HasValue ? m_Players[player].Look : null;
            var contacts = m_Players.Keys.Where(id => m_Friends.Contains(Friendship.Between(id, actor)))
                .Select(id => new Contact(id, Online(id, now), Appearance(id))).ToArray();
            var pending = m_Invitations.Values.Where(i => i.State == InvitationState.Pending &&
                (i.SenderId == actor || i.RecipientId == actor))
                .Select(i =>
                {
                    string peer = i.SenderId == actor ? i.RecipientId : i.SenderId;
                    return new PendingInvitation(i.Id, peer, i.SenderId == actor,
                        i.Kind == InvitationKind.Room, Appearance(peer));
                }).ToArray();
            return new(actor, error.ToString(), contacts, pending, join);
        }
    }

    private void Expire(DateTimeOffset now)
    {
        foreach (var item in m_Invitations.Values)
        {
            if (item.Refresh(now) == InvitationState.Pending && item.Kind == InvitationKind.Room &&
                !Online(item.SenderId, now))
                item.Respond(item.SenderId, InvitationState.Revoked, now);
            if (now - item.ExpiresAt > TimeSpan.FromMinutes(1)) m_Invitations.Remove(item.Id);
        }
    }

    private OnlineError Dispatch(string actor, SocialCommand command, DateTimeOffset now, out string join)
    {
        join = "";
        if (command.Action == "sync") return OnlineError.None;
        string target = command.Target;
        if (string.IsNullOrEmpty(target)) return OnlineError.NotFound;
        if (command.Action is "accept" or "decline" or "revoke")
        {
            if (!m_Invitations.TryGetValue(target, out var invitation)) return OnlineError.NotFound;
            var response = command.Action switch
            {
                "accept" => InvitationState.Accepted,
                "decline" => InvitationState.Declined,
                _ => InvitationState.Revoked
            };
            var result = invitation.Respond(actor, response, now, () =>
            {
                if (invitation.Kind == InvitationKind.Friend)
                    m_Friends.Set(Friendship.Between(actor, invitation.SenderId), true);
                return OnlineError.None;
            });
            if (result == OnlineError.None && invitation.Kind == InvitationKind.Room && response == InvitationState.Accepted)
            {
                if (now >= invitation.ExpiresAt || !Online(invitation.SenderId, now) ||
                    m_Players[invitation.SenderId].Room != invitation.TargetId ||
                    !m_Friends.Contains(Friendship.Between(actor, invitation.SenderId))) return OnlineError.Expired;
                join = invitation.TargetId;
            }
            return result;
        }

        if (actor == target || !m_Players.ContainsKey(target)) return OnlineError.NotFound;
        var pair = Friendship.Between(actor, target);
        if (command.Action == "remove")
        {
            m_Friends.Set(pair, false);
            foreach (var item in m_Invitations.Values)
                if (Friendship.Between(item.SenderId, item.RecipientId) == pair)
                    item.Respond(item.SenderId, InvitationState.Revoked, now);
            return OnlineError.None;
        }

        if (command.Action is not ("friend" or "invite")) return OnlineError.Forbidden;
        bool room = command.Action == "invite";
        if (room != m_Friends.Contains(pair)) return OnlineError.Forbidden;
        if (room && (m_Players[actor].Room.Length == 0 || !Online(target, now))) return OnlineError.Unavailable;
        foreach (var item in m_Invitations.Values)
            if (item.State == InvitationState.Pending && Friendship.Between(item.SenderId, item.RecipientId) == pair)
                return item.SenderId == actor ? OnlineError.None : OnlineError.Conflict;
        if (m_Invitations.Count >= 4096) return OnlineError.Unavailable;
        string id = Guid.NewGuid().ToString("N");
        m_Invitations.Add(id, new Invitation(id, room ? InvitationKind.Room : InvitationKind.Friend,
            actor, target, room ? m_Players[actor].Room : null, now.AddMinutes(room ? 2 : 10)));
        return OnlineError.None;
    }
}
