using EjoyFramework.GamePlay.Leaderboard;
using Microsoft.Extensions.Caching.Memory;

namespace EjoyFramework.Online;

/// <summary>Process-local immutable projections. The durable revision changes in the same
/// SQL transaction as a score, so other hosts also stop selecting the previous snapshot.</summary>
internal sealed class RankingSnapshots(int maxRows) : IDisposable
{
    private readonly MemoryCache cache = new(new MemoryCacheOptions { SizeLimit = maxRows });

    public bool TryRead(Guid revision, out IReadOnlyList<LeaderboardEntry> rows)
        => cache.TryGetValue(revision, out rows);

    public IReadOnlyList<LeaderboardEntry> Build(Guid revision, Dictionary<string, long> scores)
    {
        var rows = Ranking.Rank(scores.OrderBy(x => x.Key, StringComparer.Ordinal)
            .Select(x => (x.Key, x.Key, x.Value)));
        if (revision != Guid.Empty && rows.Count <= maxRows)
            cache.Set(revision, rows, new MemoryCacheEntryOptions()
                .SetSize(Math.Max(1, rows.Count)).SetSlidingExpiration(TimeSpan.FromMinutes(5)));
        return rows;
    }

    public static LeaderboardEntry[] Page(IReadOnlyList<LeaderboardEntry> rows, int offset, int limit)
    {
        int start = Math.Clamp(offset, 0, rows.Count);
        int length = Math.Min(rows.Count - start, Math.Clamp(limit, 1, 100));
        var page = new LeaderboardEntry[length];
        for (int i = 0; i < length; i++) page[i] = rows[start + i];
        return page;
    }

    public void Dispose() => cache.Dispose();
}
