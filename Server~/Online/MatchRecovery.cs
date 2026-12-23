using System.Security.Cryptography;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.Online;

internal record MatchCheckpoint(long Tick, string Payload);

internal sealed partial class OnlineState
{
    public RecordMap<MatchCheckpoint> Checkpoints { get; init; } = new();
}

internal sealed partial class MatchService
{
    // Never cross a build boundary or an undeclared region. Prefer locality over free capacity.
    private ServerLease SelectServer(Search ticket, int size, string exclude = null, string destination = null) =>
        state.Servers.Values.Where(s => !s.Draining && s.Until > state.Now && s.Id != exclude &&
            (destination == null || destination == s.Id) && s.BuildId == ticket.Build &&
            (string.IsNullOrEmpty(ticket.Region) || s.Region == ticket.Region ||
                (!string.IsNullOrEmpty(ticket.FallbackRegion) && s.Region == ticket.FallbackRegion)))
            .Select(s => (Lease: s, Free: s.Capacity - Reserved(s.Id)))
            .Where(s => s.Free >= size)
            .OrderByDescending(s => s.Lease.Region == ticket.Region)
            .ThenByDescending(s => s.Free).ThenBy(s => s.Lease.Id, StringComparer.Ordinal)
            .FirstOrDefault().Lease;

    private object Recovery(Search ticket, ServerCommand command)
    {
        var saved = state.Checkpoints.GetValueOrDefault(command.MatchId);
        if (command.Action == "Restore")
            return saved == null ? Error(OnlineError.NotFound) : new { error = OnlineError.None, saved.Tick, saved.Payload };
        if (ticket.Status != SearchStatus.Playing) return Error(OnlineError.Conflict);
        if (command.Action == "Migrate")
            return Error(Migrate(ticket, command.Destination) ? OnlineError.None : OnlineError.Unavailable);

        if (command.Tick <= 0 || string.IsNullOrEmpty(command.Payload) || command.Payload.Length > 49152)
            return Error(OnlineError.Conflict);
        if (saved != null && command.Tick <= saved.Tick)
            return Error(saved.Tick == command.Tick && saved.Payload == command.Payload ? OnlineError.None : OnlineError.Conflict);
        state.Checkpoints[command.MatchId] = new(command.Tick, command.Payload);
        state.Dirty = true;
        return Error(OnlineError.None);
    }

    private bool Migrate(Search ticket, string destination)
    {
        if (!state.Checkpoints.ContainsKey(ticket.MatchId)) return false;
        var units = Active.Where(t => t.MatchId == ticket.MatchId).ToArray();
        var successor = SelectServer(ticket, units.Sum(t => t.Players.Length), ticket.Server, destination);
        if (successor == null) return false;
        foreach (var unit in units)
        {
            unit.Server = successor.Id;
            unit.Connections.Clear();
            unit.Generations.Clear();
            foreach (string player in unit.Players)
                unit.Tickets[player] = Convert.ToHexString(RandomNumberGenerator.GetBytes(32));
            Transition(unit, SearchStatus.Assigned);
        }
        return true;
    }
}
