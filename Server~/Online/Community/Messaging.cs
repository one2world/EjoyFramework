using System.Text.Json;
using EjoyFramework.GamePlay.Chat;

namespace EjoyFramework.Online;

internal record MessageCommand(string Action, Guid RequestId = default, string Channel = null,
    string Target = null, string Text = null, long After = 0);
internal record Delivery(long Cursor, bool Gap, Notice[] Items);

internal sealed partial class OnlineState
{
    public RecordMap<long> Dropped { get; init; } = new();
    public RecordMap<long> Acknowledged { get; init; } = new();

    public RecordMap<long> HistoryDropped { get; init; } = new();
    public RecordMap<List<Notice>> ChatHistory { get; init; } = new();

    private string Consumer(Identity user) => user.Session == null ? user.Id :
        user.Id + "/" + Digest(Sessions[user.Session].Device);

    public Delivery ReadInbox(Identity user, long after)
    {
        string player = user.Id;
        long cursor = Math.Max(after, Acknowledged.GetValueOrDefault(Consumer(user)));
        var entries = Inbox.TryGetValue(player, out var list)
            ? list.Where(n => n.Sequence > cursor).Take(64).ToArray() : [];
        return new(entries.LastOrDefault()?.Sequence ?? cursor, cursor < Dropped.GetValueOrDefault(player), entries);
    }

    public object Message(Identity user, MessageCommand request)
    {
        string player = user.Id;
        if (request.Action == "Read") return ReadInbox(user, request.After);
        if (request.Action == "History")
        {
            var history = ChatHistory.GetValueOrDefault(player) ?? [];
            var items = history.Where(n => n.Sequence > request.After).Take(64).ToArray();
            return new Delivery(items.LastOrDefault()?.Sequence ?? request.After, request.After < HistoryDropped.GetValueOrDefault(player), items);
        }
        if (request.Action == "Ack")
        {
            if (request.After > Sequence || request.After < 0) return new { error = "Conflict" };
            string consumer = Consumer(user);
            if (request.After > Acknowledged.GetValueOrDefault(consumer))
            {
                Acknowledged[consumer] = request.After;
                Dirty = true;
            }
            return new { error = "None" };
        }
        if (request.Action != "Send" || string.IsNullOrWhiteSpace(request.Target) ||
            string.IsNullOrWhiteSpace(request.Text) || request.Text.Length > 512) return new { error = "Conflict" };
        return Once(player, request.RequestId, request, () =>
        {
            IEnumerable<string> recipients;
            if (request.Channel == "Direct" && AreFriends(Friendship.Between(player, request.Target)))
                recipients = [player, request.Target];
            else if (request.Channel == "Group" && Groups.TryGetValue(request.Target, out var group)
                     && group.Seen.ContainsKey(player)) recipients = group.Seen.Keys;
            else return new { error = "Forbidden" };
            var message = new ChatMessage(Guid.NewGuid().ToString("N"), request.Target, player, player,
                request.Text, Now.ToUnixTimeMilliseconds());
            foreach (string recipient in recipients)
            {
                if (IsBlocked(player, recipient)) continue;
                var copy = request.Channel == "Direct" && recipient != player
                    ? new ChatMessage(message.Id, player, player, player, request.Text, message.EpochMs) : message;
                Notify(recipient, "Chat", player, JsonSerializer.Serialize(copy, StateStore.Json));
                if (!ChatHistory.TryGetValue(recipient, out var history)) ChatHistory[recipient] = history = new();
                history.Add(Inbox[recipient][^1] with { Channel = request.Channel });
                if (history.Count > 1024)
                {
                    HistoryDropped[recipient] = history[0].Sequence;
                    history.RemoveAt(0);
                }
            }
            return new { error = "None", message.Id };
        });
    }
}

/// <summary>Bounded server-sent events. Never hold a transaction or queue user callbacks across network I/O.</summary>
internal static class EventStream
{
    private static readonly SemaphoreSlim s_Connections = new(128);

    public static async Task Stream(HttpContext context, StateStore store, IdentityProvider identities,
        CancellationToken stopping)
    {
        if (!s_Connections.Wait(0)) { context.Response.StatusCode = 429; return; }
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(stopping, context.RequestAborted);
        try
        {
            string key = (string)context.Items["credential"];
            long.TryParse(context.Request.Headers["Last-Event-ID"], out long cursor);
            context.Response.ContentType = "text/event-stream";
            int idle = 0;
            while (!lifetime.IsCancellationRequested)
            {
                var batch = await store.Run(state =>
                {
                    var user = identities.Authenticate(state, key, false);
                    return user is { Role: Role.Player } ? state.ReadInbox(user, cursor) : null;
                }, lifetime.Token);
                if (batch == null)
                {
                    if (!context.Response.HasStarted) context.Response.StatusCode = 401;
                    return;
                }
                if (batch.Items.Length != 0 || idle++ % 15 == 0)
                {
                    using var write = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
                    write.CancelAfter(TimeSpan.FromSeconds(5));
                    var text = batch.Items.Length == 0 ? ": heartbeat\n\n" :
                        $"id: {batch.Cursor}\ndata: {JsonSerializer.Serialize(batch, StateStore.Json)}\n\n";
                    await context.Response.WriteAsync(text, write.Token);
                    await context.Response.Body.FlushAsync(write.Token);
                    cursor = batch.Cursor;
                }
                if (batch.Items.Length < 64) await store.WaitForChange(lifetime.Token);
            }
        }
        catch (OperationCanceledException) { }
        finally { s_Connections.Release(); }
    }
}
