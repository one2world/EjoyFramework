using System.Net.WebSockets;

using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(10));
var url = new Uri(Environment.GetEnvironmentVariable("PROBE_URL"));
async Task<ClientWebSocket> Connect(string name)
{
    var client = new ClientWebSocket();
    client.Options.SetRequestHeader("Authorization", "Bearer " + Environment.GetEnvironmentVariable(name));
    try { await client.ConnectAsync(url, deadline.Token); }
    catch { client.Dispose(); throw; }
    return client;
}

try
{
    using var denied = await Connect("OUTSIDER");
    throw new InvalidOperationException("Unexpected non-member connection.");
}
catch (WebSocketException) { }

using var player = await Connect("PLAYER");
using var server = await Connect("SERVER");
async Task Exchange(WebSocket sender, WebSocket receiver, byte[] payload)
{
    await sender.SendAsync(payload.AsMemory(0, 1), WebSocketMessageType.Binary, false, deadline.Token);
    await sender.SendAsync(payload.AsMemory(1), WebSocketMessageType.Binary, true, deadline.Token);
    byte[] buffer = new byte[4096];
    var frame = await receiver.ReceiveAsync(buffer.AsMemory(), deadline.Token);
    if (!frame.EndOfMessage || frame.MessageType != WebSocketMessageType.Binary ||
        !payload.SequenceEqual(buffer.Take(frame.Count))) throw new InvalidDataException();
}
if (Environment.GetEnvironmentVariable("READ_ONLY") != "1") await Exchange(player, server, [1, 2, 3]);
await Exchange(server, player, [4, 5, 6]);
if (Environment.GetEnvironmentVariable("READ_ONLY") == "1")
{
    await player.SendAsync(new byte[] { 42 }, WebSocketMessageType.Binary, true, deadline.Token);
    using var wait = new CancellationTokenSource(TimeSpan.FromMilliseconds(400));
    try
    {
        var frame = await server.ReceiveAsync(new byte[16], wait.Token);
        if (frame.MessageType == WebSocketMessageType.Binary) throw new InvalidDataException("Spectator input reached server.");
    }
    catch (OperationCanceledException) when (wait.IsCancellationRequested) { }
}
