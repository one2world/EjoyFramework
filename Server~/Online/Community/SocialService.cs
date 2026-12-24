using System.Net;
using System.Net.Sockets;
using System.Text.Json.Serialization;
using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

internal record SocialCommand(string Action, string Target, string Room, int? Look = null,
    Guid RequestId = default, string GroupId = null);
internal record Contact(string Id, bool Online,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? Look);
internal record PendingInvitation(string Id, string Peer, bool Outgoing, bool Room,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? Look,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string Kind, long ExpiresAt, string GroupId);
internal record SocialSnapshot(string Actor, string Error, Contact[] Contacts, PendingInvitation[] Pending, string Join);
internal record PresenceLease(string Actor, DateTimeOffset Seen, string Room, int Look, string Instance);

internal sealed partial class OnlineState
{
    public RecordMap<PresenceLease> Presence { get; init; } = new();
    public RecordMap<string> LanInvites { get; init; } = new();
    public RecordMap<HashSet<string>> Blocked { get; init; } = new();

    public bool IsBlocked(string a, string b) =>
        (Blocked.TryGetValue(a, out var left) && left.Contains(b)) ||
        (Blocked.TryGetValue(b, out var right) && right.Contains(a));
}

// Preserve presence across cooperating local hosts, but invalidate it on orderly shutdown.
// After an abrupt process loss the heartbeat TTL still applies.
internal sealed class PresenceHost : IDisposable
{
    private readonly FileStream m_Marker;
    private readonly string m_Folder;
    public string Id { get; } = Guid.NewGuid().ToString("N");

    public PresenceHost(string folder)
    {
        m_Folder = folder;
        m_Marker = new FileStream(Marker(Id), FileMode.CreateNew, FileAccess.Write,
            FileShare.Read | FileShare.Delete, 1, FileOptions.DeleteOnClose);
    }

    private string Marker(string id) => Path.Combine(m_Folder, ".presence-" + id);
    public bool Active(string id) => id == Id || (Guid.TryParseExact(id, "N", out _) && File.Exists(Marker(id)));
    public void Dispose() => m_Marker.Dispose();
}

internal sealed class SocialService(OnlineState state, HashSet<string> players, PresenceHost instance)
{
    private bool Live(PresenceLease lease) => lease != null && (state.Persistent || instance.Active(lease.Instance)) &&
        state.Now - lease.Seen < TimeSpan.FromSeconds(20);

    private PresenceLease Latest(string player) => state.Presence.Indexed(player).Select(x => x.Value)
        .Where(p => p.Actor == player && Live(p)).MaxBy(p => p.Seen);

    public object Execute(Identity user, SocialCommand command)
    {
        string actor = user.Id;
        string device = user.Session ?? actor;
        string room = "";
        if (!string.IsNullOrEmpty(command.Room))
        {
            if (!IPEndPoint.TryParse(command.Room, out var endpoint) ||
                endpoint.Port == 0 || endpoint.AddressFamily != AddressFamily.InterNetwork)
                return new SocialSnapshot(actor, "InvalidRoom", [], [], "");
            room = endpoint.ToString();
        }

        foreach (var (id, item) in state.Invitations.Indexed(actor))
        {
            if (item.Refresh(state.Now) == InvitationState.Pending && state.LanInvites.TryGetValue(id, out string source)
                && (!Live(state.Presence.GetValueOrDefault(source)) || (source == device && item.TargetId != room)))
                item.Respond(item.SenderId, InvitationState.Revoked, state.Now);
            if (state.Now > item.ExpiresAt.AddMinutes(1))
            {
                state.Invitations.Remove(id);
                state.LanInvites.Remove(id);
            }
        }
        foreach (var (key, lease) in state.Presence.Indexed(actor))
            if (state.Now - lease.Seen >= TimeSpan.FromSeconds(20)) state.Presence.Remove(key);
        var previous = state.Presence.GetValueOrDefault(device);
        state.Presence[device] = new(actor, state.Now, room, command.Look ?? previous?.Look ?? 0, instance.Id);
        state.Dirty = true;
        object Run()
        {
            var result = Dispatch(actor, device, command, out string join);
            return Snapshot(actor, command, result, join);
        }
        return command.RequestId == Guid.Empty || command.Action == "sync" ? Run()
            : state.Once(actor, command.RequestId, command, Run);
    }

