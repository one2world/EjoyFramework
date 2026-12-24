namespace EjoyFramework.Online;

/// <summary>Maps a build compatibility ID to one protocol and content generation within a scope.</summary>
internal sealed class DeploymentPolicy(IConfiguration configuration)
{
    private readonly HashSet<(string From, string To)> m_Routes = configuration.GetSection("RegionRoutes").GetChildren()
        .SelectMany(region => region.GetChildren().Where(target => target.Get<bool>())
            .Select(target => (region.Key, target.Key))).ToHashSet();

    private readonly Dictionary<string, (string Protocol, string Content)> m_Builds =
        configuration.GetSection("Builds").GetChildren().ToDictionary(entry => entry.Key, entry =>
        {
            if (string.IsNullOrWhiteSpace(entry["Protocol"]) || string.IsNullOrWhiteSpace(entry["Content"]))
                throw new InvalidOperationException("Each configured build must pin protocol and content.");
            return (entry["Protocol"], entry["Content"]);
        }, StringComparer.Ordinal);

    private readonly bool m_RestrictRegions = configuration.GetSection("RegionRoutes").Exists();

    public bool Accepts(ServerCommand request) => request.Action != "Register" || m_Builds.Count == 0 ||
        (request.BuildId != null && m_Builds.TryGetValue(request.BuildId, out var build) &&
         build.Protocol == request.Protocol && build.Content == request.Content);

    public bool Accepts(MatchCommand request)
    {
        if (request.Action != "Start") return true;
        if (m_Builds.Count != 0 && (request.BuildId == null || !m_Builds.ContainsKey(request.BuildId))) return false;
        if (!m_RestrictRegions) return true;
        string region = request.GroupAttributes?.GetValueOrDefault("region") ?? request.Region;
        string fallback = request.GroupAttributes?.GetValueOrDefault("fallbackRegion") ?? request.FallbackRegion;
        return !string.IsNullOrEmpty(region) && (string.IsNullOrEmpty(fallback) || m_Routes.Contains((region, fallback)));
    }
}
