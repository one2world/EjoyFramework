using System.Text.Json;
using System.Text.RegularExpressions;
using EjoyFramework.Online;

var builder = WebApplication.CreateBuilder(args);
builder.WebHost.ConfigureKestrel(options => options.Limits.MaxRequestBodySize = 2048);
var config = builder.Configuration;
var accounts = JsonSerializer.Deserialize<Dictionary<string, string>>(
    config["EJOY_ACCOUNTS"] ?? config["ARENA_ACCOUNTS"] ?? "{}");
if (accounts == null || accounts.Count == 0 ||
    accounts.Any(p => !Regex.IsMatch(p.Key, @"\A[A-Za-z0-9_-]{1,64}\z") ||
        string.IsNullOrWhiteSpace(p.Value) || p.Value.Length < 32 || p.Value.Any(char.IsWhiteSpace)) ||
    accounts.Values.Distinct().Count() != accounts.Count)
    throw new InvalidOperationException("Configure EJOY_ACCOUNTS with distinct test credentials.");

var identities = accounts.ToDictionary(pair => "Bearer " + pair.Value, pair => pair.Key);
var folder = config["EJOY_STATE"] ?? config["ArenaState"] ?? "state";
Directory.CreateDirectory(folder);
using var owner = new FileStream(Path.Combine(folder, ".owner"), FileMode.OpenOrCreate,
    FileAccess.ReadWrite, FileShare.None);
var social = new SocialService(accounts.Keys, new FriendshipStore(folder), TimeProvider.System);
var rosters = new RosterService(TimeProvider.System);
builder.Services.ConfigureHttpJsonOptions(options =>
    options.SerializerOptions.Converters.Add(new System.Text.Json.Serialization.JsonStringEnumConverter()));
var app = builder.Build();
app.Use(async (context, next) =>
{
    if (!context.Request.IsHttps && (context.Connection.RemoteIpAddress is not { } remote ||
        !System.Net.IPAddress.IsLoopback(remote)))
    {
        context.Response.StatusCode = StatusCodes.Status403Forbidden;
        return;
    }
    if (!identities.TryGetValue(context.Request.Headers.Authorization.ToString(), out string player))
    {
        context.Response.StatusCode = StatusCodes.Status401Unauthorized;
        return;
    }
    context.Items["player"] = player;
    context.Response.Headers.CacheControl = "no-store";
    await next();
});
app.MapPost("/social", (HttpContext context, SocialCommand command) =>
    social.Execute((string)context.Items["player"], command));
app.MapPost("/roster", (HttpContext context, RosterCommand command) =>
    rosters.Execute((string)context.Items["player"], command));
app.Run();
