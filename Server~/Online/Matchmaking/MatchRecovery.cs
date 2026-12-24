using System.Security.Cryptography;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.Online;

internal record MatchCheckpoint(long Tick, string Payload, string Encoding = null, long BaseTick = 0, string Input = null);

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
            .Where(s => s.Free >= size && (ticket.Spectators.Length == 0 ||
                s.Lease.SpectatorCapacity - ReservedSpectators(s.Lease.Id) >= ticket.Spectators.Length))
            .OrderByDescending(s => s.Lease.Region == ticket.Region)
            .ThenByDescending(s => s.Free).ThenBy(s => s.Lease.Id, StringComparer.Ordinal)
            .FirstOrDefault().Lease;

    private object Recovery(Search ticket, ServerCommand command)
    {
        var saved = state.Checkpoints.GetValueOrDefault(command.MatchId);
        if (command.Action == "Restore")
            return saved == null ? Error(OnlineError.NotFound) : new { error = OnlineError.None, saved.Tick, saved.Payload, saved.Encoding, ticket.Epoch };
        if (ticket.Status != SearchStatus.Playing) return Error(OnlineError.Conflict);
        if (command.Action == "Migrate")
            return Error(Migrate(ticket, command.Destination) ? OnlineError.None : OnlineError.Unavailable);

        if (command.Tick <= 0 || string.IsNullOrEmpty(command.Payload) || command.Payload.Length > 49152)
            return Error(OnlineError.Conflict);
        if (saved != null && command.Tick <= saved.Tick)
            return Error(saved.Tick == command.Tick && (saved.Input ?? saved.Payload) == command.Payload &&
                saved.BaseTick == command.BaseTick && saved.Encoding == command.Encoding ? OnlineError.None : OnlineError.Conflict);

        string payload = command.Payload;
        if (command.Encoding == "base64")
        {
            byte[] bytes;
            try { bytes = Convert.FromBase64String(payload); }
            catch (FormatException) { return Error(OnlineError.Conflict); }
            if (bytes.Length == 0) return Error(OnlineError.Conflict);
            if (command.BaseTick != 0)
            {
                if (saved?.Encoding != "base64" || command.BaseTick != saved.Tick) return Error(OnlineError.Conflict);
                // Append a game-defined delta to the last snapshot. Store the materialized stream,
                // so a successor only needs one Restore even if earlier checkpoints were archived.
                byte[] previous = Convert.FromBase64String(saved.Payload);
                if (previous.Length + bytes.Length > 36864) return Error(OnlineError.Conflict);
                payload = Convert.ToBase64String([..previous, ..bytes]);
            }
        }
        else if (command.Encoding != null || command.BaseTick != 0) return Error(OnlineError.Conflict);
        state.Checkpoints[command.MatchId] = new(command.Tick, payload, command.Encoding, command.BaseTick,
            command.BaseTick == 0 ? null : command.Payload);
        state.Dirty = true;
        return Error(OnlineError.None);
    }

    private bool Migrate(Search ticket, string destination)
    {
        if (!state.Checkpoints.ContainsKey(ticket.MatchId)) return false;
        var units = Tickets("match/" + ticket.MatchId).ToArray();
        var successor = SelectServer(ticket, units.Sum(t => t.Players.Length), ticket.Server, destination);
        if (successor == null) return false;
        foreach (var unit in units)
        {
            unit.Server = successor.Id;
            unit.Epoch++;
            unit.Recovering = true;
            unit.Connections.Clear();
            unit.Generations.Clear();
            foreach (string player in unit.Members())
                unit.Tickets[player] = Convert.ToHexString(RandomNumberGenerator.GetBytes(32));
            Transition(unit, SearchStatus.Assigned);
        }
        return true;
    }
}
