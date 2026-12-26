using System.Security.Cryptography;
using System.Net;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.Online;

internal record ServerCommand(string Action, string Host = null, int Port = 0, int Capacity = 0,
    string Region = "", string BuildId = "", string MatchId = null, string TicketId = null, string PlayerId = null,
    string ConnectionId = null, string InstanceId = null, long Generation = 0, long Tick = 0, string Payload = null,
    string Destination = null, long Epoch = 0, long BaseTick = 0, string Encoding = null,
    string Protocol = null, string Content = null, string Role = null, string SpectatorTicketId = null,
    int SpectatorCapacity = 0);
internal record ServerLease(string Id, string Host, int Port, int Capacity, string Region, string BuildId,
    DateTimeOffset Until, bool Draining = false, string InstanceId = null, int SpectatorCapacity = 0);
internal record MatchCommand(string Action = "Start", string SearchId = null, string PartyId = null,
    long PartyRevision = -1, string GameMode = "", string Map = "", string BuildId = "", string Region = "",
    int TeamSize = 1, Dictionary<string, string> GroupAttributes = null, bool RequireAcceptance = false, string FallbackRegion = null,
    bool Lan = false, string PlayerId = null, string TicketId = null, string ConnectionId = null, long Generation = 0, string RoomId = null, long RoomRevision = -1);
internal enum SearchStatus { Queued, Confirming, Assigned, Playing, Cancelled, Expired, Finished }
internal record Search(string Id, string Leader, string[] Players, string PartyId, long Revision, string Mode,
    string Map, string Build, string Region, int Size, DateTimeOffset Created)
{
    public string RoomId { get; init; }
    public string[] Spectators { get; set; } = [];
    public IEnumerable<string> Members() => Spectators.Length == 0 ? Players : Players.Concat(Spectators);
    public bool Includes(string player) => Players.Contains(player) || Spectators.Contains(player);
    public SearchStatus Status { get; set; }
    public string MatchId { get; set; }
    public string Server { get; set; }
    public DateTimeOffset Until { get; set; } = Created.AddMinutes(2);
    public Dictionary<string, string> Tickets { get; init; } = new();
    public Dictionary<string, string> Connections { get; init; } = new();
    public Dictionary<string, long> Generations { get; init; } = new();
    public HashSet<string> Accepted { get; init; } = new();
    public long Epoch { get; set; }
    public bool Recovering { get; set; }
    public bool Lan { get; init; }
    public bool RequireAcceptance { get; init; }
    public string FallbackRegion { get; init; }
    public bool Active => Status is SearchStatus.Confirming or SearchStatus.Queued or SearchStatus.Assigned or SearchStatus.Playing;
}

internal sealed partial class OnlineState
{
    public RecordMap<DateTimeOffset> Cancellations { get; init; } = new();
    public RecordMap<ServerLease> Servers { get; init; } = new();
    public RecordMap<bool> RetiredInstances { get; init; } = new();
    public RecordMap<Search> Searches { get; init; } = new();
    public bool IsPlaying(string player) => Searches.Indexed("player/" + player).Select(x => x.Value).Any(s => s.Status == SearchStatus.Playing && s.Includes(player));
}

internal sealed partial class MatchService(OnlineState state)
{
    private IEnumerable<Search> Tickets(string key) => state.Searches.Indexed(key).Select(x => x.Value);
    private IEnumerable<Search> Active => Tickets("active");
    private int Reserved(string server) => Tickets("server/" + server).Sum(t => t.Players.Length);
    private int ReservedSpectators(string server) => Tickets("server/" + server).Sum(t => t.Spectators.Length);
    private static object Error(OnlineError error) => new { error };

    private bool Valid(Search ticket) => (ticket.RoomId ?? ticket.PartyId) is not string id ||
        (state.Groups.TryGetValue(id, out var group) && group.Snapshot.Revision == ticket.Revision);

    private void Transition(Search ticket, SearchStatus status)
    {
        if (ticket.Status == SearchStatus.Playing)
        {
            // Battle heartbeats belong to the game server. Allow a full lobby reconnect window after play.
            foreach (var player in ticket.Members())
                foreach (var (_, group) in state.Groups.Indexed(player))
                    if (group.Seen.ContainsKey(player)) group.Seen[player] = state.Now;
        }
        ticket.Status = status;
        ticket.Until = state.Now.AddSeconds(status switch
        {
            SearchStatus.Confirming => 15,
            SearchStatus.Assigned => 45,
            SearchStatus.Playing => 14400,
            _ => 600
        });
        if (!ticket.Active)
        {
            if (ticket.Lan) state.Servers.Remove(ticket.Server);
            if (ticket.MatchId != null) state.Checkpoints.Remove(ticket.MatchId);
            ticket.Tickets.Clear();
            ticket.Connections.Clear();
            ticket.Generations.Clear();
        }
        foreach (var player in ticket.Members()) state.Notify(player, "Match", ticket.Id, status.ToString());
    }

