using EjoyFramework.Content;
using System.Net;

var builder = WebApplication.CreateBuilder(args);
var config = builder.Configuration;
EjoyFramework.Core.Utility.Json.SetJsonHelper(new ContentJson());
var release = new Release(config);
if (args is ["verify"]) return;

var app = builder.Build();
bool requireTls = config.GetValue<bool>("EJOY_PRODUCTION");
bool allowLan = config.GetValue<bool>("EJOY_ALLOW_HTTP");
app.MapMethods("/{**path}", ["GET", "HEAD"], (HttpContext context, string path) =>
{
    if (!context.Request.IsHttps && (requireTls || !allowLan &&
        (context.Connection.RemoteIpAddress is not { } ip || !IPAddress.IsLoopback(ip))))
        return Results.StatusCode(403);
    context.Response.Headers.XContentTypeOptions = "nosniff";
    return release.Get(path, context.Response);
});
app.Run();
