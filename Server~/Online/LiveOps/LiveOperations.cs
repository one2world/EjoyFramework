using EjoyFramework.GamePlay.Activities;
using EjoyFramework.GamePlay.CloudSave;
using EjoyFramework.GamePlay.Leaderboard;
using EjoyFramework.GamePlay.Mail;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

internal record LiveCommand(string Action, string Key = null, Guid RequestId = default, string Target = null,
    string Value = null, long Version = 0, long Score = 0, int Offset = 0, int Limit = 20,
    long Start = 0, long End = 0, string Item = null, int Count = 0, int Rollout = 100);
internal record Schedule(long Start, long End, string Payload);
internal record Letter(string Id, string Title, string Body, string Sender, long Sent, long End,
    string Item, int Count, MailState Status);
internal record GuildRecord(string Name, GuildMember[] Members);

internal sealed partial class OnlineState
{
    public RecordMap<Dictionary<string, CloudSaveData>> Saves { get; init; } = new();
    public RecordMap<Guid> BoardRevisions { get; init; } = new();
    public RecordMap<Dictionary<string, long>> Boards { get; init; } = new();
    public RecordMap<Dictionary<string, Letter>> Letters { get; init; } = new();
    public RecordMap<GuildRecord> Guilds { get; init; } = new();
    public RecordMap<Schedule> Activities { get; init; } = new();
    public RecordMap<string> Settings { get; init; } = new();
}

internal sealed partial class LiveOperations(OnlineState state, HashSet<string> players)
{
    private static readonly RankingSnapshots Rankings = new(500_000);
    private static readonly object Conflict = new { error = "Conflict" };
    private static readonly object Missing = new { error = "NotFound" };
    private static readonly object Forbidden = new { error = "Forbidden" };
    private static readonly object Success = new { error = "None" };
    private long Now => state.Now.ToUnixTimeMilliseconds();

    public object Execute(Identity principal, LiveCommand command)
    {
        if (command.Key is not { Length: > 0 and <= 96 }) return Conflict;
        string actor = principal.Id;
        if (principal.Role == Role.Publisher)
            return state.Once("publisher:" + actor, command.RequestId, command, () => Publish(actor, command), durable: command.Action == "ReportProgress");
        switch (command.Action)
        {
            case "Load":
                if (!state.Saves.TryGetValue(actor, out var saves) || !saves.TryGetValue(command.Key, out var save))
                    return Missing;
                return new { error = "None", save };
            case "Leaderboard":
                var revision = state.BoardRevisions.GetValueOrDefault(command.Key);
                if (!Rankings.TryRead(revision, out var rows))
                {
                    if (!state.Boards.TryGetValue(command.Key, out var scores)) return Missing;
                    rows = Rankings.Build(revision, scores);
                }
                return new { error = "None", rows = RankingSnapshots.Page(rows, command.Offset, command.Limit) };
            case "Config":
                return ReadConfig(actor, command.Key);
            case "Progress":
                return Progress(actor, command.Key, 0);
            case "Activity":
                if (!state.Activities.TryGetValue(command.Key, out var schedule)) return Missing;
                var calendar = new ActivitySchedule(() => Now);
                calendar.Define(ActivityDefinition.Once(command.Key, schedule.Start, schedule.End, schedule.Payload));
                return new { error = "None", status = calendar.GetStatus(command.Key), schedule };
            case "Mail":
                return new { error = "None", mail = state.Letters.GetValueOrDefault(actor)?.Values
                    .Where(m => !MailMessage.HasExpired(m.End, Now)).OrderByDescending(m => m.Sent)
                    .Skip(Math.Max(0, command.Offset)).Take(Math.Clamp(command.Limit, 1, 100)).ToArray() ?? [] };
            case "Guild":
                if (!state.Guilds.TryGetValue(command.Key, out var record)) return Missing;
                return new { error = "None", guild = record };
            default:
                return state.Once(actor, command.RequestId, command, () => Update(actor, command));
        }
    }

