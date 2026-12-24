using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

internal readonly record struct Friendship(string First, string Second)
{
    public static Friendship Between(string a, string b) =>
        string.CompareOrdinal(a, b) < 0 ? new(a, b) : new(b, a);
}

internal record Membership(RosterSnapshot Snapshot, Dictionary<string, DateTimeOffset> Seen, bool Private, string Verifier = null);
internal record Receipt(string Actor, Guid Id, string Request, JsonElement Result, DateTimeOffset Until, string SecretVerifier = null);
internal record Login(string Player, string Device, DateTimeOffset Until, string Account);
internal record Notice(long Sequence, string Type, string Source, string Value, DateTimeOffset At, string Channel = null);

internal sealed partial class OnlineState
{
    public int Schema { get; init; } = 1;
    private long? m_Version;
    private long? m_Sequence;
    [JsonIgnore] public SqlTransactionStore Storage { get; init; }
    public long Version { get => m_Version ??= Storage?.Revision() ?? 0; set => m_Version = value; }
    public HashSet<Friendship> Friends { get; init; } = new();
    public RecordMap<Invitation> Invitations { get; init; } = new();
    public RecordMap<Membership> Groups { get; init; } = new();
    public RecordMap<Login> Sessions { get; init; } = new();
    public List<Receipt> Receipts { get; init; } = new();
    public RecordMap<List<Notice>> Inbox { get; init; } = new();
    public long Sequence { get => m_Sequence ??= Storage?.Cursor() ?? 0; set => m_Sequence = value; }
    [JsonIgnore] public bool HasEvents { get; private set; }

    [JsonIgnore] public DateTimeOffset Now { get; set; }
    [JsonIgnore] public bool Dirty { get; set; }

    [JsonIgnore] public bool Persistent { get; init; }
    public RecordMap<HashSet<string>> Relations { get; init; } = new();
    public RecordMap<Receipt> Operations { get; init; } = new();
    public IEnumerable<string> Contacts(string id) => Relations.TryGetValue(id, out var contacts) ? contacts : [];
    public bool AreFriends(Friendship pair) => Contacts(pair.First).Contains(pair.Second);
    public void SetFriends(Friendship pair, bool add)
    {
        void Update(string id, string peer)
        {
            if (!Relations.TryGetValue(id, out var contacts)) Relations[id] = contacts = new();
            if (add) contacts.Add(peer);
            else contacts.Remove(peer);
        }
        Update(pair.First, pair.Second);
        Update(pair.Second, pair.First);
    }

    public void MigrateLegacy()
    {
        foreach (var pair in Friends) SetFriends(pair, true);
        Friends.Clear();
        foreach (var item in Receipts) Operations[item.Actor + "/" + item.Id] = item;
        Receipts.Clear();
    }

    [JsonIgnore] public bool EnableOutbox { get; set; }

    public void Notify(string player, string type, string source, string value)
    {
        if (!Inbox.TryGetValue(player, out var list)) Inbox[player] = list = new();
        HasEvents = true;
        list.Add(new Notice(++Sequence, type, source, value, Now));
        if (EnableOutbox) Outbox.Add(Sequence.ToString(), new(player, list[^1]));
        if (list.Count > 256)
        {
            Dropped[player] = list[0].Sequence;
            list.RemoveAt(0);
        }
        Dirty = true;
    }

    public object Once<T>(string actor, Guid id, T request, Func<object> run, bool durable = false,
        Func<string, bool> verifySecret = null, Func<object, string> captureVerifier = null)
    {
        if (id == Guid.Empty) return new { error = OnlineError.Conflict };
        if (!Persistent)
            foreach (var entry in Operations)
                if (entry.Value.Until <= Now) Operations.Remove(entry.Key);
        string key = actor + "/" + id;
        string fingerprint = Digest(typeof(T).Name + JsonSerializer.Serialize(request));
        if (Operations.TryGetValue(key, out var prior) && prior.Until > Now)
        {
            if (prior.Request != fingerprint || (prior.SecretVerifier != null &&
                verifySecret?.Invoke(prior.SecretVerifier) != true)) return new { error = OnlineError.Conflict };
            return prior.Result;
        }
        if (!Persistent && Operations.Count >= 4096) return new { error = OnlineError.Unavailable };
        var result = run();
        Operations[key] = new(actor, id, fingerprint, JsonSerializer.SerializeToElement(result, StateStore.Json),
            durable ? DateTimeOffset.MaxValue : Now.AddMinutes(Persistent ? 60 : 2), captureVerifier?.Invoke(result));
        Dirty = true;
        return result;
    }

    public static string Digest(string input) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(input)));
}

/// <summary>Small deployments sharing one local directory. Never expose an uncommitted object.</summary>
internal sealed class StateStore(string folder, TimeProvider clock, SqlDatabase database = null)
{
    public static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web)
    {
        Converters = { new JsonStringEnumConverter() }
    };
    private readonly string m_Path = Path.Combine(folder, "online.json");
    private readonly SemaphoreSlim m_Writer = new(1);

    private TaskCompletionSource m_Changed = new(TaskCreationOptions.RunContinuationsAsynchronously);

    public async Task WaitForChange(CancellationToken token)
    {
        try { await Volatile.Read(ref m_Changed).Task.WaitAsync(TimeSpan.FromSeconds(1), token); }
        catch (TimeoutException) { } // Also observe commits from another local process.
    }

    public async Task<T> Run<T>(Func<OnlineState, T> action, CancellationToken cancellation)
    {
        bool serialize = database?.Concurrent != true;
        if (serialize) await m_Writer.WaitAsync(cancellation);
        try
        {
            if (database != null)
            {
                bool changed = false;
                var value = await database.ExecuteAsync(db => db.Run(action, clock, out changed), cancellation);
                if (changed) SignalChange();
                return value;
            }
            using var lease = await AcquireAsync(cancellation);
            OnlineState state;
            if (File.Exists(m_Path))
            {
                await using var input = File.OpenRead(m_Path);
                state = await JsonSerializer.DeserializeAsync<OnlineState>(input, Json, cancellation);
                if (state?.Schema != 1) throw new InvalidDataException("Unsupported online state schema.");
            }
            else
            {
                state = new();
                string legacy = Path.Combine(folder, "friends.json");
                if (File.Exists(legacy))
                    state.Friends.UnionWith(JsonSerializer.Deserialize<Friendship[]>(File.ReadAllBytes(legacy), Json));
            }
            state.MigrateLegacy();
            state.Now = clock.GetUtcNow();
            T result = action(state);
            if (state.Dirty)
            {
                state.Version++;
                string temporary = m_Path + ".tmp";
                await using (var output = File.Create(temporary))
                {
                    await JsonSerializer.SerializeAsync(output, state, Json, CancellationToken.None);
                    output.Flush(flushToDisk: true);
                }
                File.Move(temporary, m_Path, true);
                SignalChange();
            }
            return result;
        }
        finally { if (serialize) m_Writer.Release(); }
    }

    private void SignalChange() =>
        Interlocked.Exchange(ref m_Changed, new(TaskCreationOptions.RunContinuationsAsynchronously)).TrySetResult();

    private async Task<FileStream> AcquireAsync(CancellationToken token)
    {
        for (int attempt = 0; ; attempt++)
        {
            try
            {
                return new FileStream(Path.Combine(folder, ".writer"), FileMode.OpenOrCreate,
                    FileAccess.ReadWrite, FileShare.None);
            }
            catch (IOException) when (attempt < 100) { await Task.Delay(10, token); }
        }
    }
}
