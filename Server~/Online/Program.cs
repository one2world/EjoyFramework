using EjoyFramework.Online;
using System.Threading.RateLimiting;
using Microsoft.AspNetCore.RateLimiting;

if (args is ["agent"])
{
    var node = Host.CreateApplicationBuilder();
    node.Services.AddHostedService<ServerSupervisor>();
    await node.Build().RunAsync();
    return;
}

var builder = WebApplication.CreateBuilder(args);
builder.WebHost.ConfigureKestrel(options => options.Limits.MaxRequestBodySize = 64 * 1024);
var config = builder.Configuration;
bool production = config.GetValue<bool>("EJOY_PRODUCTION");
bool outbox = config.GetValue<bool>("EJOY_OUTBOX");
var folder = config["EJOY_STATE"] ?? config["ArenaState"] ?? "state";
Directory.CreateDirectory(folder);
var database = await StorageSetup.Open(config, folder);
if (args.Length == 1 && args[0] is "migrate" or "import" or "verify" or "export")
{
    await StorageSetup.Maintain(database, args[0], folder);
    return;
}
var identities = new IdentityProvider(config);
var store = new StateStore(folder, TimeProvider.System, database);
using var instance = new PresenceHost(folder);
builder.Services.AddHostedService<ServerSupervisor>();
builder.Services.AddRateLimiter(options =>
{
    options.RejectionStatusCode = StatusCodes.Status429TooManyRequests;
    options.GlobalLimiter = PartitionedRateLimiter.Create<HttpContext, string>(context =>
        RateLimitPartition.GetFixedWindowLimiter(context.Connection.RemoteIpAddress?.ToString() ?? "local",
            _ => new FixedWindowRateLimiterOptions { PermitLimit = 256, Window = TimeSpan.FromSeconds(1) }));
});
var relay = new MatchRelay(store, identities);
var datagrams = new DatagramRelay(relay, config);
builder.Services.AddHostedService(_ => datagrams);
using var userLimits = PartitionedRateLimiter.Create<Identity, string>(identity =>
    RateLimitPartition.GetFixedWindowLimiter(identity.Id, _ =>
        new FixedWindowRateLimiterOptions { PermitLimit = 60, Window = TimeSpan.FromSeconds(1) }));
var app = builder.Build();
var metrics = new RequestMetrics();
app.Use(metrics.Measure);
app.UseRateLimiter();
app.UseWebSockets();

app.Use(async (context, next) =>
{
    if (!context.Request.IsHttps && (production || context.Connection.RemoteIpAddress is not { } remote ||
        !System.Net.IPAddress.IsLoopback(remote)))
    {
        context.Response.StatusCode = StatusCodes.Status403Forbidden;
        return;
    }
    string header = context.Request.Headers.Authorization.ToString();
    if (!header.StartsWith("Bearer ", StringComparison.Ordinal))
    {
        context.Response.StatusCode = StatusCodes.Status401Unauthorized;
        return;
    }
    context.Items["credential"] = OnlineState.Digest(header[7..]);
    context.Response.Headers.CacheControl = "no-store";
    try { await next(); }
    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Data.Common.DbException)
    {
        if (context.Response.HasStarted) throw;
        context.Response.StatusCode = StatusCodes.Status503ServiceUnavailable;
        await context.Response.WriteAsJsonAsync(new { error = "Unavailable" });
    }
});

async Task<IResult> Run(HttpContext context, Func<OnlineState, Identity, object> action,
    Role role = Role.Player, bool exchange = false)
{
    return await store.Run<IResult>(state =>
    {
        var user = identities.Authenticate(state, (string)context.Items["credential"], exchange);
        if (user == null) return Results.Unauthorized();
        if (role != user.Role) return Results.StatusCode(403);
        using var permit = production && role == Role.Player ? userLimits.AttemptAcquire(user) : null;
        if (permit is { IsAcquired: false }) return Results.StatusCode(429);
        state.EnableOutbox = outbox;
        var matches = new MatchService(state);
        bool lobby = context.Request.Path.Value is "/roster" or "/match" or "/server" or "/social" or "/health";
        if (lobby)
        {
            matches.Sweep();
            new RosterService(state).Sweep();
            matches.Sweep();
        }
        var result = action(state, user);
        if (state.Dirty && role == Role.Publisher)
            state.Audit(user.Id, context.Request.Path, context.TraceIdentifier);
        if (lobby && state.Dirty) matches.Sweep();
        return Results.Json(result, StateStore.Json);
    }, context.RequestAborted);
}

