using System.Data.Common;
using System.Text.Json;
using Microsoft.Data.Sqlite;
using Npgsql;

namespace EjoyFramework.Online;

/// <summary>Serializable unit of work. Only event producers advance the shared delivery cursor.</summary>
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

    public IEnumerable<(string Key, string Json)> Lookup(string name, string tag)
    {
        using var command = Command("""
            SELECT r.id,r.payload FROM ejoy_tags t JOIN ejoy_records r USING(scope,collection,id)
            WHERE t.scope=@p0 AND t.collection=@p1 AND t.tag=@p2
            """, scope, name, tag);
        using var reader = command.ExecuteReader();
        while (reader.Read()) yield return (reader.GetString(0), reader.GetString(1));
    }

    public IEnumerable<(string Key, string Json)> Page(string name, int limit)
    {
        using var command = Command("""
            SELECT id,payload FROM ejoy_records WHERE scope=@p0 AND collection=@p1
            ORDER BY length(id),id LIMIT @p2
            """, scope, name, limit);
        using var reader = command.ExecuteReader();
        while (reader.Read()) yield return (reader.GetString(0), reader.GetString(1));
    }

    public void Write(string name, string key, string json, object item)
    {
        Execute("""
            INSERT INTO ejoy_records(scope,collection,id,payload,expiry) VALUES(@p0,@p1,@p2,@p3,@p4)
            ON CONFLICT(scope,collection,id) DO UPDATE SET payload=excluded.payload,expiry=excluded.expiry
            """, scope, name, key, json, RecordIndex.Expiry(item));
        if (item is Membership group)
            Execute("""
                INSERT INTO ejoy_roster_due VALUES(@p0,@p1,@p2)
                ON CONFLICT(scope,id) DO UPDATE SET due=excluded.due
                """, scope, key, group.Seen.Values.Min().AddMinutes(1).ToUnixTimeSeconds());
        if (item is Login or Membership or PresenceLease or Search or EjoyFramework.GamePlay.Social.Invitation)
        {
            ClearTags(name, key);
            foreach (string tag in RecordIndex.Keys(item))
                Execute("INSERT INTO ejoy_tags VALUES(@p0,@p1,@p2,@p3)", scope, name, key, tag);
        }
    }

    private void ClearTags(string name, string key) =>
        Execute("DELETE FROM ejoy_tags WHERE scope=@p0 AND collection=@p1 AND id=@p2", scope, name, key);

    public void Delete(string name, string key)
    {
        ClearTags(name, key);
        if (name == "Groups") Execute("DELETE FROM ejoy_roster_due WHERE scope=@p0 AND id=@p1", scope, key);
        Execute("DELETE FROM ejoy_records WHERE scope=@p0 AND collection=@p1 AND id=@p2", scope, name, key);
    }

    public string[] DueGroups(long now)
    {
        using var query = Command("SELECT id FROM ejoy_roster_due WHERE scope=@p0 AND due<=@p1 ORDER BY due LIMIT 128", scope, now);
        using var reader = query.ExecuteReader();
        var groups = new List<string>();
        while (reader.Read()) groups.Add(reader.GetString(0));
        return groups.ToArray();
    }

    public void DeferGroup(string id, long now) =>
        Execute("UPDATE ejoy_roster_due SET due=@p0 WHERE scope=@p1 AND id=@p2", now + 10, scope, id);

    public void Prune(long now)
    {
        // Both deletes observe the same snapshot. Do not hold a SQLite writer for a round trip per row.
        const string expired = """
            SELECT collection,id FROM ejoy_records WHERE scope=@p0 AND expiry<@p1 ORDER BY expiry,collection,id LIMIT 512
            """;
        Execute($"""
            DELETE FROM ejoy_tags WHERE scope=@p0 AND (collection,id) IN ({expired});
            DELETE FROM ejoy_records WHERE scope=@p0 AND collection='LanInvites' AND id IN
                (SELECT id FROM ({expired}) AS batch WHERE collection='Invitations');
            DELETE FROM ejoy_records WHERE scope=@p0 AND (collection,id) IN ({expired});
            """, scope, now);
    }

    private long Scalar(string sql)
    {
        using var command = Command(sql, scope);
        return Convert.ToInt64(command.ExecuteScalar());
    }

    public long Count(string name)
    {
        using var query = Command("SELECT COUNT(*) FROM ejoy_records WHERE scope=@p0 AND collection=@p1", scope, name);
        return Convert.ToInt64(query.ExecuteScalar());
    }

    public long Retained() => Scalar(connection is NpgsqlConnection
        ? "SELECT COALESCE(SUM(jsonb_array_length(payload::jsonb)),0) FROM ejoy_records WHERE scope=@p0 AND collection='Inbox'"
        : "SELECT COALESCE(SUM(json_array_length(payload)),0) FROM ejoy_records WHERE scope=@p0 AND collection='Inbox'");

    public long Cursor() => Scalar("SELECT cursor_id FROM ejoy_scopes WHERE scope=@p0");
    public long Revision() => Scalar("""
        SELECT revision + (SELECT COALESCE(SUM(changes),0) FROM ejoy_changes WHERE scope=@p0)
        FROM ejoy_scopes WHERE scope=@p0
        """);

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
            CREATE TABLE IF NOT EXISTS ejoy_tags(scope TEXT NOT NULL,collection TEXT NOT NULL,id TEXT NOT NULL,
                tag TEXT NOT NULL, PRIMARY KEY(scope,collection,id,tag));
            CREATE INDEX IF NOT EXISTS ejoy_lookup ON ejoy_tags(scope,collection,tag,id);
            CREATE INDEX IF NOT EXISTS ejoy_page ON ejoy_records(scope,collection,length(id),id);
            CREATE TABLE IF NOT EXISTS ejoy_roster_due(scope TEXT NOT NULL,id TEXT NOT NULL,due BIGINT NOT NULL,
                PRIMARY KEY(scope,id));
            CREATE INDEX IF NOT EXISTS ejoy_due ON ejoy_roster_due(scope,due);
            CREATE TABLE IF NOT EXISTS ejoy_changes(scope TEXT NOT NULL,bucket INTEGER NOT NULL,
                changes BIGINT NOT NULL, PRIMARY KEY(scope,bucket));
            """);
        Execute("INSERT INTO ejoy_scopes VALUES(@p0,2,0,0) ON CONFLICT(scope) DO NOTHING", scope);
        long version = Scalar("SELECT schema_version FROM ejoy_scopes WHERE scope=@p0");
        if (version == 2) return;
        if (version != 1) throw new InvalidDataException("Unsupported database version.");
        foreach (var map in Maps.Where(m => m.Name is "Sessions" or "Groups" or "Searches" or "Presence" or "Invitations" or "Cancellations"))
        {
            var type = map.PropertyType.GetGenericArguments()[0];
            foreach (var row in Read(map.Name, null).ToArray())
                Write(map.Name, row.Key, row.Json, JsonSerializer.Deserialize(row.Json, type, StateStore.Json));
        }
        Execute("UPDATE ejoy_scopes SET schema_version=2 WHERE scope=@p0", scope);
    }

    private void Attach(OnlineState state)
    {
        foreach (var property in Maps) ((IRecordMap)property.GetValue(state)).Attach(this, property.Name);
    }

    private OnlineState Open()
    {
        var state = new OnlineState { Storage = this, Persistent = true };
        Attach(state);
        return state;
    }

    private void Commit(OnlineState state)
    {
        foreach (var property in Maps) ((IRecordMap)property.GetValue(state)).Flush();
        if (state.Storage == null)
            Execute("UPDATE ejoy_scopes SET revision=@p0,cursor_id=@p1 WHERE scope=@p2", state.Version, state.Sequence, scope);
        else
        {
            if (state.HasEvents)
                Execute("UPDATE ejoy_scopes SET cursor_id=@p0 WHERE scope=@p1", state.Sequence, scope);
            Execute("""
                INSERT INTO ejoy_changes VALUES(@p0,@p1,1)
                ON CONFLICT(scope,bucket) DO UPDATE SET changes=ejoy_changes.changes+1
                """, scope, connection is NpgsqlConnection ? Random.Shared.Next(256) : 0);
        }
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
            Commit(state);
        }
        return result;
    }
}

internal sealed class SqlDatabase(string provider, string connectionString, string scope)
{
    public bool Concurrent => provider == "postgres";
    private long m_Retries;
    private long m_Completed;
    private long m_Elapsed;
    public object Metrics => new { transactions = Interlocked.Read(ref m_Completed),
        retries = Interlocked.Read(ref m_Retries), totalMs = Interlocked.Read(ref m_Elapsed) / 10000d };

    public async Task<T> ExecuteAsync<T>(Func<SqlTransactionStore,T> work, CancellationToken cancellation)
    {
        long started = System.Diagnostics.Stopwatch.GetTimestamp();
        for (int attempt = 0; ; attempt++)
        {
            try
            {
                var result = await Attempt(work, cancellation);
                Interlocked.Increment(ref m_Completed);
                Interlocked.Add(ref m_Elapsed, System.Diagnostics.Stopwatch.GetElapsedTime(started).Ticks);
                return result;
            }
            catch (PostgresException e) when (attempt < 8 && e.SqlState is "40001" or "40P01")
            {
                Interlocked.Increment(ref m_Retries);
                await Task.Delay(Random.Shared.Next(1, 2 << attempt), cancellation);
            }
        }
    }

    private async Task<T> Attempt<T>(Func<SqlTransactionStore,T> work, CancellationToken cancellation)
    {
        await using DbConnection connection = provider switch
        {
            "sqlite" => new SqliteConnection(connectionString),
            "postgres" => new NpgsqlConnection(connectionString),
            _ => throw new InvalidOperationException("Expected sqlite or postgres.")
        };
        await connection.OpenAsync(cancellation);
        await using var tx = await connection.BeginTransactionAsync(System.Data.IsolationLevel.Serializable, cancellation);
        var db = new SqlTransactionStore(connection, tx, scope);
        T result = work(db);
        await tx.CommitAsync(CancellationToken.None);
        return result;
    }
}
