using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

internal record RosterCommand(string Kind, string Action, string Id = null, Guid RequestId = default,
    long Revision = -1, string Target = null, int Capacity = 0, int Seat = -1);

internal record RosterReply(OnlineError Error, RosterSnapshot Snapshot = null);

/// <summary>Single-process authority for open parties and rooms. Identity comes from the host.</summary>
internal sealed class RosterService(TimeProvider clock)
{
    private sealed class Roster
    {
        public readonly Room Room;
        public readonly Party Party;
        public long Revision;
        public string Id => Room?.Id ?? Party.Id;
        public string Owner => Room?.HostId ?? Party?.LeaderId;
        public readonly Dictionary<string, DateTimeOffset> Members = new();

        public Roster(RosterKind kind, int capacity, string actor)
        {
            string id = Guid.NewGuid().ToString("N");
            if (kind == RosterKind.Room) Room = new Room(id, id, capacity, actor);
            else Party = new Party(id, capacity, actor);
        }

        public RosterReply Read()
        {
            var slots = Room?.Slots ?? Party.Slots
                .Select(s => new RoomSlot(s.Index, s.PlayerId, s.IsReady)).ToArray();
            return new(OnlineError.None, new RosterSnapshot(Room != null ? RosterKind.Room : RosterKind.Party,
                Id, Revision, Owner, slots, Room?.State ?? RoomState.Waiting));
        }

        public OnlineError Join(string player) => Room != null
            ? RoomAdmission.TryJoin(Room, player)
            : Party.Join(player) ? OnlineError.None : OnlineError.Full;

        public void Leave(string player)
        {
            if (Room != null) Room.Leave(player);
            else Party.Leave(player);
            Members.Remove(player);
            Revision++;
        }
    }

    private readonly object m_Gate = new();
    private readonly Dictionary<(RosterKind, string), Roster> m_Rosters = new();
    private readonly Dictionary<(RosterKind, string), Roster> m_Membership = new();
    private readonly Dictionary<(string, Guid), (RosterCommand Request, RosterReply Reply)> m_Replies = new();
    private readonly Queue<((string, Guid) Key, DateTimeOffset Expires)> m_Expiry = new();
    private DateTimeOffset m_NextSweep;

    public RosterReply Execute(string actor, RosterCommand request)
    {
        if (request.Kind is not ("Party" or "Room")) return new(OnlineError.Conflict);
        var kind = request.Kind == "Party" ? RosterKind.Party : RosterKind.Room;
        lock (m_Gate)
        {
            var now = clock.GetUtcNow();
            Sweep(now);
            m_Membership.TryGetValue((kind, actor), out var current);
            if (request.Action == "Sync")
            {
                if (current == null || (!string.IsNullOrEmpty(request.Id) && request.Id != current.Id))
                    return new(OnlineError.NotFound);
                current.Members[actor] = now;
                return current.Read();
            }

            var key = (actor, request.RequestId);
            if (request.RequestId == Guid.Empty) return new(OnlineError.Conflict);
            if (m_Replies.TryGetValue(key, out var cached))
                return cached.Request == request ? cached.Reply : new(OnlineError.Conflict);
            if (m_Replies.Count >= 4096) return new(OnlineError.Unavailable);

            var reply = Apply(kind, actor, request, current, now);
            m_Replies.Add(key, (request, reply));
            m_Expiry.Enqueue((key, now.AddMinutes(2)));
            return reply;
        }
    }

    private RosterReply Apply(RosterKind kind, string actor, RosterCommand request, Roster current, DateTimeOffset now)
    {
        if (request.Action == "Create")
        {
            if (current != null || request.Capacity is < 1 or > 64) return new(OnlineError.Conflict);
            var created = new Roster(kind, request.Capacity, actor);
            m_Rosters.Add((kind, created.Id), created);
            AddMember(kind, created, actor, now);
            return created.Read();
        }

        if (!m_Rosters.TryGetValue((kind, request.Id), out var roster)) return new(OnlineError.NotFound);
        if (request.Action == nameof(RosterAction.Join))
        {
            if (current == roster) return roster.Read();
            if (current != null) return new(OnlineError.Conflict);
            var error = roster.Join(actor);
            if (error != OnlineError.None) return new(error);
            AddMember(kind, roster, actor, now);
            return roster.Read();
        }

        if (current != roster) return new(OnlineError.Forbidden);
        if (request.Revision != roster.Revision) return new(OnlineError.Conflict);
        roster.Members[actor] = now;
        switch (request.Action)
        {
            case nameof(RosterAction.Leave):
                RemoveMember(kind, roster, actor);
                return new(OnlineError.None);
            case nameof(RosterAction.Remove):
            case nameof(RosterAction.TransferOwnership):
                if (roster.Owner != actor || actor == request.Target) return new(OnlineError.Forbidden);
                if (request.Target == null || !roster.Members.ContainsKey(request.Target))
                    return new(OnlineError.NotFound);
                if (request.Action == nameof(RosterAction.Remove))
                    RemoveMember(kind, roster, request.Target);
                else
                {
                    if (roster.Room != null) roster.Room.TransferHost(request.Target);
                    else roster.Party.TransferLeader(request.Target);
                    roster.Revision++;
                }
                break;
            case nameof(RosterAction.Ready):
            case nameof(RosterAction.Unready):
                bool ready = request.Action == nameof(RosterAction.Ready);
                if (roster.Room?.SetReady(actor, ready) ?? roster.Party.SetReady(actor, ready)) roster.Revision++;
                break;
            case "Move":
                if (roster.Room == null || !roster.Room.MovePlayer(actor, request.Seat))
                    return new(OnlineError.Conflict);
                roster.Revision++;
                break;
            default:
                return new(OnlineError.Conflict);
        }
        return roster.Read();
    }

    private void AddMember(RosterKind kind, Roster roster, string actor, DateTimeOffset now)
    {
        m_Membership.Add((kind, actor), roster);
        roster.Members.Add(actor, now);
        roster.Revision++;
    }

    private void RemoveMember(RosterKind kind, Roster roster, string actor)
    {
        roster.Leave(actor);
        m_Membership.Remove((kind, actor));
        if (roster.Members.Count == 0) m_Rosters.Remove((kind, roster.Id));
    }

    private void Sweep(DateTimeOffset now)
    {
        while (m_Expiry.TryPeek(out var entry) && entry.Expires <= now)
            m_Replies.Remove(m_Expiry.Dequeue().Key);
        if (now < m_NextSweep) return;
        m_NextSweep = now.AddSeconds(1);
        foreach (var ((kind, player), roster) in m_Membership)
            if (now - roster.Members[player] >= TimeSpan.FromSeconds(60))
                RemoveMember(kind, roster, player);
    }
}