    public void Invalidate(Search ticket) => End(ticket, SearchStatus.Cancelled);

    private void End(Search ticket, SearchStatus status)
    {
        if (ticket.MatchId == null) { Transition(ticket, status); return; }
        foreach (var unit in Tickets("match/" + ticket.MatchId).ToArray())
            Transition(unit, status);
    }

    public void Sweep(string key = "active")
    {
        if (!state.Persistent)
        {
            foreach (var (id, until) in state.Cancellations)
                if (until <= state.Now) { state.Cancellations.Remove(id); state.Dirty = true; }
        }
        var tickets = state.Persistent ? Tickets(key) : state.Searches.Values;
        foreach (var ticket in tickets.ToArray())
        {
            if (!ticket.Active)
            {
                if (!state.Persistent && ticket.Until <= state.Now) { state.Searches.Remove(ticket.Id); state.Dirty = true; }
                continue;
            }
            if (ticket.Until <= state.Now) End(ticket, SearchStatus.Expired);
            else if (ticket.Server != null && (!state.Servers.TryGetValue(ticket.Server, out var server) || server.Until <= state.Now))
            {
                if (ticket.Status != SearchStatus.Playing || !Migrate(ticket, null)) End(ticket, SearchStatus.Expired);
            }
            else if (ticket.Status != SearchStatus.Playing && !Valid(ticket) &&
                (ticket.MatchId == null || !state.Checkpoints.ContainsKey(ticket.MatchId))) End(ticket, SearchStatus.Cancelled);
        }
    }

