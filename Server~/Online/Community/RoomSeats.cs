using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.Online;

/// <summary>Transaction-local changes. The room remains the authority for player seats and readiness.</summary>
internal sealed class RoomSeats(Room room, RosterSnapshot snapshot)
{
    public RoomSlot[] Spectators { get; } = snapshot.SpectatorSlots.ToArray();
    public List<SeatChangeRequest> Requests { get; } = snapshot.SeatRequests.ToList();

    public static bool ValidRole(string role) => role is null or "" or "Player" or "Spectator";

    private bool Available(RoomMemberRole role, int index)
    {
        var slots = role == RoomMemberRole.Player ? room.Slots : Spectators;
        return (uint)index < (uint)slots.Count && slots[index].IsEmpty;
    }

    public void DiscardUnavailable() => Requests.RemoveAll(r => !Available(r.Role, r.Seat));

    public OnlineError Join(string actor)
    {
        int seat = Array.FindIndex(Spectators, s => s.IsEmpty);
        if (seat < 0) return OnlineError.Full;
        Spectators[seat] = new(seat, actor, false);
        return OnlineError.None;
    }

    public void Leave(string member)
    {
        int index = Array.FindIndex(Spectators, s => s.PlayerId == member);
        if (index >= 0) Spectators[index] = new(index, null, false);
        else room.Leave(member);
        Requests.RemoveAll(r => r.PlayerId == member);
    }

    public OnlineError Change(string actor, RosterCommand command)
    {
        var role = command.Role == "Spectator" ? RoomMemberRole.Spectator : RoomMemberRole.Player;
        int seat = command.Seat;
        string member = actor;
        bool owner = actor == snapshot.OwnerId;
        switch (command.Action)
        {
            case "Move":
                if (!owner && (snapshot.RequireSeatApproval || role == RoomMemberRole.Spectator || snapshot.IsSpectator(actor)))
                    return OnlineError.Forbidden;
                break;
            case "MoveMember":
                if (!owner) return OnlineError.Forbidden;
                member = command.Target;
                break;
            case "RequestSeatChange":
                if (owner || !Available(role, seat)) return OnlineError.Conflict;
                Requests.RemoveAll(r => r.PlayerId == actor);
                Requests.Add(new(Guid.NewGuid().ToString("N"), actor, role, seat));
                return OnlineError.None;
            case "ApproveSeatChange":
            case "RejectSeatChange":
                if (!owner) return OnlineError.Forbidden;
                var request = Requests.Find(r => r.Id == command.SeatRequestId);
                if (request == null) return OnlineError.NotFound;
                if (command.Action == "RejectSeatChange")
                {
                    Requests.Remove(request);
                    return OnlineError.None;
                }
                (member, role, seat) = (request.PlayerId, request.Role, request.Seat);
                break;
            default: return OnlineError.Conflict;
        }
        if (string.IsNullOrEmpty(member)) return OnlineError.NotFound;
        if (!Available(role, seat)) return OnlineError.Conflict;
        int spectator = Array.FindIndex(Spectators, s => s.PlayerId == member);
        if (spectator < 0 && !room.Contains(member)) return OnlineError.NotFound;
        if (role == RoomMemberRole.Spectator)
        {
            if (member == room.HostId) return OnlineError.Forbidden;
            Leave(member);
            Spectators[seat] = new(seat, member, false);
        }
        else if (spectator >= 0)
        {
            if (!room.Join(member)) return OnlineError.Conflict;
            if (room.Slots[seat].PlayerId != member && !room.MovePlayer(member, seat)) return OnlineError.Conflict;
            Spectators[spectator] = new(spectator, null, false);
        }
        else if (!room.MovePlayer(member, seat)) return OnlineError.Conflict;
        Requests.RemoveAll(r => r.PlayerId == member);
        DiscardUnavailable();
        return OnlineError.None;
    }
}
