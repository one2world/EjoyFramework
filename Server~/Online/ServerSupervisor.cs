using System.Diagnostics;

namespace EjoyFramework.Online;

/// <summary>Only locally configured executables. Children never inherit the host account database.</summary>
internal sealed class ServerSupervisor(IConfiguration configuration, ILogger<ServerSupervisor> log) : BackgroundService
{
    protected override Task ExecuteAsync(CancellationToken stoppingToken)
    {
        var workers = configuration.GetSection("Workers").GetChildren().ToArray();
        if (workers.Length > 64) throw new InvalidOperationException("Too many configured game servers.");
        return Task.WhenAll(workers.Select(worker => Supervise(worker, stoppingToken)));
    }

    private async Task Supervise(IConfigurationSection worker, CancellationToken token)
    {
        string path = worker["Executable"];
        if (string.IsNullOrWhiteSpace(path) || !Path.IsPathFullyQualified(path) || !File.Exists(path))
            throw new InvalidOperationException("Game server executable must be an existing absolute path.");
        var start = new ProcessStartInfo(path) { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(path) };
        start.Environment.Clear();
        foreach (string key in new[] { "PATH", "HOME", "DOTNET_ROOT", "SystemRoot", "TEMP", "TMPDIR" })
            if (Environment.GetEnvironmentVariable(key) is string value) start.Environment[key] = value;
        foreach (var item in worker.GetSection("Environment").GetChildren()) start.Environment[item.Key] = item.Value;
        foreach (var argument in worker.GetSection("Arguments").GetChildren()) start.ArgumentList.Add(argument.Value);
        int delay = 1;
        while (!token.IsCancellationRequested)
        {
            start.Environment["EJOY_INSTANCE_ID"] = Guid.NewGuid().ToString("N");
            using var process = Process.Start(start) ?? throw new InvalidOperationException("Failed to start game server.");
            log.LogInformation("Started worker {Worker} with PID {Pid}", worker.Key, process.Id);
            long began = Stopwatch.GetTimestamp();
            try { await process.WaitForExitAsync(token); }
            catch (OperationCanceledException) when (token.IsCancellationRequested)
            {
                if (!process.HasExited) process.Kill(entireProcessTree: true);
                await process.WaitForExitAsync();
                return;
            }
            log.LogWarning("Worker {Worker} exited with {Code}", worker.Key, process.ExitCode);
            if (Stopwatch.GetElapsedTime(began) > TimeSpan.FromMinutes(1)) delay = 1;
            await Task.Delay(TimeSpan.FromSeconds(delay), token);
            delay = Math.Min(30, delay * 2);
        }
    }
}