    private object Publish(string publisher, LiveCommand command)
    {
        switch (command.Action)
        {
            case "CloseSeason":
                if (!state.Boards.ContainsKey(command.Key)) return Missing;
                state.ClosedSeasons[command.Key] = true;
                return Success;
            case "DefineAchievement":
            case "DefineQuest":
                if (command.Count < 1 || state.Goals.ContainsKey(command.Key)) return Conflict;
                state.Goals[command.Key] = new(command.Count, command.Action == "DefineAchievement");
                return Success;
            case "ReportProgress":
                if (!state.Known(players, command.Target)) return Missing;
                return command.Count > 0 ? Progress(command.Target, command.Key, command.Count) : Conflict;
            case "Score":
                if (state.ClosedSeasons.ContainsKey(command.Key)) return Conflict;
                if (!state.Known(players, command.Target)) return Missing;
                if (!state.Boards.TryGetValue(command.Key, out var board))
                    state.Boards[command.Key] = board = new();
                if (!board.TryGetValue(command.Target, out var previous) || command.Score > previous)
                {
                    board[command.Target] = command.Score;
                    state.BoardRevisions[command.Key] = Guid.NewGuid();
                }
                else if (!state.BoardRevisions.ContainsKey(command.Key)) state.BoardRevisions[command.Key] = Guid.NewGuid();
                return Success;
            case "SetConfig":
            case "Rollback":
                return PublishConfig(command);
            case "Schedule":
                if (command.End <= command.Start || command.Start < 0) return Conflict;
                state.Activities[command.Key] = new(command.Start, command.End, command.Value);
                return Success;
            case "Deliver":
                if (!state.Known(players, command.Target)) return Missing;
                if ((MailMessage.HasExpired(command.End, Now)) || command.Count < 0 ||
                    (command.Count > 0 && (string.IsNullOrWhiteSpace(command.Item) || command.Item.Length > 96))) return Conflict;
                if (!state.Letters.TryGetValue(command.Target, out var inbox))
                    state.Letters[command.Target] = inbox = new();
                string id = command.RequestId.ToString("N");
                if (inbox.ContainsKey(id)) return Conflict;
                inbox.Add(id, new(id, command.Key, command.Value, publisher, Now, command.End,
                    command.Item, command.Count, MailState.Unread));
                state.Notify(command.Target, "Mail", publisher, id);
                return new { error = "None", id };
            default: return Forbidden;
        }
    }

    private object Update(string actor, LiveCommand command)
    {
        if (command.Action == "Save")
        {
            if (command.Value == null) return Conflict;
            byte[] bytes;
            try { bytes = Convert.FromBase64String(command.Value); }
            catch (FormatException) { return Conflict; }
            if (!state.Saves.TryGetValue(actor, out var saves)) state.Saves[actor] = saves = new();
            long current = saves.GetValueOrDefault(command.Key)?.Version ?? 0;
            if (current != command.Version) return new { error = "Conflict", version = current };
            if (current == 0 && saves.Count >= 32) return new { error = "Full" };
            saves[command.Key] = new(command.Key, bytes, current + 1, Now);
            return new { error = "None", version = current + 1 };
        }
        if (command.Action is "Claim" or "ReadMail" or "Grant")
        {
            if (!state.Letters.TryGetValue(actor, out var inbox) || !inbox.TryGetValue(command.Key, out var letter))
                return Missing;
            if (command.Action == "Grant")
                return letter.Status == MailState.Claimed
                    ? new { error = "None", grantId = letter.Id, attachments = new[] { new MailAttachment(letter.Item, letter.Count) } }
                    : Missing;
            if (MailMessage.HasExpired(letter.End, Now)) return new { error = "Expired" };
            var mail = new MailMessage(letter.Id, letter.Title, letter.Body, letter.Sender, letter.Sent, letter.End,
                letter.Count > 0 ? [new MailAttachment(letter.Item, letter.Count)] : null) { State = letter.Status };
            var box = new Mailbox(() => Now);
            box.Add(mail);
            IReadOnlyList<MailAttachment> attachments = null;
            if (command.Action == "ReadMail") box.MarkRead(letter.Id);
            else if (!box.TryClaim(letter.Id, out attachments)) return Conflict;
            if (attachments != null && letter.Count > 0)
            {
                var grant = state.Settle("mail", new(actor, "mail:" + letter.Id,
                    [new AssetChange("Item", letter.Item, letter.Count)]));
                if (grant.Error != "None") return new { error = grant.Error };
            }
            inbox[letter.Id] = letter with { Status = mail.State };
            return new { error = "None", grantId = letter.Id, attachments };
        }
        if (command.Action is not ("CreateGuild" or "JoinGuild" or "LeaveGuild" or "TransferGuild"))
            return Forbidden;
        return ChangeGuild(actor, command);
    }

    private object ChangeGuild(string actor, LiveCommand command)
    {
        string key = command.Key;
        var record = state.Guilds.GetValueOrDefault(key);
        if (command.Action is "CreateGuild" or "JoinGuild")
        {
            if (state.Guilds.Values.Any(g => g.Members.Any(m => m.PlayerId == actor))) return Conflict;
            if (command.Action == "CreateGuild")
            {
                if (record != null) return Conflict;
                record = new(command.Value ?? key, []);
            }
        }
        if (record == null) return Missing;
        var guild = new Guild(key, record.Name, 100);
        foreach (var member in record.Members) guild.AddMember(member);
        switch (command.Action)
        {
            case "CreateGuild":
            case "JoinGuild":
                var role = guild.Count == 0 ? GuildRole.Leader : GuildRole.Member;
                if (!guild.AddMember(new GuildMember(actor, actor, role, Now))) return new { error = "Full" };
                break;
            case "LeaveGuild":
                if (guild.Leader?.PlayerId == actor && guild.Count > 1) return Conflict;
                if (!guild.RemoveMember(actor)) return Missing;
                break;
            case "TransferGuild":
                if (guild.Leader?.PlayerId != actor) return Forbidden;
                if (!guild.TransferLeadership(command.Target)) return Conflict;
                break;
            default: return Forbidden;
        }
        if (guild.Count == 0) state.Guilds.Remove(key);
        else state.Guilds[key] = new(guild.Name, guild.Members.ToArray());
        return Success;
    }
}