app.MapPost("/admin", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => s.Inspect(command), role: Role.Operator));
app.MapPost("/outbox", (HttpContext c, DispatchCommand command) =>
    Run(c, (s, u) => s.Dispatch(command), role: Role.Operator));
app.MapPost("/accounts", (HttpContext c, AccountCommand command) =>
    Run(c, (s, u) => identities.Manage(s, u.Id, command), role: Role.Operator));
app.MapPost("/settle", (HttpContext c, Settlement command) =>
    Run(c, (s, u) =>
    {
        if (!s.Known(identities.Players, command.Target)) return new { error = "NotFound" };
        if (command.OperationId?.StartsWith("mail:", StringComparison.Ordinal) == true) return new { error = "Forbidden" };
        var (error, receipt) = s.Settle(u.Id, command);
        return new { error, receipt };
    }, role: Role.Publisher));
app.MapPost("/assets", (HttpContext c, LiveCommand command) => Run(c, (s, u) => s.Balance(u.Id, command.Key)));
app.MapPost("/session", (HttpContext c, SessionCommand command) =>
    Run(c, (s, u) => identities.Execute(s, u, command), exchange: true));
app.MapPost("/social", async (HttpContext c, SocialCommand command) =>
{
    try { return await Run(c, (s, u) => new SocialService(s, identities.Players, instance).Execute(u, command)); }
    catch (Exception e) when (e is IOException or UnauthorizedAccessException)
    {
        // Return the last committed state for legacy clients after a failed write.
        return await store.Run<IResult>(s =>
        {
            var user = identities.Authenticate(s, (string)c.Items["credential"], false);
            if (user?.Role != Role.Player) return Results.Unauthorized();
            return Results.Json(new SocialService(s, identities.Players, instance).Snapshot(user.Id, command,
                EjoyFramework.GamePlay.Matchmaking.OnlineError.Unavailable), StateStore.Json);
        }, c.RequestAborted);
    }
});
app.MapPost("/roster", (HttpContext c, RosterCommand command) =>
    Run(c, (s, u) => new RosterService(s).Execute(u.Id, command)));
app.MapPost("/match", (HttpContext c, MatchCommand command) =>
    Run(c, (s, u) => new MatchService(s).Player(u.Id, command, config["LanHosts:" + u.Id])));
app.MapPost("/server", (HttpContext c, ServerCommand command) =>
    Run(c, (s, u) => production && string.IsNullOrWhiteSpace(command.InstanceId) ? new { error = "Forbidden" } : new MatchService(s).Server(u.Id, command), role: Role.Server));
app.MapPost("/messages", (HttpContext c, MessageCommand command) =>
    Run(c, (s, u) => s.Message(u, command)));
app.MapGet("/events", (HttpContext c) => EventStream.Stream(c, store, identities, app.Lifetime.ApplicationStopping));
app.MapGet("/health", Task<IResult> (HttpContext c) => Run(c, (s, _) => new
{
    requests = metrics.Snapshot(), memoryBytes = GC.GetTotalMemory(false),
    s.Schema, s.Version, groups = s.Groups.Count, queued = s.Searches.Values.Count(t => t.Status == SearchStatus.Queued),
    active = s.Searches.Values.Count(t => t.Status == SearchStatus.Playing),
    servers = s.Servers.Values.Count(x => x.Until > s.Now), retained = s.Inbox.Values.Sum(x => x.Count), pending = s.Outbox.Count
}, role: Role.Server));
app.MapPost("/live", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => new LiveOperations(s, identities.Players).Execute(u, command)));
app.MapPost("/publish", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => new LiveOperations(s, identities.Players).Execute(u, command), role: Role.Publisher));
app.MapPost("/datagram", datagrams.Handle);
app.MapGet("/relay/{match}/{player}", (HttpContext c, string match, string player) =>
    relay.Accept(c, match, player, app.Lifetime.ApplicationStopping));
app.Run();
