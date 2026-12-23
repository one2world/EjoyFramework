using System.Text.Json;

namespace EjoyFramework.Online;

internal readonly record struct Friendship(string First, string Second)
{
    public static Friendship Between(string a, string b) =>
        string.CompareOrdinal(a, b) < 0 ? new(a, b) : new(b, a);
}

/// <summary>Single writer. Preserve the existing friends.json schema and publish only after replacement.</summary>
internal sealed class FriendshipStore
{
    private readonly string m_Path;
    private HashSet<Friendship> m_Friends;

    public FriendshipStore(string folder)
    {
        m_Path = Path.Combine(folder, "friends.json");
        m_Friends = File.Exists(m_Path)
            ? JsonSerializer.Deserialize<HashSet<Friendship>>(File.ReadAllBytes(m_Path))
                ?? throw new InvalidDataException("Invalid friendship data.")
            : new();
    }

    public bool Contains(Friendship pair) => m_Friends.Contains(pair);

    public void Set(Friendship pair, bool add)
    {
        if (Contains(pair) == add) return;
        var next = new HashSet<Friendship>(m_Friends);
        if (add) next.Add(pair);
        else next.Remove(pair);
        string temporary = m_Path + ".tmp";
        using (var stream = File.Create(temporary))
        {
            JsonSerializer.Serialize(stream, next);
            stream.Flush(flushToDisk: true);
        }
        File.Move(temporary, m_Path, overwrite: true);
        m_Friends = next;
    }
}
