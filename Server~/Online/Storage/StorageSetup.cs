using System.Text.Json;
using Microsoft.Data.Sqlite;

namespace EjoyFramework.Online;

internal static class StorageSetup
{
    public static async Task<SqlDatabase> Open(IConfiguration config, string folder)
    {
        string provider = config["EJOY_STORAGE"] ?? "json";
        if (config.GetValue<bool>("EJOY_PRODUCTION") && (provider == "json" || !config.GetValue<bool>("EJOY_REQUIRE_SESSION")
            || string.IsNullOrWhiteSpace(config["EJOY_SCOPE"])))
            throw new InvalidOperationException("Production requires SQL, EJOY_SCOPE and EJOY_REQUIRE_SESSION.");
        if (config.GetValue<bool>("EJOY_PRODUCTION") &&
            (!System.Text.RegularExpressions.Regex.IsMatch(config["EJOY_SCOPE"], @"\A[a-zA-Z0-9_.-]{1,96}\z") ||
             config.GetSection("LanHosts").GetChildren().Any()))
            throw new InvalidOperationException("Invalid production scope or LAN host override.");
        if (provider == "json") return null;
        string connection = provider == "sqlite"
            ? new SqliteConnectionStringBuilder { DataSource = Path.Combine(folder, "online.db") }.ToString()
            : config["EJOY_DATABASE"] ?? throw new InvalidOperationException("Missing EJOY_DATABASE.");
        if (provider == "sqlite")
        {
            await using var local = new SqliteConnection(connection);
            await local.OpenAsync();
            using var journal = local.CreateCommand();
            journal.CommandText = "PRAGMA journal_mode=WAL";
            await journal.ExecuteScalarAsync();
        }
        var db = new SqlDatabase(provider, connection, config["EJOY_SCOPE"] ?? "default");
        await db.ExecuteAsync(tx => { tx.Migrate(); return true; }, default);
        return db;
    }

    private static void Validate(OnlineState state)
    {
        foreach (var pair in state.Relations)
            if (pair.Value.Any(peer => !state.Contacts(peer).Contains(pair.Key))) throw new InvalidDataException("Asymmetric friendship.");
        foreach (var (player, key) in state.Accounts)
            if (state.Credentials.GetValueOrDefault(key) != player) throw new InvalidDataException("Account index mismatch.");
        foreach (var (id, group) in state.Groups)
            if (group.Snapshot.Id != id || !group.Seen.ContainsKey(group.Snapshot.OwnerId))
                throw new InvalidDataException("Invalid roster owner.");
        var playing = new HashSet<string>();
        foreach (var ticket in state.Searches.Values.Where(t => t.Active))
        {
            if (ticket.Members().Any(player => !playing.Add(player))) throw new InvalidDataException("Duplicate reservation.");
            if (ticket.Server != null && !state.Servers.ContainsKey(ticket.Server)) throw new InvalidDataException("Missing server.");
            if (ticket.Recovering && !state.Checkpoints.ContainsKey(ticket.MatchId)) throw new InvalidDataException("Missing checkpoint.");
        }
        foreach (var (id, envelope) in state.Outbox)
            if (envelope.Event.Sequence > state.Sequence || id != envelope.Event.Sequence.ToString())
                throw new InvalidDataException("Invalid outbox cursor.");
        foreach (var assets in state.Holdings.Values)
            if (assets.Items.Values.Any(x => x < 0) || assets.Balances.Values.Any(x => x < 0))
                throw new InvalidDataException("Invalid balance.");
    }

    public static async Task Maintain(SqlDatabase database, string action, string folder)
    {
        if (database == null) throw new InvalidOperationException("Select SQL storage.");
        if (action == "archive")
        {
            // Archive a stable snapshot first. A crash may leave an extra archive but cannot lose audit records.
            var cutoff = DateTimeOffset.UtcNow.AddDays(-90);
            var rows = await database.ExecuteAsync(tx => tx.Run(s => s.AuditLog.Where(x => x.Value.At < cutoff)
                .OrderBy(x => x.Value.At).Take(10000).ToDictionary(), TimeProvider.System, out _), default);
            if (rows.Count == 0) return;
            string path = Path.Combine(folder, $"audit-{Guid.NewGuid():N}.json");
            await using (var output = new FileStream(path + ".tmp", FileMode.CreateNew, FileAccess.Write))
            {
                await JsonSerializer.SerializeAsync(output, rows, StateStore.Json);
                output.Flush(true);
            }
            File.Move(path + ".tmp", path);
            await database.ExecuteAsync(tx => tx.Run(s =>
            {
                foreach (var (id, row) in rows)
                    if (s.AuditLog.GetValueOrDefault(id) == row) s.Dirty |= s.AuditLog.Remove(id);
                return true;
            }, TimeProvider.System, out _), default);
        }
        else if (action == "import")
        {
            var state = JsonSerializer.Deserialize<OnlineState>(await File.ReadAllBytesAsync(Path.Combine(folder, "online.json")), StateStore.Json);
            Validate(state);
            await database.ExecuteAsync(tx => { tx.Import(state); return true; }, default);
        }
        else if (action is "export" or "verify")
        {
            var bytes = await database.ExecuteAsync(tx => tx.Run(s => JsonSerializer.SerializeToUtf8Bytes(s, StateStore.Json),
                TimeProvider.System, out _), default);
            var state = JsonSerializer.Deserialize<OnlineState>(bytes, StateStore.Json);
            Validate(state);
            if (action == "export")
            {
                await using var stream = new FileStream(Path.Combine(folder,"online.export.json"), FileMode.CreateNew, FileAccess.Write);
                await stream.WriteAsync(bytes);
            }
        }
        Console.WriteLine($"{action} completed");
    }
}
