using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

internal record RosterCommand(string Kind, string Action, string Id = null, Guid RequestId = default,
    long Revision = -1, string Target = null, int Capacity = 0, int Seat = -1, bool Private = false,
    string Cursor = null, int PageSize = 20, int MinimumFreeSlots = 1);

internal record RosterReply(OnlineError Error, RosterSnapshot Snapshot = null);

internal sealed class RosterService(OnlineState state)
{
    public object Execute(string actor, RosterCommand command)
    {
        if (command.Kind is not ("Room" or "Party")) return new RosterReply(OnlineError.Conflict);
        var kind = command.Kind == "Room" ? RosterKind.Room : RosterKind.Party;
        if (command.Action == "List")
        {
            var items = state.Groups.Values.Where(g => !g.Private && g.Snapshot.Kind == kind &&
                g.Snapshot.Slots.Count - g.Seen.Count >= Math.Max(1, command.MinimumFreeSlots) &&
                string.CompareOrdinal(g.Snapshot.Id, command.Cursor) > 0)
                .OrderBy(g => g.Snapshot.Id, StringComparer.Ordinal).Take(Math.Clamp(command.PageSize, 1, 64) + 1)
                .Select(g => new { g.Snapshot.Id, capacity = g.Snapshot.Slots.Count, playerCount = g.Seen.Count }).ToList();
            string cursor = null;
            if (items.Count > Math.Clamp(command.PageSize, 1, 64))
            {
                items.RemoveAt(items.Count - 1);
                cursor = items[^1].Id;
            }
            return new { error = OnlineError.None, items, nextCursor = cursor };
        }
        if (command.Action == "Sync")
        {
            var group = Find(kind, actor);
            if (group == null || (!string.IsNullOrEmpty(command.Id) && command.Id != group.Snapshot.Id))
                return new RosterReply(OnlineError.NotFound);
            if (state.Now - group.Seen[actor] >= TimeSpan.FromSeconds(5))
            {
                group.Seen[actor] = state.Now;
                state.Dirty = true;
            }
            return new RosterReply(OnlineError.None, group.Snapshot);
        }
        return state.Once(actor, command.RequestId, command, () => Apply(kind, actor, command));
    }

    private Membership Find(RosterKind kind, string player) =>
        state.Groups.Values.FirstOrDefault(g => g.Snapshot.Kind == kind && g.Seen.ContainsKey(player));

    public RosterReply Apply(RosterKind kind, string actor, RosterCommand command, bool invited = false)
    {
        var current = Find(kind, actor);
        Membership group;
        if (command.Action == "Create")
        {
            if (current != null || command.Capacity is < 1 or > 64) return new(OnlineError.Conflict);
            string id = Guid.NewGuid().ToString("N");
            var slots = Enumerable.Range(0, command.Capacity).Select(i => new RoomSlot(i, null, false)).ToArray();
            group = new(new(kind, id, 0, null, slots), new(), command.Private);
        }
        else if (string.IsNullOrEmpty(command.Id) || !state.Groups.TryGetValue(command.Id, out group)
                 || group.Snapshot.Kind != kind) return new(OnlineError.NotFound);

        var previous = group.Snapshot;
        var room = kind == RosterKind.Room ? new Room(previous.Id, previous.Id, previous.Slots.Count, isPrivate: group.Private) : null;
        var party = kind == RosterKind.Party ? new Party(previous.Id, previous.Slots.Count) : null;
        room?.Apply(previous);
        party?.Apply(previous);
        if (command.Action is "Create" or "Join")
        {
            if (current == group) return new(OnlineError.None, previous);
            if (current != null) return new(OnlineError.Conflict);
            bool allowed = invited || command.Action == "Create";
            if (group.Private && !allowed) return new(OnlineError.Forbidden);
            var error = room != null ? RoomAdmission.TryJoin(room, actor, allowed)
                : party.Join(actor) ? OnlineError.None : OnlineError.Full;
            if (error != OnlineError.None) return new(error);
            group.Seen.Add(actor, state.Now);
        }
        else
        {
            if (current != group) return new(OnlineError.Forbidden);
            if (command.Revision != previous.Revision) return new(OnlineError.Conflict);
            string target = command.Target;
            if (command.Action is "Remove" or "TransferOwnership")
            {
                if (previous.OwnerId != actor || actor == target) return new(OnlineError.Forbidden);
                if (target == null || !group.Seen.ContainsKey(target)) return new(OnlineError.NotFound);
            }
            switch (command.Action)
            {
                case "Leave":
                case "Remove":
                    string departing = command.Action == "Leave" ? actor : target;
                    if (room != null) room.Leave(departing);
                    else party.Leave(departing);
                    group.Seen.Remove(departing);
                    state.Notify(departing, "Left", previous.Id, kind.ToString());
                    break;
                case "TransferOwnership":
                    if (room != null) room.TransferHost(target);
                    else party.TransferLeader(target);
                    break;
                case "Ready":
                case "Unready":
                    bool ready = command.Action == "Ready";
                    if (!(room?.SetReady(actor, ready) ?? party.SetReady(actor, ready))) return new(OnlineError.None, previous);
                    break;
                case "Move":
                    if (room == null || !room.MovePlayer(actor, command.Seat)) return new(OnlineError.Conflict);
                    break;
                default: return new(OnlineError.Conflict);
            }
            if (group.Seen.ContainsKey(actor)) group.Seen[actor] = state.Now;
        }

        var updated = new RosterSnapshot(kind, previous.Id, previous.Revision + 1, room?.HostId ?? party?.LeaderId,
            room?.Slots ?? party.Slots.Select(s => new RoomSlot(s.Index, s.PlayerId, s.IsReady)).ToArray());
        if (group.Seen.Count == 0) state.Groups.Remove(previous.Id);
        else state.Groups[previous.Id] = group with { Snapshot = updated };
        foreach (var player in group.Seen.Keys) state.Notify(player, "Roster", updated.Id, updated.Revision.ToString());
        state.Dirty = true;
        return new(OnlineError.None, command.Action == "Leave" ? null : updated);
    }

    public void Sweep()
    {
        foreach (var group in state.Groups.Values.ToArray())
        {
            foreach (var (player, seen) in group.Seen.ToArray())
            {
                if (state.Now - seen < TimeSpan.FromMinutes(1) || state.IsPlaying(player)) continue;
                var snapshot = state.Groups[group.Snapshot.Id].Snapshot;
                Apply(snapshot.Kind, player, new(snapshot.Kind.ToString(), "Leave", snapshot.Id, Revision: snapshot.Revision));
            }
        }
    }
}
