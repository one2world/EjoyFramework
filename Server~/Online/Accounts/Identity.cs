using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace EjoyFramework.Online;

internal enum Role { Player, Server, Publisher, Operator, Broker }
internal record Identity(string Id, Role Role = Role.Player, string Session = null)
{
    public bool Server => Role == Role.Server;
}
internal record SessionCommand(string Action, string Device = null);
internal record AccountCommand(string Action, string PlayerId = null, string Provider = null, string Subject = null, string Device = null);

/// <summary>Exchange a provisioned credential for a revocable per-device session.</summary>
internal sealed class IdentityProvider
{
    private readonly Dictionary<string, Identity> m_Keys = new();
    private readonly Dictionary<string, string> m_Accounts = new();
    public HashSet<string> Players { get; } = new();
    public bool RequireSession { get; }

    public IdentityProvider(IConfiguration config)
    {
        RequireSession = config.GetValue<bool>("EJOY_REQUIRE_SESSION");
        Load(config["EJOY_ACCOUNTS_FILE"] is string file ? File.ReadAllText(file) : config["EJOY_ACCOUNTS"] ?? config["ARENA_ACCOUNTS"], Role.Player);
        Load(config["EJOY_SERVERS"], Role.Server);
        Load(config["EJOY_PUBLISHERS"], Role.Publisher);
        Load(config["EJOY_BROKERS"], Role.Broker);
        Load(config["EJOY_OPERATORS"], Role.Operator);
        if (Players.Count == 0 && !m_Keys.Values.Any(x => x.Role == Role.Operator)) throw new InvalidOperationException("Configure EJOY_ACCOUNTS.");
    }

    private void Load(string json, Role role)
    {
        foreach (var (id, secret) in JsonSerializer.Deserialize<Dictionary<string, string>>(json ?? "{}"))
        {
            if (!Regex.IsMatch(id, @"\A[A-Za-z0-9_-]{1,64}\z") || secret == null ||
                secret.Length < 32 || secret.Any(char.IsWhiteSpace) ||
                !m_Keys.TryAdd(OnlineState.Digest(secret), new(id, role)))
                throw new InvalidOperationException("Invalid or duplicate service credential.");
            if (role == Role.Player) { Players.Add(id); m_Accounts.Add(id, OnlineState.Digest(secret)); }
        }
    }

    public Identity Authenticate(OnlineState state, string key, bool exchange)
    {
        if (state.Credentials.TryGetValue(key, out string player) && !state.Suspended.ContainsKey(player))
            return exchange || !RequireSession ? new(player) : null;
        if (m_Keys.TryGetValue(key, out var principal) && (principal.Role != Role.Player || !state.Suspended.ContainsKey(principal.Id)))
            return principal.Role != Role.Player || exchange || !RequireSession ? principal : null;
        if (state.Sessions.TryGetValue(key, out var login) && login.Until > state.Now &&
            !state.Suspended.ContainsKey(login.Player) && Account(state, login.Player) == login.Account && login.Account != null)
            return new(login.Player, Session: key);
        return null;
    }

    private string Account(OnlineState state, string player) =>
        m_Accounts.GetValueOrDefault(player) ?? state.Accounts.GetValueOrDefault(player);

    public object Manage(OnlineState state, string actor, AccountCommand command)
    {
        var player = command.PlayerId;
        if (command.Action == "SignInBound")
        {
            if (string.IsNullOrWhiteSpace(command.Provider) || string.IsNullOrWhiteSpace(command.Subject))
                return new { error = "Conflict" };
            string key = OnlineState.Digest(JsonSerializer.Serialize(new { command.Provider, command.Subject }));
            if (!state.Bindings.TryGetValue(key, out string bound) || state.Suspended.ContainsKey(bound)
                || Account(state, bound) == null) return new { error = "Forbidden" };
            state.Audit(actor, command.Action, bound);
            return Execute(state, new(bound), new("Login", command.Device));
        }
        if (command.Action == "Provision")
        {
            player = Guid.NewGuid().ToString("N");
            if (state.Known(Players, player)) return new { error = "Conflict" };
        }
        else if (!state.Known(Players, player)) return new { error = "NotFound" };
        if (command.Action == "Bind")
        {
            if (string.IsNullOrWhiteSpace(command.Provider) || string.IsNullOrWhiteSpace(command.Subject))
                return new { error = "Conflict" };
            string index = OnlineState.Digest(JsonSerializer.Serialize(new { command.Provider, command.Subject }));
            if (state.Bindings.TryGetValue(index, out string owner) && player != owner) return new { error = "Conflict" };
            state.Bindings[index] = player;
        }
        else if (command.Action == "Suspend") state.Suspended[player] = true;
        else if (command.Action == "Restore") state.Suspended.Remove(player);
        else if (command.Action != "Provision" && (command.Action != "Rotate" || Players.Contains(player)))
            return new { error = "Forbidden" };

