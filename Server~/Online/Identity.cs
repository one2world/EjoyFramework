using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace EjoyFramework.Online;

internal enum Role { Player, Server, Publisher }
internal record Identity(string Id, Role Role = Role.Player, string Session = null)
{
    public bool Server => Role == Role.Server;
}
internal record SessionCommand(string Action, string Device = null);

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
        Load(config["EJOY_ACCOUNTS"] ?? config["ARENA_ACCOUNTS"], Role.Player);
        Load(config["EJOY_SERVERS"], Role.Server);
        Load(config["EJOY_PUBLISHERS"], Role.Publisher);
        if (Players.Count == 0) throw new InvalidOperationException("Configure EJOY_ACCOUNTS.");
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
        if (m_Keys.TryGetValue(key, out var principal))
            return principal.Role != Role.Player || exchange || !RequireSession ? principal : null;
        if (state.Sessions.TryGetValue(key, out var login) && login.Until > state.Now &&
            m_Accounts.GetValueOrDefault(login.Player) == login.Account && login.Account != null)
            return new(login.Player, Session: key);
        return null;
    }

    private static void Revoke(OnlineState state, string session)
    {
        state.Sessions.Remove(session);
        state.Presence.Remove(session);
        state.Dirty = true;
    }

    public object Execute(OnlineState state, Identity user, SessionCommand command)
    {
        if (command.Action == "Login" && user.Session == null && command.Device is { Length: > 0 and <= 64 })
        {
            foreach (var (id, item) in state.Sessions)
                if (item.Until <= state.Now || (item.Player == user.Id && item.Device == command.Device))
                    Revoke(state, id);
            if (state.Sessions.Values.Count(s => s.Player == user.Id) >= 8) return new { error = "Full" };
            string token = Convert.ToHexString(RandomNumberGenerator.GetBytes(32));
            var until = state.Now.AddHours(12);
            state.Sessions.Add(OnlineState.Digest(token), new(user.Id, command.Device, until, m_Accounts[user.Id]));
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
            foreach (var (id, item) in state.Sessions)
                if (item.Player == user.Id) Revoke(state, id);
            state.Dirty = true;
            return new { error = "None" };
        }
        return new { error = "Forbidden" };
    }
}