    public object Player(string actor, MatchCommand command, string lanAddress)
    {
        if (command.Action == "Regions")
            return new { error = OnlineError.None, regions = state.Servers.Values
                .Where(s => !s.Draining && s.Until > state.Now && s.BuildId == command.BuildId)
                .GroupBy(s => s.Region).OrderBy(g => g.Key, StringComparer.Ordinal)
                .Select(g => new { id = g.Key, available = g.Sum(s => s.Capacity - Reserved(s.Id)) }).ToArray() };
        var attributes = command.GroupAttributes;
        string requested = command.SearchId ?? attributes?.GetValueOrDefault("searchId");
        string fallback = attributes?.GetValueOrDefault("fallbackRegion") ?? command.FallbackRegion;
        command = command with { Lan = command.Lan || attributes?.GetValueOrDefault("hosting") == "Lan",
            Region = attributes?.GetValueOrDefault("region") ?? command.Region,
            FallbackRegion = string.IsNullOrEmpty(fallback) ? null : fallback };
        string partyId = command.PartyId ?? attributes?.GetValueOrDefault("partyId");
        long revision = command.PartyRevision;
        if (revision < 0 && long.TryParse(attributes?.GetValueOrDefault("partyRevision"), out long parsed)) revision = parsed;
        string roomId = command.RoomId ?? attributes?.GetValueOrDefault("roomId");
        if (string.IsNullOrEmpty(roomId)) roomId = null;
        if (roomId != null)
        {
            if (!string.IsNullOrEmpty(partyId) || command.Lan) return Error(OnlineError.Conflict);
            revision = command.RoomRevision;
            if (revision < 0 && long.TryParse(attributes?.GetValueOrDefault("roomRevision"), out parsed)) revision = parsed;
        }
        if (command.Action == "Current" && string.IsNullOrEmpty(requested))
            requested = Tickets("player/" + actor).FirstOrDefault()?.Id;
        if (!Guid.TryParse(requested, out var guid) || guid == Guid.Empty) return Error(OnlineError.NotFound);
        string id = guid.ToString("N");
        if (!state.Searches.TryGetValue(id, out var ticket))
        {
            // A cancel may reach the host before the original POST. Scope tombstones to the initiator.
            string cancellation = actor + "/" + id;
            if (command.Action == "Cancel" && !state.Cancellations.ContainsKey(cancellation))
            {
                if (!state.Persistent && state.Cancellations.Count >= 4096) return Error(OnlineError.Unavailable);
                state.Cancellations[cancellation] = state.Now.AddMinutes(10);
                state.Dirty = true;
            }
            if (state.Cancellations.GetValueOrDefault(cancellation) > state.Now)
                return new { error = OnlineError.None, searchId = id, status = SearchStatus.Cancelled };
            if (command.Action != "Start") return Error(OnlineError.NotFound);
            string[] players = [actor];
            string[] spectators = [];
            if (roomId != null)
            {
                if (!state.Groups.TryGetValue(roomId, out var room) || room.Snapshot.Kind != RosterKind.Room ||
                    room.Snapshot.OwnerId != actor) return Error(OnlineError.Forbidden);
                if (room.Snapshot.Revision != revision) return Error(OnlineError.Conflict);
                players = room.Snapshot.Slots.Where(s => !s.IsEmpty).Select(s => s.PlayerId).ToArray();
                spectators = room.Snapshot.SpectatorSlots.Where(s => !s.IsEmpty).Select(s => s.PlayerId).ToArray();
                command = command with { TeamSize = players.Length };
            }
            else if (!string.IsNullOrEmpty(partyId))
            {
                if (!state.Groups.TryGetValue(partyId, out var group) || group.Snapshot.Kind != RosterKind.Party ||
                    group.Snapshot.OwnerId != actor) return Error(OnlineError.Forbidden);
                if (group.Snapshot.Revision != revision) return Error(OnlineError.Conflict);
                players = group.Seen.Keys.ToArray();
            }
            if (command.TeamSize is < 1 or > 64 || players.Length > command.TeamSize ||
                players.Concat(spectators).Any(player => Tickets("player/" + player).Any())) return Error(OnlineError.Conflict);
            if (!state.Persistent && Active.Count() >= 4096) return Error(OnlineError.Unavailable);
            if (command.Lan && (string.IsNullOrEmpty(partyId) || command.TeamSize != players.Length ||
                !IPEndPoint.TryParse(lanAddress ?? "", out var endpoint) || endpoint.Port == 0 ||
                state.Servers.Values.Any(s => s.Host == endpoint.Address.ToString() && s.Port == endpoint.Port && s.Until > state.Now)))
                return Error(OnlineError.Forbidden);
            ticket = new(id, actor, players, string.IsNullOrEmpty(partyId) ? null : partyId, revision,
                command.GameMode, command.Map, command.BuildId, command.Region, command.TeamSize, state.Now) { RoomId = roomId, Spectators = spectators, Lan = command.Lan, RequireAcceptance = command.RequireAcceptance, FallbackRegion = command.FallbackRegion };
            state.Searches.Add(id, ticket);
            foreach (var player in ticket.Members()) state.Notify(player, "Match", id, "Queued");
            if (ticket.Lan)
            {
                var address = IPEndPoint.Parse(lanAddress);
                var host = new ServerLease("lan:" + id, address.Address.ToString(), address.Port, players.Length,
                    ticket.Region, ticket.Build, state.Now.AddSeconds(30), Draining: true, InstanceId: id);
                state.Servers.Add(host.Id, host);
                Assign(ticket, host, Guid.NewGuid().ToString("N"));
            }
        }
        if (!ticket.Includes(actor)) return Error(OnlineError.Forbidden);
        bool spectating = ticket.Spectators.Contains(actor);
        if (spectating && command.Action != "Current") return Error(OnlineError.Forbidden);
        if (command.Action is "LanHeartbeat" or "LanAdmit" or "LanFinish")
        {
            if (!ticket.Lan || !ticket.Active || ticket.Leader != actor) return Error(OnlineError.Forbidden);
            return Server(ticket.Server, new ServerCommand(command.Action[3..], MatchId: ticket.MatchId,
                PlayerId: command.PlayerId, TicketId: command.TicketId, ConnectionId: command.ConnectionId,
                InstanceId: id, Generation: command.Generation));
        }
        if (command.Action == "Start" && (ticket.Lan != command.Lan || ticket.PartyId != (string.IsNullOrEmpty(partyId) ? null : partyId) ||
            ticket.Revision != revision || ticket.FallbackRegion != command.FallbackRegion || ticket.RequireAcceptance != command.RequireAcceptance || ticket.RoomId != roomId || (roomId == null && ticket.Size != command.TeamSize) || ticket.Build != command.BuildId ||
            ticket.Map != command.Map || ticket.Mode != command.GameMode || ticket.Region != command.Region))
            return Error(OnlineError.Conflict);
        if (command.Action is "Accept" or "Decline")
        {
            if (ticket.Status == SearchStatus.Confirming)
            {
                if (command.Action == "Decline") End(ticket, SearchStatus.Cancelled);
                else
                {
                    state.Dirty |= ticket.Accepted.Add(actor);
                    var batch = Tickets("match/" + ticket.MatchId).ToArray();
                    if (batch.All(t => t.Players.All(t.Accepted.Contains)))
                        foreach (var unit in batch) Transition(unit, SearchStatus.Assigned);
                }
            }
            else if (command.Action == "Decline" || !ticket.Accepted.Contains(actor)) return Error(OnlineError.Conflict);
        }
        else if (command.Action == "Cancel")
        {
            if (actor != ticket.Leader) return Error(OnlineError.Forbidden);
            if (ticket.Status == SearchStatus.Playing) return Error(OnlineError.AlreadyStarted);
            if (ticket.Active) End(ticket, SearchStatus.Cancelled);
        }
        else if (command.Action is not ("Start" or "Current")) return Error(OnlineError.Conflict);
        if (ticket.Status == SearchStatus.Queued || command.Action == "Cancel") Allocate();
        bool assigned = ticket.Status is SearchStatus.Assigned or SearchStatus.Playing;
        var destination = assigned ? state.Servers[ticket.Server] : null;
        return new { error = OnlineError.None, searchId = id, ticket.Status, ticket.Until, ticket.Epoch, ticket.Recovering,
            matchId = assigned ? ticket.MatchId : null, role = spectating ? RoomMemberRole.Spectator : RoomMemberRole.Player,
            ticketId = assigned && !spectating ? ticket.Tickets.GetValueOrDefault(actor) : null,
            spectatorTicketId = assigned && spectating ? ticket.Tickets.GetValueOrDefault(actor) : null,
            serverHost = destination?.Host, serverPort = destination?.Port };
    }

