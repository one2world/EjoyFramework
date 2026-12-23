using System.Security.Cryptography;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.Online;

internal record ServerCommand(string Action, string Host = null, int Port = 0, int Capacity = 0,
    string Region = "", string BuildId = "", string MatchId = null, string TicketId = null, string PlayerId = null,
    string ConnectionId = null);
internal record ServerLease(string Id, string Host, int Port, int Capacity, string Region, string BuildId,
    DateTimeOffset Until, bool Draining = false);
internal record MatchCommand(string Action = "Start", string SearchId = null, string PartyId = null,
    long PartyRevision = -1, string GameMode = "", string Map = "", string BuildId = "", string Region = "",
    int TeamSize = 1, Dictionary<string, string> GroupAttributes = null);
internal enum SearchStatus { Queued, Assigned, Playing, Cancelled, Expired, Finished }
internal record Search(string Id, string Leader, string[] Players, string PartyId, long Revision, string Mode,
    string Map, string Build, string Region, int Size, DateTimeOffset Created)
{
    public SearchStatus Status { get; set; }
    public string MatchId { get; set; }
    public string Server { get; set; }
    public DateTimeOffset Until { get; set; } = Created.AddMinutes(2);
    public Dictionary<string, string> Tickets { get; init; } = new();
    public Dictionary<string, string> Connections { get; init; } = new();
    public bool Active => Status is SearchStatus.Queued or SearchStatus.Assigned or SearchStatus.Playing;
}

internal sealed partial class OnlineState
{
    public Dictionary<string, DateTimeOffset> Cancellations { get; init; } = new();
    public Dictionary<string, ServerLease> Servers { get; init; } = new();
    public Dictionary<string, Search> Searches { get; init; } = new();
    public bool IsPlaying(string player) => Searches.Values.Any(s => s.Status == SearchStatus.Playing && s.Players.Contains(player));
}

internal sealed class MatchService(OnlineState state)
{
    private IEnumerable<Search> Active => state.Searches.Values.Where(t => t.Active);
    private int Reserved(string server) => Active.Where(t => t.Server == server).Sum(t => t.Players.Length);
    private static object Error(OnlineError error) => new { error };

    private bool Valid(Search ticket) => ticket.PartyId == null ||
        (state.Groups.TryGetValue(ticket.PartyId, out var party) && party.Snapshot.Revision == ticket.Revision);

    private void Transition(Search ticket, SearchStatus status)
    {
        if (ticket.Status == SearchStatus.Playing)
        {
            // Battle heartbeats belong to the game server. Allow a full lobby reconnect window after play.
            foreach (var group in state.Groups.Values)
                foreach (var player in ticket.Players)
                    if (group.Seen.ContainsKey(player)) group.Seen[player] = state.Now;
        }
        ticket.Status = status;
        ticket.Until = state.Now.AddSeconds(status switch
        {
            SearchStatus.Assigned => 45,
            SearchStatus.Playing => 14400,
            _ => 600
        });
        if (!ticket.Active)
        {
            ticket.Tickets.Clear();
            ticket.Connections.Clear();
        }
        foreach (var player in ticket.Players) state.Notify(player, "Match", ticket.Id, status.ToString());
    }

    private void End(Search ticket, SearchStatus status)
    {
        foreach (var unit in Active.Where(s => s == ticket || (ticket.MatchId != null && s.MatchId == ticket.MatchId)).ToArray())
            Transition(unit, status);
    }

    public void Sweep()
    {
        foreach (var (id, until) in state.Cancellations)
            if (until <= state.Now) { state.Cancellations.Remove(id); state.Dirty = true; }
        foreach (var ticket in state.Searches.Values)
        {
            if (!ticket.Active)
            {
                if (ticket.Until <= state.Now) { state.Searches.Remove(ticket.Id); state.Dirty = true; }
                continue;
            }
            if (ticket.Until <= state.Now || (ticket.Server != null &&
                (!state.Servers.TryGetValue(ticket.Server, out var server) || server.Until <= state.Now)))
                End(ticket, SearchStatus.Expired);
            else if (ticket.Status != SearchStatus.Playing && !Valid(ticket)) End(ticket, SearchStatus.Cancelled);
        }
    }