    public SocialSnapshot Snapshot(string actor, SocialCommand command, OnlineError error, string join = "")
    {
        int? Appearance(string player) => command.Look.HasValue ? Latest(player)?.Look ?? 0 : null;
        var contacts = state.Contacts(actor).Where(id => players.Contains(id) || state.Accounts.ContainsKey(id))
            .Select(id => new Contact(id, Latest(id) != null, Appearance(id))).ToArray();
        var pending = state.Invitations.Indexed(actor).Select(x => x.Value).Where(i => i.State == InvitationState.Pending &&
            (i.SenderId == actor || i.RecipientId == actor)).Select(i =>
        {
            string peer = i.SenderId == actor ? i.RecipientId : i.SenderId;
            return new PendingInvitation(i.Id, peer, i.SenderId == actor, i.Kind == InvitationKind.Room,
                Appearance(peer), i.Kind == InvitationKind.Friend || state.LanInvites.ContainsKey(i.Id) ? null : i.Kind.ToString(),
                i.ExpiresAt.ToUnixTimeMilliseconds(), state.LanInvites.ContainsKey(i.Id) ? null : i.TargetId);
        }).ToArray();
        return new(actor, error.ToString(), contacts, pending, join);
    }

    private OnlineError Dispatch(string actor, string device, SocialCommand command, out string join)
    {
        join = "";
        if (command.Action == "sync") return OnlineError.None;
        string target = command.Target;
        if (string.IsNullOrEmpty(target)) return OnlineError.NotFound;
        if (command.Action is "accept" or "decline" or "revoke")
        {
            if (!state.Invitations.TryGetValue(target, out var invitation)) return OnlineError.NotFound;
            var response = command.Action switch
            {
                "accept" => InvitationState.Accepted,
                "decline" => InvitationState.Declined,
                _ => InvitationState.Revoked
            };
            bool lan = state.LanInvites.TryGetValue(target, out string source);
            var result = invitation.Respond(actor, response, state.Now, () =>
            {
                if (invitation.Kind == InvitationKind.Friend)
                    state.SetFriends(Friendship.Between(actor, invitation.SenderId), true);
                else if (!lan)
                {
                    if (!state.Groups.TryGetValue(invitation.TargetId, out var group) ||
                        group.Snapshot.OwnerId != invitation.SenderId) return OnlineError.Forbidden;
                    var kind = group.Snapshot.Kind;
                    return new RosterService(state).Apply(kind, actor,
                        new(kind.ToString(), "Join", invitation.TargetId), true).Error;
                }
                return OnlineError.None;
            });
            if (result == OnlineError.None && lan && response == InvitationState.Accepted)
            {
                var host = state.Presence.GetValueOrDefault(source);
                if (state.Now >= invitation.ExpiresAt || !Live(host) || host.Room != invitation.TargetId ||
                    !state.AreFriends(Friendship.Between(actor, invitation.SenderId))) return OnlineError.Expired;
                join = invitation.TargetId;
            }
            return result;
        }

        if (actor == target || !state.Known(players, target)) return OnlineError.NotFound;
        var pair = Friendship.Between(actor, target);
        if (command.Action is "remove" or "block" or "unblock")
        {
            if (!state.Blocked.TryGetValue(actor, out var blocked)) state.Blocked[actor] = blocked = new();
            if (command.Action == "unblock") { blocked.Remove(target); return OnlineError.None; }
            if (command.Action == "block") blocked.Add(target);
            state.SetFriends(pair, false);
            foreach (var item in state.Invitations.Indexed(actor).Select(x => x.Value))
                if (Friendship.Between(item.SenderId, item.RecipientId) == pair)
                    item.Respond(item.SenderId, InvitationState.Revoked, state.Now);
            return OnlineError.None;
        }

        if (state.IsBlocked(actor, target) || command.Action is not ("friend" or "invite" or "inviteGroup"))
            return OnlineError.Forbidden;
        bool friend = command.Action == "friend";
        if (friend == state.AreFriends(pair)) return OnlineError.Forbidden;
        var kindToSend = friend ? InvitationKind.Friend : InvitationKind.Room;
        string destination = null;
        if (command.Action == "inviteGroup")
        {
            if (command.GroupId == null || !state.Groups.TryGetValue(command.GroupId, out var group) ||
                group.Snapshot.OwnerId != actor) return OnlineError.Forbidden;
            destination = command.GroupId;
            kindToSend = group.Snapshot.Kind == RosterKind.Room ? InvitationKind.Room : InvitationKind.Party;
        }
        else if (!friend)
        {
            destination = state.Presence[device].Room;
            if (destination.Length == 0 || Latest(target) == null) return OnlineError.Unavailable;
        }
        foreach (var item in state.Invitations.Indexed(actor).Select(x => x.Value))
            if (item.State == InvitationState.Pending && Friendship.Between(item.SenderId, item.RecipientId) == pair)
                return item.SenderId == actor && item.TargetId == destination ? OnlineError.None : OnlineError.Conflict;
        if (state.Invitations.Indexed(actor).Count() >= 4096) return OnlineError.Unavailable;
        string id = Guid.NewGuid().ToString("N");
        state.Invitations.Add(id, new Invitation(id, kindToSend, actor, target, destination, state.Now.AddMinutes(friend ? 10 : 2)));
        if (command.Action == "invite") state.LanInvites[id] = device;
        state.Notify(target, "Invitation", actor, id);
        return OnlineError.None;
    }
}
