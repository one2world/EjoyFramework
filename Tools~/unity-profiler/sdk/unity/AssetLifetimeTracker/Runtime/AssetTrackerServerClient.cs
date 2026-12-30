using System;
using System.Net.Http;
using System.Text;
using System.IO;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Threading;
using System.Threading.Tasks;

namespace UnityProfiler.AssetLifetime
{
    /// <summary>
    /// Control + Data batch client communicating with `unity-profiler serve`.
    /// Supports both background non-blocking streaming AND deterministic synchronous/awaitable flush for automated verification.
    /// </summary>
    public sealed class AssetTrackerServerClient : IDisposable
    {
        private readonly AssetLifetimeLedgerCore _ledger;
        private readonly string _serverBaseUrl;
        private readonly string _platform;
        private readonly HttpClient _http;
        private readonly CancellationTokenSource _cts = new CancellationTokenSource();
        private Task _workerTask;

        public string ServerBaseUrl => _serverBaseUrl;

        public AssetTrackerServerClient(AssetLifetimeLedgerCore ledger, string serverBaseUrl, string platform = "UnityPlayer")
        {
            _ledger = ledger ?? throw new ArgumentNullException(nameof(ledger));
            _serverBaseUrl = (serverBaseUrl ?? "http://127.0.0.1:8080").TrimEnd('/');
            _platform = platform ?? "UnityPlayer";
            _http = new HttpClient(new HttpClientHandler { UseCookies = false, AllowAutoRedirect = false }) { Timeout = TimeSpan.FromSeconds(8) };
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
                    await FlushPendingBatchesAsync(ct).ConfigureAwait(false);
                }
                catch
                {
                    // Transport errors never disrupt gameplay or block the main thread.
                }

