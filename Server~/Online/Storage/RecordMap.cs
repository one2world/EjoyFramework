using System.Collections;
using System.Text.Json;

namespace EjoyFramework.Online;

internal interface IRecordMap
{
    void Attach(SqlTransactionStore db, string collection);
    void Flush();
}

/// <summary>Transaction-local identity map. Point lookups load one row. Enumeration loads the collection.</summary>
internal sealed class RecordMap<T> : IDictionary<string, T>, IReadOnlyDictionary<string, T>, IRecordMap
{
    private readonly Dictionary<string, T> m_Items = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> m_Original = new(StringComparer.Ordinal);
    private SqlTransactionStore m_Db;
    private string m_Name;
    private bool m_Complete;
    private HashSet<string> m_LoadedKeys;

    public void Attach(SqlTransactionStore db, string collection)
    {
        m_Db = db;
        m_Name = collection;
    }

    private void Load(string key = null)
    {
        if (m_Db == null || m_Complete || (key != null && m_Original.ContainsKey(key))) return;
        foreach (var (id, json) in m_Db.Read(m_Name, key))
            if (m_Original.TryAdd(id, json)) m_Items.Add(id, JsonSerializer.Deserialize<T>(json, StateStore.Json));
        if (key == null) m_Complete = true;
        else m_Original.TryAdd(key, null);
    }

    public IEnumerable<KeyValuePair<string,T>> Indexed(string key)
    {
        if (m_Db != null && !m_Complete && (m_LoadedKeys ??= new(StringComparer.Ordinal)).Add(key))
            foreach (var (id, json) in m_Db.Lookup(m_Name, key))
                if (m_Original.TryAdd(id, json)) m_Items.Add(id, JsonSerializer.Deserialize<T>(json, StateStore.Json));
        // Include uncommitted additions and filter records that moved since the last lookup.
        return m_Items.Where(pair => RecordIndex.Keys(pair.Value).Contains(key));
    }

    public IEnumerable<T> FirstPage(int limit)
    {
        if (m_Db == null || m_Complete) return m_Items.Values;
        return m_Db.Page(m_Name, limit).Select(row => JsonSerializer.Deserialize<T>(row.Json, StateStore.Json));
    }

    public void Flush()
    {
        foreach (var (id, item) in m_Items)
        {
            string json = JsonSerializer.Serialize(item, StateStore.Json);
            if (m_Original.GetValueOrDefault(id) != json)
                m_Db.Write(m_Name, id, json, item);
        }
        foreach (var (id, original) in m_Original)
            if (original != null && !m_Items.ContainsKey(id)) m_Db.Delete(m_Name, id);
    }

    public T this[string key]
    {
        get { Load(key); return m_Items[key]; }
        set { Load(key); m_Items[key] = value; }
    }
    public ICollection<string> Keys { get { Load(); return m_Items.Keys; } }
    public ICollection<T> Values { get { Load(); return m_Items.Values; } }
    IEnumerable<string> IReadOnlyDictionary<string, T>.Keys => Keys;
    IEnumerable<T> IReadOnlyDictionary<string, T>.Values => Values;
    public int Count { get { Load(); return m_Items.Count; } }
    public bool IsReadOnly => false;
    public bool TryGetValue(string key, out T value) { Load(key); return m_Items.TryGetValue(key, out value); }
    public bool ContainsKey(string key) { Load(key); return m_Items.ContainsKey(key); }
    public void Add(string key, T item) { Load(key); m_Items.Add(key, item); }
    public bool Remove(string key) { Load(key); return m_Items.Remove(key); }
    public void Add(KeyValuePair<string, T> item) => Add(item.Key, item.Value);
    public bool Contains(KeyValuePair<string, T> item) =>
        TryGetValue(item.Key, out var current) && EqualityComparer<T>.Default.Equals(item.Value, current);
    public bool Remove(KeyValuePair<string, T> item) => Contains(item) && Remove(item.Key);
    public void Clear() { Load(); m_Items.Clear(); }
    public void CopyTo(KeyValuePair<string, T>[] array, int index)
    {
        Load();
        ((ICollection<KeyValuePair<string, T>>)m_Items).CopyTo(array, index);
    }
    public IEnumerator<KeyValuePair<string, T>> GetEnumerator() { Load(); return m_Items.GetEnumerator(); }
    IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
}
