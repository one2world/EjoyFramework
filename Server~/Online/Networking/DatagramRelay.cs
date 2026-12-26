using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using static EjoyFramework.Online.MatchRelay;

namespace EjoyFramework.Online;

internal record DatagramRequest(string Action, string MatchId, string PlayerId, string Proof = null);

/// <summary>Optional rendezvous for two authenticated match participants. Payloads require game transport protection.</summary>
internal sealed class DatagramRelay(MatchRelay access, IConfiguration config, ILogger<DatagramRelay> log) : BackgroundService
{
    private sealed class Peer(string credential)
    {
        public string Credential { get; } = credential;
        public byte[] Probe { get; } = RandomNumberGenerator.GetBytes(32);
        public byte[] Proof { get; } = RandomNumberGenerator.GetBytes(32);
        public IPEndPoint Endpoint;
        public bool Confirmed;
        public DateTimeOffset Until = DateTimeOffset.UtcNow.AddSeconds(10);
    }

    private readonly record struct Route(Link Link, bool Server);
    private readonly Dictionary<Route, Peer> m_Peers = new();
    private readonly Dictionary<IPEndPoint, Route> m_Routes = new();
    private readonly Dictionary<string, Route> m_Pending = new();
    private readonly int m_Port = config.GetValue<int>("EJOY_UDP_PORT");
    private readonly object m_Gate = new();

    private void Remove(Route route)
    {
        if (!m_Peers.Remove(route, out var peer)) return;
        if (peer.Endpoint != null) m_Routes.Remove(peer.Endpoint);
        m_Pending.Remove(Convert.ToHexString(peer.Probe));
    }

    public async Task<IResult> Handle(HttpContext context, DatagramRequest request)
    {
        if (m_Port == 0) return Results.NotFound();
        var link = new Link(request.MatchId, request.PlayerId);
        string credential = (string)context.Items["credential"];
        var identity = await access.Resolve(link, credential, context.RequestAborted);
        if (identity == null) return Results.StatusCode(403);
        var route = new Route(identity.Link, identity.Server);
        lock (m_Gate)
        {
            if (request.Action == "Open")
            {
                Remove(route);
                if (m_Peers.Count >= 512) return Results.StatusCode(429);
                var pending = new Peer(credential);
                m_Peers.Add(route, pending);
                var probe = Convert.ToHexString(pending.Probe);
                m_Pending.Add(probe, route);
                return Results.Ok(new { error = "None", port = m_Port, probe });
            }
            if (!m_Peers.TryGetValue(route, out var peer) || peer.Credential != credential ||
                peer.Until <= DateTimeOffset.UtcNow) return Results.NotFound();
            if (request.Action == "Close") { Remove(route); return Results.Ok(new { error = "None", closed = true }); }
            if (request.Action != "Confirm" || peer.Endpoint == null ||
                Convert.ToHexString(peer.Proof) != request.Proof) return Results.StatusCode(403);
            peer.Confirmed = true;
            peer.Until = DateTimeOffset.UtcNow.AddSeconds(30);
            m_Peers.TryGetValue(new(route.Link, !route.Server), out var other);
            return Results.Ok(new { error = "None", observed = peer.Endpoint.ToString(),
                candidate = !route.Link.Spectator && other?.Confirmed == true ? other.Endpoint.ToString() : null, peer.Until });
        }
    }

    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        if (m_Port == 0) return;
        using var socket = new UdpClient(new IPEndPoint(IPAddress.Parse(config["EJOY_UDP_BIND"] ?? "127.0.0.1"), m_Port));
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(stoppingToken);
        var validator = Validate(lifetime.Token);
        try
        {
            while (!validator.IsCompleted)
            {
                UdpReceiveResult incoming;
                try { incoming = await socket.ReceiveAsync(lifetime.Token); }
                catch (SocketException ex)
                {
                    log.LogWarning("UDP receive delayed ({Code})", ex.SocketErrorCode);
                    await Task.Delay(100, lifetime.Token);
                    continue;
                }
                if (incoming.Buffer.Length is < 1 or > 1200) continue;
                byte[] data = incoming.Buffer;
                IPEndPoint target;
                lock (m_Gate)
                {
                    var source = incoming.RemoteEndPoint;
                    // A rendezvous probe must never become payload on an existing link.
                    var key = data.Length == 32 ? Convert.ToHexString(data) : null;
                    if (key != null && m_Pending.TryGetValue(key, out var route))
                    {
                        if (m_Routes.ContainsKey(source)) continue;
                        m_Pending.Remove(key);
                        var pending = m_Peers[route];
                        pending.Endpoint = source;
                        m_Routes[source] = route;
                        data = pending.Proof;
                        target = source;
                    }
                    else
                    {
                        if (!m_Routes.TryGetValue(source, out route)) continue;
                        var peer = m_Peers[route];
                        if (key != null && data.AsSpan().SequenceEqual(peer.Probe)) continue;
                        if (route.Link.Spectator && !route.Server) continue;
                        if (!peer.Confirmed || peer.Until <= DateTimeOffset.UtcNow ||
                            !m_Peers.TryGetValue(new(route.Link, !route.Server), out var other) ||
                            !other.Confirmed || other.Until <= DateTimeOffset.UtcNow) continue;
                        target = other.Endpoint;
                    }
                }
                try { await socket.SendAsync(data, target, lifetime.Token); }
                catch (SocketException ex) { log.LogDebug("UDP delivery failed ({Code})", ex.SocketErrorCode); }
            }
        }
        finally { lifetime.Cancel(); await validator; }
    }

    private async Task Validate(CancellationToken token)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        while (await timer.WaitForNextTickAsync(token))
        {
            KeyValuePair<Route, Peer>[] peers;
            lock (m_Gate) peers = m_Peers.ToArray();
            foreach (var (route, peer) in peers)
            {
                bool live;
                lock (m_Gate) live = peer.Until > DateTimeOffset.UtcNow;
                if (live)
                {
                    try { if (await access.Resolve(route.Link, peer.Credential, token) != null) continue; }
                    catch (System.Data.Common.DbException ex)
                    {
                        // Revoke only this unverified lease. Never extend authorization on a failed lookup.
                        log.LogWarning("Relay authorization unavailable ({Code})", ex.ErrorCode);
                    }
                }
                lock (m_Gate)
                    if (m_Peers.GetValueOrDefault(route) == peer) Remove(route);
            }
        }
    }
}