                try { await Task.Delay(250, ct).ConfigureAwait(false); }
                catch (OperationCanceledException) { break; }
            }
        }

        public async Task<bool> SendHeartbeatAsync(CancellationToken ct = default)
        {
            string hb;
            lock (_ledger.SyncRoot)
            {
                var activeSessionJson = string.IsNullOrEmpty(_ledger.ActiveSessionId)
                ? "null"
                : $"\"{AssetLifetimeLedgerCore.Escape(_ledger.ActiveSessionId)}\"";
                hb = $"{{\"process_id\":\"{AssetLifetimeLedgerCore.Escape(_ledger.ProcessId)}\",\"project\":\"{AssetLifetimeLedgerCore.Escape(_ledger.ProjectName)}\",\"build_id\":\"{AssetLifetimeLedgerCore.Escape(_ledger.BuildId)}\",\"catalog_revision\":\"{AssetLifetimeLedgerCore.Escape(_ledger.CatalogRevision)}\",\"platform\":\"{AssetLifetimeLedgerCore.Escape(_platform)}\",\"sync_prerequisite\":\"{_ledger.SyncPrerequisite}\",\"policy_revision\":{_ledger.PolicyRevision},\"agent_state\":\"{_ledger.State}\",\"active_session_id\":{activeSessionJson},\"last_seq\":{_ledger.LastSeq},\"async_bypass_count\":{_ledger.AsyncBypassCount}}}";

            }
            using var content = new StringContent(hb, Encoding.UTF8, "application/json");
            using var resp = await _http.PostAsync($"{_serverBaseUrl}/api/lifetime/heartbeat", content, ct).ConfigureAwait(false);
            if (!resp.IsSuccessStatusCode) return false;

            var json = await resp.Content.ReadAsStringAsync().ConfigureAwait(false);
            ParsePendingCommands(json);
            return true;
        }

        /// <summary>
        /// Registers the process with the server, requests `StartTrace` (validating sync prerequisite on the server),
        /// and activates recording on the local ledger at `frameId`.
        /// </summary>
        public async Task<(bool Accepted, string ErrorOrMessage)> RequestAndBeginSessionAsync(
            string sessionId,
            string sceneLabel,
            uint frameId,
            CancellationToken ct = default)
        {
            await SendHeartbeatAsync(ct);

            var cmdId = "cmd_start_" + Guid.NewGuid().ToString("N").Substring(0, 8);
            var reqBody = $"{{\"process_id\":\"{AssetLifetimeLedgerCore.Escape(_ledger.ProcessId)}\",\"command_id\":\"{cmdId}\",\"session_id\":\"{AssetLifetimeLedgerCore.Escape(sessionId)}\",\"scene_label\":\"{AssetLifetimeLedgerCore.Escape(sceneLabel ?? "LiveSession")}\"}}";
            using var content = new StringContent(reqBody, Encoding.UTF8, "application/json");
            using var resp = await _http.PostAsync($"{_serverBaseUrl}/api/lifetime/start", content, ct);
            var text = await resp.Content.ReadAsStringAsync();
            if (!resp.IsSuccessStatusCode)
            {
                return (false, text);
            }

            // Drain any pending StartTrace command queued by the server and activate deterministically
            await SendHeartbeatAsync(ct);
            _ledger.BeginRecordingAtSafePoint(sessionId, frameId);
            return (true, text);
        }

        /// <summary>
        /// Flushes all buffered trace batches for the active session to `/api/lifetime/ingest-batch`.
        /// </summary>
        public async Task<int> FlushPendingBatchesAsync(CancellationToken ct = default)
        {
            await _upload.WaitAsync(ct).ConfigureAwait(false);
            try { return await FlushCoreAsync(ct).ConfigureAwait(false); }
            finally { _upload.Release(); }
        }

        private readonly SemaphoreSlim _upload = new SemaphoreSlim(1, 1);

        private async Task<int> FlushCoreAsync(CancellationToken ct)
        {
            string sid, captured;
            lock (_ledger.SyncRoot)
            {
                sid = _ledger.ActiveSessionId;
                captured = _ledger.CaptureStartedUtc;
            }
            if (string.IsNullOrEmpty(sid)) return 0;

            int totalSent = 0;
            while (true)
            {
                var batch = _ledger.PrepareUpload(512, out bool sessionFinished);
                if (batch.Count == 0 && !sessionFinished) break;

                var body = $"{{\"session_id\":\"{AssetLifetimeLedgerCore.Escape(sid)}\",\"captured_at_utc\":\"{captured}\",\"mark_complete\":{(sessionFinished ? "true" : "false")},\"events\":[{string.Join(",", batch)}]}}";
                using var content = new StringContent(body, Encoding.UTF8, "application/json");
                using var resp = await _http.PostAsync($"{_serverBaseUrl}/api/lifetime/ingest-batch", content, ct).ConfigureAwait(false);
                resp.EnsureSuccessStatusCode();
                _ledger.AcknowledgeUpload(batch);
                totalSent += batch.Count;

                if (sessionFinished || batch.Count == 0) break;
            }
            return totalSent;
        }

        /// <summary>
        /// Stops recording at a main-thread safe point and flushes all remaining chunks (`mark_complete: true`) to the server.
        /// </summary>
        public async Task<int> StopAndFlushSessionAsync(uint frameId, string stopLabel = null, CancellationToken ct = default)
        {
            var sid = _ledger.ActiveSessionId;
            _ledger.EndRecordingAtSafePoint(frameId, stopLabel);
            int sent = await FlushPendingBatchesAsync(ct).ConfigureAwait(false);
            if (!string.IsNullOrEmpty(sid))
            {
                var cmdId = "cmd_stop_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var stopBody = $"{{\"process_id\":\"{AssetLifetimeLedgerCore.Escape(_ledger.ProcessId)}\",\"command_id\":\"{cmdId}\",\"session_id\":\"{AssetLifetimeLedgerCore.Escape(sid)}\"}}";
                using var content = new StringContent(stopBody, Encoding.UTF8, "application/json");
                await _http.PostAsync($"{_serverBaseUrl}/api/lifetime/stop", content, ct).ConfigureAwait(false);
            }
            await SendHeartbeatAsync(ct).ConfigureAwait(false);
            return sent;
        }

        /// <summary>
        /// Downloads the portable `.alt.json` archive from the server for offline CI archiving.
        /// </summary>
        public async Task<string> ExportPortableArchiveJsonAsync(string sessionId, CancellationToken ct = default)
        {
            using var resp = await _http.GetAsync($"{_serverBaseUrl}/api/lifetime/export?kind=alt&id={Uri.EscapeDataString(sessionId)}", ct).ConfigureAwait(false);
            resp.EnsureSuccessStatusCode();
            return await resp.Content.ReadAsStringAsync().ConfigureAwait(false);
        }

        [DataContract]
        private sealed class Heartbeat
        {
            [DataMember(Name = "pending_commands")] public Command[] Commands { get; set; }
        }
        [DataContract]
        private sealed class Command
        {
            [DataMember(Name = "command_id")] public string Id { get; set; }
            [DataMember(Name = "method")] public string Method { get; set; }
            [DataMember(Name = "session_id")] public string Session { get; set; }
            [DataMember(Name = "payload")] public Payload Data { get; set; }
        }
        [DataContract]
        private sealed class Payload
        {
            [DataMember(Name = "label")] public string Label { get; set; }
        }

        private void ParsePendingCommands(string json)
        {
            using var stream = new MemoryStream(Encoding.UTF8.GetBytes(json));
            var reply = (Heartbeat)new DataContractJsonSerializer(typeof(Heartbeat)).ReadObject(stream);
            if (reply?.Commands == null) return;
            foreach (var command in reply.Commands)
            {
                if (string.IsNullOrEmpty(command?.Id) || string.IsNullOrEmpty(command.Session)) continue;
                if (command.Method == "StartTrace" || command.Method == "StopTrace" || command.Method == "InsertMarker")
                    _ledger.EnqueueRemoteCommand(command.Id, command.Method, command.Session, command.Data?.Label);
            }
        }

        public void Dispose()
        {
            _cts.Cancel();
            _http.Dispose();
            _cts.Dispose();
        }
    }
}