    public object Player(string actor, MatchCommand command)
    {
        var attributes = command.GroupAttributes;
        string requested = command.SearchId ?? attributes?.GetValueOrDefault("searchId");
        command = command with { Region = attributes?.GetValueOrDefault("region") ?? command.Region };
        string partyId = command.PartyId ?? attributes?.GetValueOrDefault("partyId");
        long revision = command.PartyRevision;
        if (revision < 0 && long.TryParse(attributes?.GetValueOrDefault("partyRevision"), out long parsed)) revision = parsed;
        if (command.Action == "Current" && requested == null)
            requested = Active.FirstOrDefault(t => t.Players.Contains(actor))?.Id;
        if (!Guid.TryParse(requested, out var guid) || guid == Guid.Empty) return Error(OnlineError.NotFound);
        string id = guid.ToString("N");
        if (!state.Searches.TryGetValue(id, out var ticket))
        {
            // A cancel may reach the host before the original POST. Scope tombstones to the initiator.
            string cancellation = actor + "/" + id;
            if (command.Action == "Cancel" && !state.Cancellations.ContainsKey(cancellation))
            {
                if (state.Cancellations.Count >= 4096) return Error(OnlineError.Unavailable);
                state.Cancellations[cancellation] = state.Now.AddMinutes(10);
                state.Dirty = true;
            }
            if (state.Cancellations.ContainsKey(cancellation))
                return new { error = OnlineError.None, searchId = id, status = SearchStatus.Cancelled };
            if (command.Action != "Start") return Error(OnlineError.NotFound);
            string[] players = [actor];
            if (!string.IsNullOrEmpty(partyId))
            {
                if (!state.Groups.TryGetValue(partyId, out var group) || group.Snapshot.Kind != RosterKind.Party ||
                    group.Snapshot.OwnerId != actor) return Error(OnlineError.Forbidden);
                if (group.Snapshot.Revision != revision) return Error(OnlineError.Conflict);
                players = group.Seen.Keys.ToArray();
            }
            if (command.TeamSize is < 1 or > 64 || players.Length > command.TeamSize ||
                Active.Any(t => t.Players.Intersect(players).Any())) return Error(OnlineError.Conflict);
            if (state.Searches.Count >= 4096) return Error(OnlineError.Unavailable);
            ticket = new(id, actor, players, string.IsNullOrEmpty(partyId) ? null : partyId, revision,
                command.GameMode, command.Map, command.BuildId, command.Region, command.TeamSize, state.Now);
            state.Searches.Add(id, ticket);
            foreach (var player in players) state.Notify(player, "Match", id, "Queued");
        }
        if (!ticket.Players.Contains(actor)) return Error(OnlineError.Forbidden);
        if (command.Action == "Start" && (ticket.PartyId != (string.IsNullOrEmpty(partyId) ? null : partyId) ||
            ticket.Revision != revision || ticket.Size != command.TeamSize || ticket.Build != command.BuildId ||
            ticket.Map != command.Map || ticket.Mode != command.GameMode || ticket.Region != command.Region))
            return Error(OnlineError.Conflict);
        if (command.Action == "Cancel")
        {
            if (actor != ticket.Leader) return Error(OnlineError.Forbidden);
            if (ticket.Status == SearchStatus.Playing) return Error(OnlineError.AlreadyStarted);
            if (ticket.Active) End(ticket, SearchStatus.Cancelled);
        }
        else if (command.Action is not ("Start" or "Current")) return Error(OnlineError.Conflict);
        Allocate();
        bool assigned = ticket.Status is SearchStatus.Assigned or SearchStatus.Playing;
        var destination = assigned ? state.Servers[ticket.Server] : null;
        return new { error = OnlineError.None, searchId = id, ticket.Status, ticket.Until,
            matchId = assigned ? ticket.MatchId : null, ticketId = ticket.Tickets.GetValueOrDefault(actor),
            serverHost = destination?.Host, serverPort = destination?.Port };
    }

