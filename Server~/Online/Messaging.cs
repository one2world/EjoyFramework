using System.Text.Json;
using EjoyFramework.GamePlay.Chat;

namespace EjoyFramework.Online;

internal record MessageCommand(string Action, Guid RequestId = default, string Channel = null,
    string Target = null, string Text = null, long After = 0);
internal record Delivery(long Cursor, bool Gap, Notice[] Items);

internal sealed partial class OnlineState
{
    public Dictionary<string, long> Dropped { get; init; } = new();
    public Dictionary<string, long> Acknowledged { get; init; } = new();

    public Delivery ReadInbox(string player, long after)
    {
        long cursor = Math.Max(after, Acknowledged.GetValueOrDefault(player));
        var entries = Inbox.TryGetValue(player, out var list)
            ? list.Where(n => n.Sequence > cursor).Take(64).ToArray() : [];
        return new(entries.LastOrDefault()?.Sequence ?? cursor, cursor < Dropped.GetValueOrDefault(player), entries);
    }

    public object Message(string player, MessageCommand request)
    {
        if (request.Action == "Read") return ReadInbox(player, request.After);
        if (request.Action == "Ack")
        {
            if (request.After > Sequence || request.After < 0) return new { error = "Conflict" };
            if (request.After > Acknowledged.GetValueOrDefault(player))
            {
                Acknowledged[player] = request.After;
                if (Inbox.TryGetValue(player, out var inbox)) inbox.RemoveAll(n => n.Sequence <= request.After);
                Dirty = true;
            }
            return new { error = "None" };
        }
        if (request.Action != "Send" || string.IsNullOrWhiteSpace(request.Target) ||
            string.IsNullOrWhiteSpace(request.Text) || request.Text.Length > 512) return new { error = "Conflict" };
        return Once(player, request.RequestId, request, () =>
        {
            IEnumerable<string> recipients;
            if (request.Channel == "Direct" && Friends.Contains(Friendship.Between(player, request.Target)))
                recipients = [player, request.Target];
            else if (request.Channel == "Group" && Groups.TryGetValue(request.Target, out var group)
                     && group.Seen.ContainsKey(player)) recipients = group.Seen.Keys;
            else return new { error = "Forbidden" };
            var message = new ChatMessage(Guid.NewGuid().ToString("N"), request.Target, player, player,
                request.Text, Now.ToUnixTimeMilliseconds());
            foreach (string recipient in recipients)
                if (!IsBlocked(player, recipient)) Notify(recipient, "Chat", player,
                    JsonSerializer.Serialize(message, StateStore.Json));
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
                    return user is { Role: Role.Player } ? state.ReadInbox(user.Id, cursor) : null;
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
