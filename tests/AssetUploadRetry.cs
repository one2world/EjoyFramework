using System;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Threading.Tasks;
using System.Text.Json;
using UnityProfiler.AssetLifetime;

class AssetUploadRetry
{
    static async Task Main()
    {
        var ledger = new AssetLifetimeLedgerCore("test", "build", "rev");
        var port = new System.Net.Sockets.TcpListener(IPAddress.Loopback, 0);
        port.Start();
        var url = "http://" + port.LocalEndpoint + "/";
        port.Stop();
        using var server = new HttpListener();
        server.Prefixes.Add(url);
        server.Start();
        using var client = new AssetTrackerServerClient(ledger, url);
        var responder = Task.Run(async () => {
            string original = null;
            for (int i=0; i<3; ++i)
            {
                var req = await server.GetContextAsync();
                var body = await new StreamReader(req.Request.InputStream).ReadToEndAsync();
                if (i==0) {
                    var reply = new {pending_commands = new[]{
                        new {method="StartTrace", command_id="one", session_id="test", payload=new { label="" }},
                        new {method="InsertMarker", command_id="two", session_id="test", payload=new { label="a\"b\u0001" }}
                    }};
                    var bytes = JsonSerializer.SerializeToUtf8Bytes(reply, new JsonSerializerOptions { WriteIndented=true });
                    await req.Response.OutputStream.WriteAsync(bytes);
                } else if (i==1) {
                    original=body;
                    req.Response.StatusCode=503;
                } else {
                    using var json=JsonDocument.Parse(body);
                    var root=json.RootElement;
                    if (original!=body || !root.GetProperty("mark_complete").GetBoolean() ||
                        root.GetProperty("events")[1].GetProperty("payload").GetProperty("label").GetString()!="a\"b\u0001")
                        throw new Exception("Retry lost original payload");
                }
                req.Response.Close();
            }
        });
        await client.SendHeartbeatAsync();
        ledger.TickSafePoint(1);
        ledger.EndRecordingAtSafePoint(2);
        try { await client.FlushPendingBatchesAsync(); throw new Exception("Expected error"); }
        catch (HttpRequestException) {}
        if (ledger.BufferedEventCount!=3 || ledger.ActiveSessionId!="test") throw new Exception("Premature ACK");
        await Task.WhenAll(client.FlushPendingBatchesAsync(),client.FlushPendingBatchesAsync(),responder);
        if (ledger.ActiveSessionId!=null || ledger.BufferedEventCount!=0) throw new Exception("Incomplete ACK");
        Console.WriteLine("PASS: escaped commands, failed final batch, exact retry, concurrent flush");
    }
}