    // FIFO within identical criteria. Never split a party to fill a slot.
    private void Allocate()
    {
        foreach (var queue in Active.Where(t => t.Status == SearchStatus.Queued).OrderBy(t => t.Created)
            .GroupBy(t => (t.Mode, t.Map, t.Build, t.Region, t.Size)))
        {
            var units = new List<Search>();
            int remaining = queue.Key.Size;
            foreach (var unit in queue)
            {
                if (unit.Players.Length > remaining) continue;
                units.Add(unit);
                remaining -= unit.Players.Length;
                if (remaining > 0) continue;
                var server = state.Servers.Values.Where(s => !s.Draining && s.Until > state.Now &&
                    s.BuildId == queue.Key.Build && (string.IsNullOrEmpty(queue.Key.Region) || queue.Key.Region == s.Region))
                    .Select(s => (Lease: s, Free: s.Capacity - Reserved(s.Id)))
                    .Where(s => s.Free >= queue.Key.Size).OrderByDescending(s => s.Free).FirstOrDefault().Lease;
                if (server == null) break;
                string match = Guid.NewGuid().ToString("N");
                foreach (var selected in units)
                {
                    selected.Server = server.Id;
                    selected.MatchId = match;
                    foreach (var player in selected.Players)
                        selected.Tickets.Add(player, Convert.ToHexString(RandomNumberGenerator.GetBytes(32)));
                    Transition(selected, SearchStatus.Assigned);
                }
                remaining = queue.Key.Size;
                units.Clear();
            }
        }
    }

    public object Server(string id, ServerCommand command)
    {
        var server = state.Servers.GetValueOrDefault(id);
        if (command.Action == "Register")
        {
            if (command.Port is < 1 or > 65535 || command.Capacity is < 1 or > 4096 ||
                string.IsNullOrWhiteSpace(command.Host) || Uri.CheckHostName(command.Host) == UriHostNameType.Unknown)
                return Error(OnlineError.Conflict);
            if (state.Servers.Values.Any(s => s.Id != id && s.Until > state.Now &&
                string.Equals(s.Host, command.Host, StringComparison.OrdinalIgnoreCase) && s.Port == command.Port))
                return Error(OnlineError.Conflict);
            if (Reserved(id) > 0 && (server.Host != command.Host || server.Port != command.Port ||
                server.BuildId != command.BuildId || command.Capacity < Reserved(id))) return Error(OnlineError.Conflict);
            server = new(id, command.Host, command.Port, command.Capacity, command.Region, command.BuildId, state.Now);
        }
        else if (server == null || server.Until <= state.Now) return Error(OnlineError.Expired);
        if (command.Action is "Register" or "Heartbeat" or "Drain")
        {
            state.Servers[id] = server with { Until = state.Now.AddSeconds(30), Draining = server.Draining || command.Action == "Drain" };
            state.Dirty = true;
            Allocate();
            return new { error = OnlineError.None, reserved = Reserved(id),
                assignments = Active.Where(t => t.Server == id).Select(t => new { t.MatchId, t.Players, t.Mode, t.Map, t.Status }).ToArray() };
        }
        var match = Active.Where(t => t.Server == id && t.MatchId == command.MatchId).ToArray();
        if (match.Length == 0) return Error(OnlineError.NotFound);
        if (command.Action == "Finish")
        {
            End(match[0], SearchStatus.Finished);
            Allocate();
            return Error(OnlineError.None);
        }
        if (command.Action != "Admit" || string.IsNullOrWhiteSpace(command.PlayerId) ||
            string.IsNullOrWhiteSpace(command.ConnectionId)) return Error(OnlineError.Conflict);
        var ticket = match.FirstOrDefault(t => t.Players.Contains(command.PlayerId));
        if (ticket == null || ticket.Tickets[command.PlayerId] != command.TicketId) return Error(OnlineError.Forbidden);
        var previous = ticket.Connections.GetValueOrDefault(command.PlayerId);
        ticket.Connections[command.PlayerId] = command.ConnectionId;
        state.Dirty = true;
        if (match[0].Status == SearchStatus.Assigned && match.All(t => t.Connections.Count == t.Players.Length))
            foreach (var unit in match) Transition(unit, SearchStatus.Playing);
        return new { error = OnlineError.None, previousConnection = previous, ticket.Status };
    }
}
