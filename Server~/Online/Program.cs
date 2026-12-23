using EjoyFramework.Online;
using System.Threading.RateLimiting;
using Microsoft.AspNetCore.RateLimiting;

var builder = WebApplication.CreateBuilder(args);
builder.WebHost.ConfigureKestrel(options => options.Limits.MaxRequestBodySize = 64 * 1024);
var config = builder.Configuration;
var identities = new IdentityProvider(config);
var folder = config["EJOY_STATE"] ?? config["ArenaState"] ?? "state";
Directory.CreateDirectory(folder);
var store = new StateStore(folder, TimeProvider.System);
using var instance = new PresenceHost(folder);
builder.Services.AddHostedService<ServerSupervisor>();
builder.Services.AddRateLimiter(options =>
{
    options.RejectionStatusCode = StatusCodes.Status429TooManyRequests;
    options.GlobalLimiter = PartitionedRateLimiter.Create<HttpContext, string>(context =>
        RateLimitPartition.GetFixedWindowLimiter(context.Connection.RemoteIpAddress?.ToString() ?? "local",
            _ => new FixedWindowRateLimiterOptions { PermitLimit = 256, Window = TimeSpan.FromSeconds(1) }));
});
var app = builder.Build();
app.UseRateLimiter();
app.UseWebSockets();

app.Use(async (context, next) =>
{
    if (!context.Request.IsHttps && (context.Connection.RemoteIpAddress is not { } remote ||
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
    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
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
        var matches = new MatchService(state);
        matches.Sweep();
        new RosterService(state).Sweep();
        matches.Sweep();
        var result = action(state, user);
        if (state.Dirty) matches.Sweep();
        return Results.Json(result, StateStore.Json);
    }, context.RequestAborted);
}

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
    Run(c, (s, u) => new MatchService(s).Player(u.Id, command)));
app.MapPost("/server", (HttpContext c, ServerCommand command) =>
    Run(c, (s, u) => new MatchService(s).Server(u.Id, command), role: Role.Server));
app.MapPost("/messages", (HttpContext c, MessageCommand command) =>
    Run(c, (s, u) => s.Message(u.Id, command)));
app.MapGet("/events", (HttpContext c) => EventStream.Stream(c, store, identities, app.Lifetime.ApplicationStopping));
app.MapGet("/health", Task<IResult> (HttpContext c) => Run(c, (s, _) => new
{
    s.Schema, s.Version, groups = s.Groups.Count, queued = s.Searches.Values.Count(t => t.Status == SearchStatus.Queued),
    active = s.Searches.Values.Count(t => t.Status == SearchStatus.Playing),
    servers = s.Servers.Values.Count(x => x.Until > s.Now), pending = s.Inbox.Values.Sum(x => x.Count)
}, role: Role.Server));
app.MapPost("/live", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => new LiveOperations(s, identities.Players).Execute(u, command)));
app.MapPost("/publish", (HttpContext c, LiveCommand command) =>
    Run(c, (s, u) => new LiveOperations(s, identities.Players).Execute(u, command), role: Role.Publisher));
var relay = new MatchRelay(store, identities);
app.MapGet("/relay/{match}/{player}", (HttpContext c, string match, string player) =>
    relay.Accept(c, match, player, app.Lifetime.ApplicationStopping));
app.Run();
