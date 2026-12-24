using System.Diagnostics;
using System.Net.Http.Json;
using System.Security.Cryptography;
using System.Text.Json;

if (args is ["ranking"])
{
    using var snapshots = new EjoyFramework.Online.RankingSnapshots(500_000);
    foreach (var count in new[] { 1000, 10000, 100000 })
    {
        var scores = Enumerable.Range(0, count).ToDictionary(i => i.ToString(), i => (long)(i % 99));
        var revision = Guid.NewGuid();
        long rankingStart = Stopwatch.GetTimestamp();
        snapshots.Build(revision, scores);
        double buildMs = Stopwatch.GetElapsedTime(rankingStart).TotalMilliseconds;
        void ReadPage()
        {
            if (!snapshots.TryRead(revision, out var snapshot) ||
                EjoyFramework.Online.RankingSnapshots.Page(snapshot, 0, 10).Length != 10)
                throw new InvalidOperationException("Ranking snapshot miss");
        }
        ReadPage();
        rankingStart = Stopwatch.GetTimestamp();
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 10000; i++) ReadPage();
        long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Console.WriteLine($"rows={count} buildMs={buildMs:F3} warmBytes={allocated / 10000} warmUs={Stopwatch.GetElapsedTime(rankingStart).TotalMicroseconds / 10000:F3}");
    }
    return;
}

// Local only. Launch a dedicated host with an isolated state directory, accounts and scope.
if (args.Length != 4 || !int.TryParse(args[0], out var players) || players is < 1 or > 100000 ||
    !int.TryParse(args[1], out var rounds) || rounds < 1 || !int.TryParse(args[2], out var rate) || rate is < 1 or > 220 ||
    !int.TryParse(args[3], out var concurrency) || concurrency is < 1 or > 256)
    throw new ArgumentException("Expected players rounds requestsPerSecond concurrency.");
var folder = Directory.CreateTempSubdirectory();
var accounts = Enumerable.Range(1, players).ToDictionary(i => "bot" + i, _ => Convert.ToHexString(RandomNumberGenerator.GetBytes(32)));
var tokens = new string[players];
string accountFile = Path.Combine(folder.FullName, "accounts.json");
File.WriteAllText(accountFile, JsonSerializer.Serialize(accounts));
var dll = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "../../../../Online/bin/Release/net8.0/EjoyFramework.Online.dll"));
var start = new ProcessStartInfo("dotnet") { WorkingDirectory = folder.FullName, RedirectStandardOutput = true };
start.ArgumentList.Add(dll);
start.Environment.Clear();
foreach (string key in new[] { "HOME", "PATH", "DOTNET_ROOT", "SystemRoot", "TEMP", "TMPDIR", "EJOY_DATABASE" })
    if (Environment.GetEnvironmentVariable(key) is string value) start.Environment[key] = value;
start.Environment["EJOY_STORAGE"] = start.Environment.ContainsKey("EJOY_DATABASE") ? "postgres" : "sqlite";
start.Environment["EJOY_SCOPE"] = "load_" + Guid.NewGuid().ToString("N");
start.Environment["EJOY_ACCOUNTS_FILE"] = accountFile;
start.Environment["ASPNETCORE_URLS"] = "http://127.0.0.1:0";
start.Environment["Logging__LogLevel__Default"] = "Warning";
start.Environment["Logging__LogLevel__Microsoft.Hosting.Lifetime"] = "Information";
using var host = Process.Start(start);
try
{
    using var client = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false });
    using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(30));
    while (client.BaseAddress == null)
    {
        string line = await host.StandardOutput.ReadLineAsync(timeout.Token) ?? throw new IOException("Host failed.");
        int index = line.IndexOf("http://127.0.0.1:", StringComparison.Ordinal);
        if (index >= 0) client.BaseAddress = new Uri(line[index..]);
    }
    // Drain the same stream to prevent subprocess logging backpressure.
    _ = host.StandardOutput.BaseStream.CopyToAsync(Stream.Null);
    var keys = accounts.Values.ToArray();
    var routes = new[] { ("messages", "Read"), ("social", "sync"), ("assets", "Balance"), ("session", "Devices") };
    var options = new ParallelOptions { MaxDegreeOfParallelism = concurrency };
    var gate = new SemaphoreSlim(1);
    long next = Stopwatch.GetTimestamp();
    for (int round = 0; round <= rounds; round++)
    {
        var clock = Stopwatch.StartNew();
        var sample = new double[players];
        await Parallel.ForAsync(0, players, options, async (i, ct) =>
        {
            var (route, action) = round == 0 ? ("session", "Login") : routes[(i + round) % routes.Length];
            using var request = new HttpRequestMessage(HttpMethod.Post, route);
            request.Headers.Authorization = new("Bearer", round == 0 ? keys[i] : tokens[i]);
            request.Content = JsonContent.Create(new { action, device = "sim" });
            await gate.WaitAsync(ct);
            long now = Stopwatch.GetTimestamp();
            long due = Math.Max(now, next);
            next = due + Stopwatch.Frequency / rate;
            gate.Release();
            if (due > now) await Task.Delay(Stopwatch.GetElapsedTime(now, due), ct);
            long began = Stopwatch.GetTimestamp();
            using var response = await client.SendAsync(request, ct);
            response.EnsureSuccessStatusCode();
            var result = await response.Content.ReadFromJsonAsync<JsonElement>(ct);
            if (result.TryGetProperty("error", out var error) && error.GetString() != "None")
                throw new InvalidDataException(route + ": " + error.GetString());
            if (round == 0) tokens[i] = result.GetProperty("token").GetString();
            sample[i] = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        });
        Array.Sort(sample);
        double P(double p) => sample[(int)((players - 1) * p)];
        Console.WriteLine(JsonSerializer.Serialize(new { round, players, concurrency,
            rps = players / clock.Elapsed.TotalSeconds, p50Ms = P(.5), p95Ms = P(.95), p99Ms = P(.99),
            rssBytes = host.WorkingSet64 }));
        host.Refresh();
    }
}
finally
{
    if (!host.HasExited) host.Kill(true);
    await host.WaitForExitAsync();
    folder.Delete(true);
}
