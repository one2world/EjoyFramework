using System.Data.Common;
using System.Text.Json;
using Microsoft.Data.Sqlite;
using Npgsql;

namespace EjoyFramework.Online;

/// <summary>Serialize state transitions per game and environment, not across unrelated deployments.</summary>
internal sealed class SqlTransactionStore(DbConnection connection, DbTransaction transaction, string scope)
{
    private static readonly System.Reflection.PropertyInfo[] Maps = typeof(OnlineState).GetProperties()
        .Where(p => typeof(IRecordMap).IsAssignableFrom(p.PropertyType)).ToArray();

    private DbCommand Command(string sql, params object[] values)
    {
        var command = connection.CreateCommand();
        command.Transaction = transaction;
        command.CommandText = sql;
        for (int i = 0; i < values.Length; i++)
        {
            var parameter = command.CreateParameter();
            parameter.ParameterName = "p" + i;
            parameter.Value = values[i] ?? DBNull.Value;
            command.Parameters.Add(parameter);
        }
        return command;
    }

    private void Execute(string sql, params object[] values)
    {
        using var command = Command(sql, values);
        command.ExecuteNonQuery();
    }

    public IEnumerable<(string Key, string Json)> Read(string name, string key)
    {
        const string select = "SELECT id, payload FROM ejoy_records WHERE scope=@p0 AND collection=@p1";
        using var command = key == null ? Command(select, scope, name) : Command(select + " AND id=@p2", scope, name, key);
        using var reader = command.ExecuteReader();
        while (reader.Read()) yield return (reader.GetString(0), reader.GetString(1));
    }

    public void Write(string name, string key, string json, long? expiry = null) =>
        Execute("""
            INSERT INTO ejoy_records(scope,collection,id,payload,expiry) VALUES(@p0,@p1,@p2,@p3,@p4)
            ON CONFLICT(scope,collection,id) DO UPDATE SET payload=excluded.payload,expiry=excluded.expiry
            """, scope, name, key, json, expiry);

    public void Delete(string name, string key) =>
        Execute("DELETE FROM ejoy_records WHERE scope=@p0 AND collection=@p1 AND id=@p2", scope, name, key);

    public void Migrate()
    {
        if (connection is NpgsqlConnection)
            Execute("SELECT pg_advisory_xact_lock(172041201)");
        Execute("""
            CREATE TABLE IF NOT EXISTS ejoy_scopes(scope TEXT PRIMARY KEY, schema_version INTEGER NOT NULL,
                revision BIGINT NOT NULL, cursor_id BIGINT NOT NULL);
            CREATE TABLE IF NOT EXISTS ejoy_records(scope TEXT NOT NULL, collection TEXT NOT NULL,
                id TEXT NOT NULL, payload TEXT NOT NULL, expiry BIGINT, PRIMARY KEY(scope,collection,id));
            CREATE INDEX IF NOT EXISTS ejoy_expiry ON ejoy_records(scope,expiry);
            """);
        Execute("INSERT INTO ejoy_scopes VALUES(@p0,1,0,0) ON CONFLICT(scope) DO NOTHING", scope);
    }

    private void Attach(OnlineState state)
    {
        foreach (var property in Maps) ((IRecordMap)property.GetValue(state)).Attach(this, property.Name);
    }

    private OnlineState Open()
    {
        using var query = Command("SELECT schema_version,revision,cursor_id FROM ejoy_scopes WHERE scope=@p0" +
            (connection is NpgsqlConnection ? " FOR UPDATE" : ""), scope);
        using var row = query.ExecuteReader();
        if (!row.Read() || row.GetInt32(0) != 1) throw new InvalidDataException("Unsupported database version.");
        var state = new OnlineState { Version = row.GetInt64(1), Sequence = row.GetInt64(2), Persistent = true };
        Attach(state);
        return state;
    }

    private void Commit(OnlineState state)
    {
        foreach (var property in Maps) ((IRecordMap)property.GetValue(state)).Flush();
        Execute("UPDATE ejoy_scopes SET revision=@p0,cursor_id=@p1 WHERE scope=@p2", state.Version, state.Sequence, scope);
        Execute("DELETE FROM ejoy_records WHERE scope=@p0 AND expiry<=@p1", scope, state.Now.ToUnixTimeSeconds());
    }

    public void Import(OnlineState source)
    {
        if (Open().Version != 0 || source.Schema != 1) throw new InvalidDataException("Expected empty scope and schema 1.");
        source.MigrateLegacy();
        source.Version = Math.Max(1, source.Version);
        source.Now = DateTimeOffset.UtcNow;
        Attach(source);
        Commit(source);
    }

    public T Run<T>(Func<OnlineState, T> action, TimeProvider clock, out bool changed)
    {
        var state = Open();
        state.Now = clock.GetUtcNow();
        T result = action(state);
        changed = state.Dirty;
        if (changed)
        {
            state.Version++;
            Commit(state);
        }
        return result;
    }
}

internal sealed class SqlDatabase(string provider, string connectionString, string scope)
{
    public async Task<T> ExecuteAsync<T>(Func<SqlTransactionStore,T> work, CancellationToken cancellation)
    {
        await using DbConnection connection = provider switch
        {
            "sqlite" => new SqliteConnection(connectionString),
            "postgres" => new NpgsqlConnection(connectionString),
            _ => throw new InvalidOperationException("Expected sqlite or postgres.")
        };
        await connection.OpenAsync(cancellation);
        await using var tx = await connection.BeginTransactionAsync(cancellation);
        var db = new SqlTransactionStore(connection, tx, scope);
        T result = work(db);
        await tx.CommitAsync(CancellationToken.None);
        return result;
    }
}
