using System;
using System.Net.Http;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace UnityProfiler.AssetLifetime
{
    /// <summary>
    /// Non-blocking background Control + Data batch client communicating with `unity-profiler serve`.
    /// Never touches UnityEngine APIs off-thread; remote commands are enqueued onto `AssetLifetimeLedgerCore.TickSafePoint`.
    /// </summary>
    public sealed class AssetTrackerServerClient : IDisposable
    {
        private readonly AssetLifetimeLedgerCore _ledger;
        private readonly string _serverBaseUrl;
        private readonly string _platform;
        private readonly HttpClient _http;
        private readonly CancellationTokenSource _cts = new CancellationTokenSource();
        private Task _workerTask;

        public AssetTrackerServerClient(AssetLifetimeLedgerCore ledger, string serverBaseUrl, string platform = "UnityPlayer")
        {
            _ledger = ledger ?? throw new ArgumentNullException(nameof(ledger));
            _serverBaseUrl = (serverBaseUrl ?? "http://127.0.0.1:8080").TrimEnd('/');
            _platform = platform;
            _http = new HttpClient { Timeout = TimeSpan.FromSeconds(5) };
        }

        public void StartBackgroundTransport()
        {
            if (_workerTask != null) return;
            _workerTask = Task.Run(() => TransportLoopAsync(_cts.Token));
        }

        private async Task TransportLoopAsync(CancellationToken ct)
        {
            while (!ct.IsCancellationRequested)
            {
                try
                {
                    await SendHeartbeatAsync(ct).ConfigureAwait(false);

                    var sid = _ledger.ActiveSessionId;
                    if (!string.IsNullOrEmpty(sid))
                    {
                        var batch = _ledger.DrainBatchJson(512);
                        if (batch.Count > 0)
                        {
                            var markComplete = _ledger.State != AgentTraceState.Recording && _ledger.State != AgentTraceState.Starting;
                            var body = $"{{\"session_id\":\"{sid}\",\"mark_complete\":{(markComplete ? "true" : "false")},\"events\":[{string.Join(",", batch)}]}}";
                            using var content = new StringContent(body, Encoding.UTF8, "application/json");
                            await _http.PostAsync($"{_serverBaseUrl}/api/lifetime/ingest-batch", content, ct).ConfigureAwait(false);
                        }
                    }
                }
                catch
                {
                    // Transport errors never disrupt gameplay or block the main thread.
                }

                await Task.Delay(250, ct).ConfigureAwait(false);
            }
        }

        private async Task SendHeartbeatAsync(CancellationToken ct)
        {
            var activeSessionJson = string.IsNullOrEmpty(_ledger.ActiveSessionId) ? "null" : $"\"{_ledger.ActiveSessionId}\"";
            var hb = $"{{\"process_id\":\"{_ledger.ProcessId}\",\"project\":\"{_ledger.ProjectName}\",\"build_id\":\"{_ledger.BuildId}\",\"catalog_revision\":\"{_ledger.CatalogRevision}\",\"platform\":\"{_platform}\",\"sync_prerequisite\":\"{_ledger.SyncPrerequisite}\",\"policy_revision\":{_ledger.PolicyRevision},\"agent_state\":\"{_ledger.State}\",\"active_session_id\":{activeSessionJson},\"last_seq\":{_ledger.LastSeq},\"async_bypass_count\":{_ledger.AsyncBypassCount}}}";
            using var content = new StringContent(hb, Encoding.UTF8, "application/json");
            using var resp = await _http.PostAsync($"{_serverBaseUrl}/api/lifetime/heartbeat", content, ct).ConfigureAwait(false);
            if (!resp.IsSuccessStatusCode) return;

            var json = await resp.Content.ReadAsStringAsync().ConfigureAwait(false);
            ParsePendingCommands(json);
        }

        private void ParsePendingCommands(string json)
        {
            // Minimal allocation-light scan for `"method":"StartTrace"|"StopTrace"` in `pending_commands`
            if json.IndexOf("\"pending_commands\":[", StringComparison.Ordinal) < 0) return;
            if json.IndexOf("\"method\":\"StartTrace\"", StringComparison.Ordinal) >= 0)
            {
                var sid = ExtractJsonStringField(json, "session_id") ?? ("alt_" + DateTimeOffset.UtcNow.ToUnixTimeSeconds());
                var cid = ExtractJsonStringField(json, "command_id") ?? "cmd_start";
                _ledger.EnqueueRemoteCommand(cid, "StartTrace", sid);
            }
            if json.IndexOf("\"method\":\"StopTrace\"", StringComparison.Ordinal) >= 0)
            {
                var sid = ExtractJsonStringField(json, "session_id") ?? (_ledger.ActiveSessionId ?? "");
                var cid = ExtractJsonStringField(json, "command_id") ?? "cmd_stop";
                _ledger.EnqueueRemoteCommand(cid, "StopTrace", sid);
            }
        }

        private static string ExtractJsonStringField(string json, string key)
        {
            var needle = $"\"{key}\":\"";
            var idx = json.IndexOf(needle, StringComparison.Ordinal);
            if idx < 0) return null;
            var start = idx + needle.Length;
            var end = json.IndexOf('"', start);
            return end > start ? json.Substring(start, end - start) : null;
        }

        public void Dispose()
        {
            _cts.Cancel();
            _http.Dispose();
            _cts.Dispose();
        }
    }
}
