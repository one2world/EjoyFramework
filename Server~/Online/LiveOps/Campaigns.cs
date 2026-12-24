using EjoyFramework.GamePlay.Achievements;
using EjoyFramework.GamePlay.Experiments;
using EjoyFramework.GamePlay.Quest;

namespace EjoyFramework.Online;

internal record Release(long Version, string Value, int Rollout);
internal record Goal(int Required, bool Achievement);

internal sealed partial class OnlineState
{
    public RecordMap<List<Release>> Releases { get; init; } = new();
    public RecordMap<bool> ClosedSeasons { get; init; } = new();
    public RecordMap<Goal> Goals { get; init; } = new();
    public RecordMap<int> ProgressCounts { get; init; } = new();
}

internal sealed partial class LiveOperations
{
    private object ReadConfig(string actor, string key)
    {
        var bucket = StableHash.Normalized(actor, key) * 100;
        if (state.Releases.TryGetValue(key, out var versions))
        {
            var selected = versions.LastOrDefault(v => v.Rollout > bucket);
            if (selected != null) return new { error = "None", selected.Value, selected.Version };
        }
        return state.Settings.TryGetValue(key, out var value) ? new { error = "None", value, version = 0 } : Missing;
    }

    private object PublishConfig(LiveCommand command)
    {
        var versions = state.Releases.GetValueOrDefault(command.Key) ?? [];
        string value = command.Value;
        if (command.Action == "Rollback")
        {
            value = command.Version == 0 ? state.Settings.GetValueOrDefault(command.Key) :
                versions.FirstOrDefault(v => v.Version == command.Version)?.Value;
            if (value == null) return Missing;
        }
        if (command.Rollout is < 0 or > 100 || value == null) return Conflict;
        long version = versions.Count + 1L;
        versions.Add(new(version, value, command.Rollout));
        state.Releases[command.Key] = versions;
        return new { error = "None", version };
    }

    // Replay an absolute counter into the existing domains. Reward settlement stays separate and idempotent.
    private object Progress(string actor, string key, int increment)
    {
        if (!state.Goals.TryGetValue(key, out var goal)) return Missing;
        string id = actor + "/" + key;
        int before = state.ProgressCounts.GetValueOrDefault(id);
        int current = (int)Math.Min(goal.Required, (long)before + increment);
        string status;
        if (goal.Achievement)
        {
            var achievements = new AchievementManager();
            var entry = achievements.Define(new AchievementDefinition(key, goal.Required));
            achievements.SetProgress(key, current);
            status = entry.Status.ToString();
        }
        else
        {
            var tracker = new QuestTracker();
            var quest = tracker.Define(QuestDefinition.Create(key).AddObjective("count", "progress", key, goal.Required)
                .AutoActivate().Build());
            if (current > 0) tracker.ReportProgress("progress", key, current);
            status = quest.Status.ToString();
        }
        if (current != before)
        {
            state.ProgressCounts[id] = current;
            state.Notify(actor, "Progress", key, status);
        }
        return new { error = "None", current, goal.Required, status };
    }
}
