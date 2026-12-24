using System.Net.WebSockets;
using System.Threading.Channels;

namespace EjoyFramework.Online;

/// <summary>A per-match duplex channel. Both authenticated endpoints must reach the same host.</summary>
internal sealed class MatchRelay(StateStore store, IdentityProvider identities)
{
    internal readonly record struct Link(string Match, string Player, string Assignment = null, bool Spectator = false);
    internal record Access(bool Server, Link Link);
    private sealed class Peer
    {
        public readonly Channel<byte[]> Outgoing = Channel.CreateBounded<byte[]>(32);
    }

    private readonly object m_Gate = new();
    private readonly Dictionary<(Link, bool), Peer> m_Peers = new();

    internal Task<Access> Resolve(Link link, string credential, CancellationToken token) =>
        store.Run(state =>
        {
            var user = identities.Authenticate(state, credential, false);
            if (user == null || user.Role is not (Role.Player or Role.Server) || (!user.Server && user.Id != link.Player)) return null;
            var search = state.Searches.Indexed("player/" + link.Player).Select(x => x.Value).FirstOrDefault(t => t.MatchId == link.Match &&
                (t.Status is SearchStatus.Assigned or SearchStatus.Playing) && t.Until > state.Now && t.Includes(link.Player));
            if (search == null || search.Recovering || (user.Server && user.Id != search.Server) ||
                state.Servers[search.Server].Until <= state.Now) return null;
            bool spectator = search.Spectators.Contains(link.Player);
            if (spectator && !search.Connections.ContainsKey(link.Player)) return null;
            string assignment = search.Tickets[link.Player];
            if (link.Assignment != null && link.Assignment != assignment) return null;
            return new Access(user.Server, link with { Assignment = assignment, Spectator = spectator });
        }, token);

    public async Task Accept(HttpContext context, string match, string player, CancellationToken stopping)
    {
        if (!context.WebSockets.IsWebSocketRequest) { context.Response.StatusCode = 400; return; }
        var link = new Link(match, player);
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(context.RequestAborted, stopping);
        string credential = (string)context.Items["credential"];
        var identity = await Resolve(link, credential, lifetime.Token);
        if (identity == null) { context.Response.StatusCode = 403; return; }
        link = identity.Link;
        var key = (link, identity.Server);
        var peer = new Peer();
        lock (m_Gate)
        {
            if (m_Peers.Count >= 512 || !m_Peers.TryAdd(key, peer)) { context.Response.StatusCode = 409; return; }
        }
        try
        {
            using var socket = await context.WebSockets.AcceptWebSocketAsync();
            var read = Receive(socket, (link, !identity.Server), lifetime.Token);
            var write = Send(socket, peer, lifetime.Token);
            var validate = Validate(link, credential, lifetime.Token);
            await Task.WhenAny(read, write, validate);
            lifetime.Cancel();
            try { await Task.WhenAll(read, write, validate); }
            catch (Exception ex) when (ex is OperationCanceledException or WebSocketException) { }
        }
        finally { lock (m_Gate) m_Peers.Remove(key); }
    }

    private async Task Validate(Link link, string credential, CancellationToken token)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        while (await timer.WaitForNextTickAsync(token))
            if (await Resolve(link, credential, token) == null) return;
    }

    private async Task Receive(WebSocket socket, (Link Link, bool Server) target, CancellationToken token)
    {
        byte[] buffer = new byte[4096];
        while (true)
        {
            int length = 0;
            while (true)
            {
                var frame = await socket.ReceiveAsync(buffer.AsMemory(length), token);
                if (frame.MessageType != WebSocketMessageType.Binary) return;
                length += frame.Count;
                if (frame.EndOfMessage) break;
                if (length == buffer.Length) return;
            }
            if (length == 0 || (target.Link.Spectator && target.Server)) return;
            lock (m_Gate)
            {
                if (m_Peers.TryGetValue(target, out var peer) && !peer.Outgoing.Writer.TryWrite(buffer[..length]))
                    return;
            }
        }
    }

    private static async Task Send(WebSocket socket, Peer peer, CancellationToken token)
    {
        await foreach (var bytes in peer.Outgoing.Reader.ReadAllAsync(token))
            await socket.SendAsync(bytes.AsMemory(), WebSocketMessageType.Binary, true, token);
    }
}