    // FIFO within identical criteria. Never split a party to fill a slot.
    private void Allocate()
    {
        if (state.Persistent) Sweep("queued");
        foreach (var queue in Tickets("queued").OrderBy(t => t.Created)
            .GroupBy(t => (t.Mode, t.Map, t.Build, t.Region, t.Size, t.RequireAcceptance, t.FallbackRegion, t.RoomId)))
        {
            var units = new List<Search>();
            int remaining = queue.Key.Size;
            foreach (var unit in queue)
            {
                if (unit.Players.Length > remaining) continue;
                units.Add(unit);
                remaining -= unit.Players.Length;
                if (remaining > 0) continue;
                var server = SelectServer(unit, queue.Key.Size);
                if (server == null) break;
                string match = Guid.NewGuid().ToString("N");
                foreach (var selected in units) Assign(selected, server, match);
                remaining = queue.Key.Size;
                units.Clear();
            }
        }
    }

    private void Assign(Search selected, ServerLease server, string match)
    {
        selected.Server = server.Id;
        selected.MatchId = match;
        foreach (var player in selected.Members())
            selected.Tickets.Add(player, Convert.ToHexString(RandomNumberGenerator.GetBytes(32)));
        Transition(selected, selected.RequireAcceptance ? SearchStatus.Confirming : SearchStatus.Assigned);
    }