        if (command.Action is "Rotate" or "Suspend")
            foreach (var (id, login) in state.Sessions.Indexed(player))
                if (login.Player == player) Revoke(state, id);
        state.Audit(actor, command.Action, player);
        if (command.Action is "Provision" or "Rotate")
        {
            if (state.Accounts.TryGetValue(player, out string prior)) state.Credentials.Remove(prior);
            string secret = Convert.ToHexString(RandomNumberGenerator.GetBytes(32));
            state.Accounts[player] = OnlineState.Digest(secret);
            state.Credentials[state.Accounts[player]] = player;
            return new { error = "None", playerId = player, credential = secret };
        }
        return new { error = "None", playerId = player };
    }

    private static void Revoke(OnlineState state, string session)
    {
        state.Sessions.Remove(session);
        state.Presence.Remove(session);
        state.Dirty = true;
    }

    public object Execute(OnlineState state, Identity user, SessionCommand command)
    {
        if (command.Action == "Devices")
            return new { error = "None", devices = state.Sessions.Indexed(user.Id).Select(x => x.Value).Where(s => s.Player == user.Id && s.Until > state.Now)
                .Select(s => new { s.Device, s.Until }).ToArray() };
        if (command.Action == "RevokeDevice" && !string.IsNullOrEmpty(command.Device))
        {
            foreach (var (key, session) in state.Sessions.Indexed(user.Id))
                if (session.Player == user.Id && session.Device == command.Device) Revoke(state, key);
            return new { error = "None" };
        }
        if (command.Action == "Renew" && user.Session != null)
        {
            command = new("Login", state.Sessions[user.Session].Device);
            user = new(user.Id);
        }
        if (command.Action == "Login" && user.Session == null && command.Device is { Length: > 0 and <= 64 })
        {
            foreach (var (id, item) in state.Sessions.Indexed(user.Id))
                if (item.Until <= state.Now || (item.Player == user.Id && item.Device == command.Device))
                    Revoke(state, id);
            if (state.Sessions.Indexed(user.Id).Select(x => x.Value).Count(s => s.Player == user.Id) >= 8) return new { error = "Full" };
            string token = Convert.ToHexString(RandomNumberGenerator.GetBytes(32));
            var until = state.Now.AddHours(12);
            state.Sessions.Add(OnlineState.Digest(token), new(user.Id, command.Device, until, Account(state, user.Id)));
            state.Dirty = true;
            return new { error = "None", playerId = user.Id, token, until };
        }
        if (command.Action == "Logout" && user.Session != null)
        {
            Revoke(state, user.Session);
            state.Dirty = true;
            return new { error = "None" };
        }
        if (command.Action == "LogoutAll")
        {
            foreach (var (id, item) in state.Sessions.Indexed(user.Id))
                if (item.Player == user.Id) Revoke(state, id);
            state.Dirty = true;
            return new { error = "None" };
        }
        return new { error = "Forbidden" };
    }
}

internal sealed partial class OnlineState
{
    public RecordMap<string> Credentials { get; init; } = new();
    public RecordMap<string> Bindings { get; init; } = new();
    public RecordMap<bool> Suspended { get; init; } = new();
    public RecordMap<AuditEntry> AuditLog { get; init; } = new();
    public bool Known(HashSet<string> players, string player) =>
        !string.IsNullOrEmpty(player) && (players.Contains(player) || Accounts.ContainsKey(player));
    public void Audit(string actor, string operation, string target)
    {
        AuditLog.Add(Guid.NewGuid().ToString("N"), new(actor, operation, target, Now));
        Dirty = true;
    }
    public RecordMap<string> Accounts { get; init; } = new();
}

internal record AuditEntry(string Actor, string Action, string Target, DateTimeOffset At);

internal sealed partial class OnlineState
{
    public object Inspect(LiveCommand command)
    {
        int offset = Math.Max(0, command.Offset);
        int limit = Math.Clamp(command.Limit, 1, 100);
        switch (command.Action)
        {
            case "Audit":
                return new { error = "None", items = AuditLog.Values.OrderByDescending(e => e.At).Skip(offset).Take(limit).ToArray() };
            case "Ledger" when !string.IsNullOrWhiteSpace(command.Target):
                return new { error = "None", items = Ledger.Where(e => e.Key.StartsWith(command.Target + "/", StringComparison.Ordinal))
                    .OrderByDescending(e => e.Value.Revision).Skip(offset).Take(limit).Select(e => e.Value).ToArray() };
            case "Servers":
                return new { error = "None", items = Servers.Values.OrderBy(s => s.Id).Skip(offset).Take(limit).ToArray() };
            case "Releases" when !string.IsNullOrWhiteSpace(command.Key):
                return new { error = "None", items = (Releases.GetValueOrDefault(command.Key) ?? []).OrderByDescending(e => e.Version)
                    .Skip(offset).Take(limit).ToArray() };
            default: return new { error = "Conflict" };
        }
    }
}
