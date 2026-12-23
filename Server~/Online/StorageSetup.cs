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
        if (provider == "json") return null;
        string connection = provider == "sqlite"
            ? new SqliteConnectionStringBuilder { DataSource = Path.Combine(folder, "online.db") }.ToString()
            : config["EJOY_DATABASE"] ?? throw new InvalidOperationException("Missing EJOY_DATABASE.");
        var db = new SqlDatabase(provider, connection, config["EJOY_SCOPE"] ?? "default");
        await db.ExecuteAsync(tx => { tx.Migrate(); return true; }, default);
        return db;
    }

    public static async Task Maintain(SqlDatabase database, string action, string folder)
    {
        if (database == null) throw new InvalidOperationException("Select SQL storage.");
        if (action == "import")
        {
            var state = JsonSerializer.Deserialize<OnlineState>(await File.ReadAllBytesAsync(Path.Combine(folder, "online.json")), StateStore.Json);
            await database.ExecuteAsync(tx => { tx.Import(state); return true; }, default);
        }
        else if (action is "export" or "verify")
        {
            var bytes = await database.ExecuteAsync(tx => tx.Run(s => JsonSerializer.SerializeToUtf8Bytes(s, StateStore.Json),
                TimeProvider.System, out _), default);
            var state = JsonSerializer.Deserialize<OnlineState>(bytes, StateStore.Json);
            foreach (var pair in state.Relations)
                if (pair.Value.Any(peer => !state.Contacts(peer).Contains(pair.Key))) throw new InvalidDataException("Asymmetric friendship.");
            if (action == "export")
            {
                await using var stream = new FileStream(Path.Combine(folder,"online.export.json"), FileMode.CreateNew, FileAccess.Write);
                await stream.WriteAsync(bytes);
            }
        }
        Console.WriteLine($"{action} completed");
    }
}
