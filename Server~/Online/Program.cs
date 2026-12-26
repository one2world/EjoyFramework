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
bool approvals = production || config.GetValue<bool>("EJOY_APPROVALS");
bool outbox = config.GetValue<bool>("EJOY_OUTBOX");
var folder = config["EJOY_STATE"] ?? config["ArenaState"] ?? "state";
Directory.CreateDirectory(folder);
var database = await StorageSetup.Open(config, folder);
if (args.Length == 1 && args[0] is "migrate" or "import" or "verify" or "export" or "archive")
{
    await StorageSetup.Maintain(database, args[0], folder);
    return;
}
var policy = new DeploymentPolicy(config);
var identities = new IdentityProvider(config);
var store = new StateStore(folder, TimeProvider.System, database);
if (database != null) builder.Services.AddHostedService(_ => new Maintenance(store, outbox, _.GetRequiredService<ILogger<Maintenance>>()));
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
builder.Services.AddSingleton(sp => new DatagramRelay(relay, config, sp.GetRequiredService<ILogger<DatagramRelay>>()));
builder.Services.AddHostedService(sp => sp.GetRequiredService<DatagramRelay>());
using var userLimits = PartitionedRateLimiter.Create<Identity, string>(identity =>
    RateLimitPartition.GetFixedWindowLimiter(identity.Id, _ =>
        new FixedWindowRateLimiterOptions { PermitLimit = 60, Window = TimeSpan.FromSeconds(1) }));
var app = builder.Build();
var datagrams = app.Services.GetRequiredService<DatagramRelay>();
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
    if (context.Request.Method == "GET" && context.Request.Path == "/console" && config.GetValue<bool>("EJOY_CONSOLE"))
    {
        context.Response.Headers.ContentSecurityPolicy = "default-src 'none'; connect-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";
        context.Response.Headers.CacheControl = "no-store";
        context.Response.ContentType = "text/html; charset=utf-8";
        await context.Response.SendFileAsync(Path.Combine(AppContext.BaseDirectory, "Console.html"));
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
    bool charged = false;
    return await store.Run<IResult>(state =>
    {
        var user = identities.Authenticate(state, (string)context.Items["credential"], exchange);
        if (user == null) return Results.Unauthorized();
        if (role != user.Role) return Results.StatusCode(403);
        using var permit = !charged && production && role == Role.Player ? userLimits.AttemptAcquire(user) : null;
        if (permit is { IsAcquired: false }) return Results.StatusCode(429);
        charged = true;
        state.EnableOutbox = outbox;
        var matches = new MatchService(state);
        string path = context.Request.Path.Value;
        if (path is "/match" or "/server") matches.Sweep((role == Role.Server ? "server/" : "player/") + user.Id);
        if (!state.Persistent && path is "/social" or "/health" or "/roster" or "/match" or "/server")
        {
            new RosterService(state).Sweep();
            matches.Sweep();
        }
        var result = action(state, user);
        if (state.Dirty && role == Role.Publisher)
            state.Audit(user.Id, context.Request.Path, context.TraceIdentifier);
        if (state.Dirty && path == "/roster") matches.Sweep("player/" + user.Id);
        return Results.Json(result, StateStore.Json);
    }, context.RequestAborted);
}

app.MapPost("/exchange", (HttpContext c, AccountCommand command) =>
    Run(c, (s, u) => command.Action == "SignInBound" && command.Provider == u.Id
        ? identities.Manage(s, u.Id, command) : new { error = "Forbidden" }, Role.Broker));
app.MapPost("/proposals", (HttpContext c, ReviewCommand command) =>
    Run(c, (s, u) => s.Submit(u.Id, command), Role.Publisher));
app.MapPost("/review", (HttpContext c, ReviewCommand command) =>
    Run(c, (s, u) => s.Review(u.Id, command, identities.Players), Role.Operator));
app.MapPost("/admin", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => s.Inspect(command), role: Role.Operator));
app.MapPost("/outbox", (HttpContext c, DispatchCommand command) =>
    Run(c, (s, u) => s.Dispatch(command), role: Role.Operator));
app.MapPost("/accounts", (HttpContext c, AccountCommand command) =>
    Run(c, (s, u) => identities.Manage(s, u.Id, command), role: Role.Operator));
app.MapPost("/settle", (HttpContext c, Settlement command) =>
    Run(c, (s, u) =>
    {
        if (approvals) return new { error = "ApprovalRequired" };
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
    Run(c, (s, u) => new RosterService(s, c.Connection.RemoteIpAddress?.MapToIPv6().ToString() ?? "local").Execute(u.Id, command)));
app.MapPost("/match", (HttpContext c, MatchCommand command) =>
    Run(c, (s, u) => policy.Accepts(command)
        ? new MatchService(s).Player(u.Id, command, config["LanHosts:" + u.Id])
        : new { error = "Forbidden" }));
app.MapPost("/server", (HttpContext c, ServerCommand command) =>
    Run(c, (s, u) => !policy.Accepts(command) || (production && string.IsNullOrWhiteSpace(command.InstanceId))
        ? new { error = "Forbidden" }
        : new MatchService(s).Server(u.Id, command), role: Role.Server));
app.MapPost("/messages", (HttpContext c, MessageCommand command) =>
    Run(c, (s, u) => s.Message(u, command)));
app.MapGet("/events", (HttpContext c) => EventStream.Stream(c, store, identities, app.Lifetime.ApplicationStopping));
app.MapGet("/health", Task<IResult> (HttpContext c) => Run(c, (s, _) => new
{
    storage = database?.Metrics, requests = metrics.Snapshot(), memoryBytes = GC.GetTotalMemory(false),
    s.Schema, s.Version, groups = s.Storage?.Count("Groups") ?? s.Groups.Count, queued = s.Searches.Indexed("queued").Count(),
    active = s.Searches.Indexed("active").Count(t => t.Value.Status == SearchStatus.Playing),
    servers = s.Servers.Values.Count(x => x.Until > s.Now),
    retained = s.Storage?.Retained() ?? s.Inbox.Values.Sum(x => x.Count), pending = s.Storage?.Count("Outbox") ?? s.Outbox.Count
}, role: Role.Server));
app.MapPost("/live", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => new LiveOperations(s, identities.Players).Execute(u, command)));
app.MapPost("/publish", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => approvals && command.Action is "Schedule" or "SetConfig" or "Rollback" or "Deliver"
        ? new { error = "ApprovalRequired" }
        : new LiveOperations(s, identities.Players).Execute(u, command), role: Role.Publisher));
app.MapPost("/datagram", datagrams.Handle);
app.MapGet("/relay/{match}/{player}", (HttpContext c, string match, string player) =>
    relay.Accept(c, match, player, app.Lifetime.ApplicationStopping));
app.Run();