    public object Server(string id, ServerCommand command)
    {
        var server = state.Servers.GetValueOrDefault(id);
        if ((server != null && server.Until > state.Now && command.InstanceId != server.InstanceId) ||
            (command.Action != "Register" && server?.InstanceId != command.InstanceId))
            return Error(OnlineError.Expired);
        if (command.Action == "Register" && !string.IsNullOrEmpty(command.InstanceId))
        {
            string leaseId = id + "/" + command.InstanceId;
            if (state.RetiredInstances.ContainsKey(leaseId)) return Error(OnlineError.Expired);
            if (server?.InstanceId != null && server.Until <= state.Now)
            {
                if (server.InstanceId == command.InstanceId) return Error(OnlineError.Expired);
                state.RetiredInstances[id + "/" + server.InstanceId] = true;
            }
        }
        if (command.Action == "Register")
        {
            if (command.Port is < 1 or > 65535 || command.Capacity is < 1 or > 4096 || command.SpectatorCapacity is < 0 or > 4096 ||
                string.IsNullOrWhiteSpace(command.Host) || Uri.CheckHostName(command.Host) == UriHostNameType.Unknown)
                return Error(OnlineError.Conflict);
            if (state.Servers.Values.Any(s => s.Id != id && s.Until > state.Now &&
                string.Equals(s.Host, command.Host, StringComparison.OrdinalIgnoreCase) && s.Port == command.Port))
                return Error(OnlineError.Conflict);
            if (Reserved(id) > 0 && (server.Host != command.Host || server.Port != command.Port ||
                server.BuildId != command.BuildId || command.Capacity < Reserved(id) ||
                command.SpectatorCapacity < ReservedSpectators(id))) return Error(OnlineError.Conflict);
            server = new(id, command.Host, command.Port, command.Capacity, command.Region, command.BuildId, state.Now,
                InstanceId: command.InstanceId, SpectatorCapacity: command.SpectatorCapacity);
        }
        else if (server == null || server.Until <= state.Now) return Error(OnlineError.Expired);
        if (command.Action is "Register" or "Heartbeat" or "Drain")
        {
            state.Servers[id] = server with { Until = state.Now.AddSeconds(30), Draining = server.Draining || command.Action == "Drain" };
            state.Dirty = true;
            Allocate();
            return new { error = OnlineError.None, reserved = Reserved(id), spectatorReserved = ReservedSpectators(id),
                assignments = Tickets("server/" + id).Select(t => new { t.MatchId, t.RoomId, t.Players, t.Spectators, t.Mode, t.Map, t.Status, t.Epoch, t.Recovering }).ToArray() };
        }
        var match = Tickets("server/" + id).Where(t => t.MatchId == command.MatchId).ToArray();
        if (match.Length == 0) return Error(OnlineError.NotFound);
        if (command.Action == "Restore") return Recovery(match[0], command);
        if (command.Epoch != match[0].Epoch) return Error(OnlineError.Conflict);
        if (command.Action == "RestoreComplete")
        {
            if (match[0].Epoch == 0 || state.Checkpoints.GetValueOrDefault(command.MatchId)?.Tick != command.Tick)
                return Error(OnlineError.Conflict);
            foreach (var unit in match) unit.Recovering = false;
            state.Dirty = true;
            return Error(OnlineError.None);
        }
        if (match[0].Recovering) return Error(OnlineError.Conflict);
        if (command.Action is "Checkpoint" or "Migrate")
            return Recovery(match[0], command);
        if (command.Action == "Finish")
        {
            End(match[0], SearchStatus.Finished);
            Allocate();
            return Error(OnlineError.None);
        }
        if (match[0].Status == SearchStatus.Confirming) return Error(OnlineError.Forbidden);
        if (command.Action is not ("Admit" or "AuthorizeInput") || string.IsNullOrWhiteSpace(command.PlayerId) ||
            string.IsNullOrWhiteSpace(command.ConnectionId)) return Error(OnlineError.Conflict);
        var ticket = match.FirstOrDefault(t => t.Includes(command.PlayerId));
        if (ticket == null || state.Suspended.ContainsKey(command.PlayerId)) return Error(OnlineError.Forbidden);
        bool spectator = ticket.Spectators.Contains(command.PlayerId);
        if (spectator ? command.Role != "Spectator" || !string.IsNullOrEmpty(command.TicketId) :
            command.Role is not (null or "" or "Player") || !string.IsNullOrEmpty(command.SpectatorTicketId))
            return Error(OnlineError.Forbidden);
        if (ticket.Tickets[command.PlayerId] != (spectator ? command.SpectatorTicketId : command.TicketId))
            return Error(OnlineError.Forbidden);
        var previous = ticket.Connections.GetValueOrDefault(command.PlayerId);
        if (command.Action == "AuthorizeInput")
            return Error(!spectator && ticket.Status == SearchStatus.Playing && previous == command.ConnectionId &&
                (server.InstanceId == null || ticket.Generations.GetValueOrDefault(command.PlayerId) == command.Generation)
                ? OnlineError.None : OnlineError.Forbidden);
        if (server.InstanceId != null)
        {
            long last = ticket.Generations.GetValueOrDefault(command.PlayerId);
            if (command.Generation <= 0 || command.Generation < last ||
                (command.Generation == last && previous != command.ConnectionId))
                return Error(OnlineError.Conflict);
            ticket.Generations[command.PlayerId] = command.Generation;
        }
        ticket.Connections[command.PlayerId] = command.ConnectionId;
        state.Dirty = true;
        if (match[0].Status == SearchStatus.Assigned && match.All(t => t.Players.All(t.Connections.ContainsKey)))
            foreach (var unit in match) Transition(unit, SearchStatus.Playing);
        return new { error = OnlineError.None, previousConnection = previous, ticket.Status,
            role = spectator ? RoomMemberRole.Spectator : RoomMemberRole.Player, canSubmitInput = !spectator };
    }
}
