using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Threading;

namespace UnityProfiler.AssetLifetime
{
    public enum UnloadStage { None, UnloadEligible, UnloadScheduled, UnloadBegin, UnloadEnd }

    /// <summary>
    /// Core zero-retention causal ledger &amp; bounded event ring buffer.
    /// Prerequisite: The integrating project's ResourceManager satisfies synchronous cold-loading boundaries;
    /// this SDK NEVER alters asset loading, NEVER holds UnityEngine.Object references, and NEVER triggers GC/unloads.
    /// </summary>
    public sealed class AssetLifetimeLedgerCore
    {
        private readonly object _gate = new object();
        internal object SyncRoot => _gate;
        private List<string> _pendingUpload;
        private bool _pendingFinal;
        private readonly Stopwatch _clock = Stopwatch.StartNew();
        private readonly Queue<string> _eventJsonRing;
        private readonly Queue<(string CmdId, string Method, string SessionId, string Label)> _safePointCommands =
            new Queue<(string, string, string, string)>();
        private readonly Dictionary<ulong, (string File, string Function, uint Line)> _callsites =
            new Dictionary<ulong, (string, string, uint)>();
        private readonly int _maxBufferedEvents;

        private ulong _nextSeq;
        private ulong _nextId = 1000;
        private uint _currentFrameId;
        private bool _overflowInProgress;

        public string ProcessId { get; }
        public string ProjectName { get; }
        public string BuildId { get; }
        public string CatalogRevision { get; }
        public SyncPrerequisiteStatus SyncPrerequisite { get; private set; }
        public uint PolicyRevision { get; private set; }
        public AgentTraceState State { get; private set; }
        public string CaptureStartedUtc { get; private set; }
        public string ActiveSessionId { get; private set; }
        public ulong BaselineSeq { get; private set; }
        public ulong LastSeq { get { lock (_gate) return _nextSeq; } }
        public int BufferedEventCount { get { lock (_gate) return _eventJsonRing.Count + (_pendingUpload?.Count ?? 0); } }
        public int AsyncBypassCount { get; private set; }

        public AssetLifetimeLedgerCore(
            string projectName,
            string buildId,
            string catalogRevision,
            SyncPrerequisiteStatus declaredPrerequisite = SyncPrerequisiteStatus.VerifiedSync,
            uint policyRevision = 1,
            int maxBufferedEvents = 65536)
        {
            ProcessId = "p_" + Guid.NewGuid().ToString("N").Substring(0, 12);
            ProjectName = projectName ?? "UnityGame";
            BuildId = buildId ?? "dev";
            CatalogRevision = catalogRevision ?? "r1";
            SyncPrerequisite = declaredPrerequisite;
            PolicyRevision = policyRevision;
            State = AgentTraceState.Idle;
            _maxBufferedEvents = Math.Max(1024, maxBufferedEvents);
            _eventJsonRing = new Queue<string>(Math.Min(_maxBufferedEvents, 8192));
        }

        public OwnerId AllocateOwnerId() => new OwnerId(NextId());
        public RequestId AllocateRequestId() => new RequestId(NextId());
        public OpId AllocateOpId() => new OpId(NextId());
        public EdgeId AllocateEdgeId() => new EdgeId(NextId());
        public RuntimeId AllocateRuntimeId() => new RuntimeId(NextId());
        public AllocationId AllocateAllocationId() => new AllocationId(NextId());
        public SiteId AllocateSiteId() => new SiteId(NextId());

        private ulong NextId()
        {
            lock (_gate) { _nextId++; return _nextId; }
        }

        public void SetFrameId(uint frameId)
        {
            lock (_gate) { _currentFrameId = frameId; }
        }

        public void SetSyncPrerequisiteStatus(SyncPrerequisiteStatus status)
        {
            lock (_gate)
            {
                if (SyncPrerequisite != status)
                {
                    SyncPrerequisite = status;
                    PolicyRevision++;
                }
            }
        }

        public SiteId RegisterCallsite(string file, string function, uint line)
        {
            var id = AllocateSiteId();
            lock (_gate)
            {
                _callsites[id.Value] = (file ?? "", function ?? "", line);
            }
            return id;
        }

        public void EnqueueRemoteCommand(string commandId, string method, string sessionId, string label = null)
        {
            lock (_gate)
            {
                _safePointCommands.Enqueue((commandId, method, sessionId, label));
            }
        }

        /// <summary>
        /// Deterministically starts recording immediately on the calling Unity main thread safe point.
        /// </summary>
        public void BeginRecordingAtSafePoint(string sessionId, uint frameId)
        {
            if (string.IsNullOrEmpty(sessionId)) throw new ArgumentException("sessionId cannot be empty.", nameof(sessionId));
            lock (_gate)
            {
                if (State == AgentTraceState.Recording && ActiveSessionId == sessionId) return;
                if (State != AgentTraceState.Idle && State != AgentTraceState.Starting)
                    throw new InvalidOperationException("Finish the current trace before starting another.");
                _currentFrameId = frameId;
                _eventJsonRing.Clear();
                BaselineSeq = _nextSeq;
                CaptureStartedUtc = DateTime.UtcNow.ToString("O", System.Globalization.CultureInfo.InvariantCulture);
                ActiveSessionId = sessionId;
                State = AgentTraceState.Recording;
                EmitUnlocked($"{{\"kind\":\"marker\",\"label\":\"SafePoint StartTrace ({Escape(sessionId)})\"}}");
            }
        }

        /// <summary>
        /// Deterministically transitions to Flushing at a Unity main-thread safe point so remaining buffered events can be drained.
        /// </summary>
        public void EndRecordingAtSafePoint(uint frameId, string label = null)
        {
            lock (_gate)
            {
                _currentFrameId = frameId;
                if (State != AgentTraceState.Recording && State != AgentTraceState.Starting) return;
                var msg = string.IsNullOrEmpty(label) ? $"SafePoint StopTrace ({ActiveSessionId})" : label;
                EmitUnlocked($"{{\"kind\":\"marker\",\"label\":\"{Escape(msg)}\"}}");
                State = AgentTraceState.Flushing;
            }
        }

        /// <summary>
        /// Must be called once per frame on the Unity main thread (e.g., PlayerLoop / MonoBehaviour.Update)
        /// so StartTrace / StopTrace transitions happen at a deterministic safe point without racing loads.
        /// </summary>
        public void TickSafePoint(uint frameId)
        {
            lock (_gate)
            {
                _currentFrameId = frameId;
                while (_safePointCommands.Count > 0)
                {
                    var cmd = _safePointCommands.Dequeue();
                    if (cmd.Method == "StartTrace" && (State == AgentTraceState.Idle || State == AgentTraceState.Starting))
                    {
                        _eventJsonRing.Clear();
                        BaselineSeq = _nextSeq;
                        CaptureStartedUtc = DateTime.UtcNow.ToString("O", System.Globalization.CultureInfo.InvariantCulture);
                        ActiveSessionId = cmd.SessionId;
                        State = AgentTraceState.Recording;
                        EmitUnlocked($"{{\"kind\":\"marker\",\"label\":\"SafePoint StartTrace ({Escape(cmd.SessionId)})\"}}");
                    }
                    else if (cmd.Method == "StopTrace" && cmd.SessionId == ActiveSessionId && State == AgentTraceState.Recording)
                    {
                        EmitUnlocked($"{{\"kind\":\"marker\",\"label\":\"SafePoint StopTrace ({Escape(cmd.SessionId)})\"}}");
                        State = AgentTraceState.Flushing;
                    }
                    else if (cmd.Method == "InsertMarker" && cmd.SessionId == ActiveSessionId && State == AgentTraceState.Recording && !string.IsNullOrEmpty(cmd.Label))
                    {
                        EmitUnlocked($"{{\"kind\":\"marker\",\"label\":\"{Escape(cmd.Label)}\"}}");
                    }
                }
            }
        }

        // A failed request keeps its exact sequence interval, including an empty final batch.
        internal List<string> PrepareUpload(int maxEvents, out bool finished)
        {
            lock (_gate)
            {
                if (_pendingUpload == null)
                {
                    var batch = new List<string>(Math.Min(maxEvents, 512));
                    while (batch.Count < maxEvents && _eventJsonRing.Count > 0)
                        batch.Add(_eventJsonRing.Dequeue());
                    _pendingFinal = State == AgentTraceState.Flushing && _eventJsonRing.Count == 0;
                    if (batch.Count > 0 || _pendingFinal) _pendingUpload = batch;
                }
                finished = _pendingFinal;
                return _pendingUpload ?? new List<string>();
            }
        }

        internal void AcknowledgeUpload(List<string> batch)
        {
            lock (_gate)
            {
                if (!ReferenceEquals(batch, _pendingUpload)) return;
                if (_pendingFinal)
                {
                    State = AgentTraceState.Idle;
                    ActiveSessionId = null;
                }
                _pendingFinal = false;
                _pendingUpload = null;
            }
        }

        public List<string> DrainBatchJson(int maxEvents, out bool sessionFinished)
        {
            lock (_gate)
            {
                if (_pendingUpload != null) throw new InvalidOperationException("An upload is awaiting acknowledgement.");
                var batch = PrepareUpload(maxEvents, out sessionFinished);
                AcknowledgeUpload(batch);
                return batch;
            }
        }

        public List<string> DrainBatchJson(int maxEvents = 512) => DrainBatchJson(maxEvents, out _);

        // ---------------- ResourceManager Instrumentation Contract ----------------

        public void OpenOwner(OwnerId ownerId, string ownerType, string name, OwnerId? parentOwner, SiteId site)
        {
            var parentJson = parentOwner.HasValue && parentOwner.Value.Value != 0 ? $"\"{parentOwner.Value.Value}\"" : "null";
            Emit($"{{\"kind\":\"owner_opened\",\"owner_id\":\"{ownerId.Value}\",\"owner_type\":\"{Escape(ownerType)}\",\"name\":\"{Escape(name)}\",\"parent_owner_id\":{parentJson},\"site_id\":\"{site.Value}\"}}");
        }

        public void CloseOwner(OwnerId ownerId)
        {
            Emit($"{{\"kind\":\"owner_closed\",\"owner_id\":\"{ownerId.Value}\"}}");
        }

        public void BeginRequest(RequestId requestId, OwnerId ownerId, string assetKey, ContentId? contentId, RequestIntent intent, SiteId site)
        {
            var cidJson = contentId.HasValue && contentId.Value.Value != 0 ? $"\"{contentId.Value.Value}\"" : "null";
            Emit($"{{\"kind\":\"request_begin\",\"request_id\":\"{requestId.Value}\",\"owner_id\":\"{ownerId.Value}\",\"asset_key\":\"{Escape(assetKey)}\",\"content_id\":{cidJson},\"intent\":\"{intent}\",\"site_id\":\"{site.Value}\"}}");
        }

        public void RouteRequest(RequestId requestId, OpId? opId, RequestRoute route)
        {
            var opJson = opId.HasValue && opId.Value.Value != 0 ? $"\"{opId.Value.Value}\"" : "null";
            Emit($"{{\"kind\":\"request_routed\",\"request_id\":\"{requestId.Value}\",\"op_id\":{opJson},\"route\":\"{route}\"}}");
        }

        public void RecordRequestReady(RequestId requestId, RuntimeId runtimeId)
        {
            Emit($"{{\"kind\":\"request_ready\",\"request_id\":\"{requestId.Value}\",\"runtime_id\":\"{runtimeId.Value}\"}}");
        }

        public void EndRequest(RequestId requestId, RequestOutcome outcome, RuntimeId? deliveredRuntimeId)
        {
            var rtJson = deliveredRuntimeId.HasValue && deliveredRuntimeId.Value.Value != 0 ? $"\"{deliveredRuntimeId.Value.Value}\"" : "null";
            Emit($"{{\"kind\":\"request_end\",\"request_id\":\"{requestId.Value}\",\"outcome\":\"{outcome}\",\"delivered_runtime_id\":{rtJson}}}");
        }

        public void BeginOperation(OpId opId, RequestId triggerRequestId, string assetKey, string stage, SyncPrerequisiteStatus mode = SyncPrerequisiteStatus.VerifiedSync)
        {
            var ctx = LoadContextStack.Current;
            var rootReq = ctx.IsValid ? ctx.RootRequest : triggerRequestId;
            var parentOpJson = ctx.ParentOperation.Value != 0 ? $"\"{ctx.ParentOperation.Value}\"" : "null";
            Emit($"{{\"kind\":\"operation_begin\",\"op_id\":\"{opId.Value}\",\"trigger_request_id\":\"{triggerRequestId.Value}\",\"root_request_id\":\"{rootReq.Value}\",\"parent_op_id\":{parentOpJson},\"asset_key\":\"{Escape(assetKey)}\",\"stage\":\"{Escape(stage)}\",\"execution_mode\":\"{mode}\"}}");
        }

        public void EndOperation(OpId opId, bool succeeded)
        {
            Emit($"{{\"kind\":\"operation_end\",\"op_id\":\"{opId.Value}\",\"succeeded\":{(succeeded ? "true" : "false")}}}");
        }

        public void RecordObjectBorn(
            RuntimeId runtimeId,
            ContentId contentId,
            string assetKey,
            string name,
            string assetType,
            BundleId? bundleId,
            int? unityInstanceIdHint,
            ulong estimatedCpuBytes,
            ulong estimatedGpuBytes,
            Provenance provenance = Provenance.Explicit,
            SyncPrerequisiteStatus syncStatus = SyncPrerequisiteStatus.VerifiedSync)
        {
            var ctx = LoadContextStack.Current;
            var rootReqJson = ctx.IsValid ? $"\"{ctx.RootRequest.Value}\"" : "null";
            var trigOpJson = ctx.Operation.Value != 0 ? $"\"{ctx.Operation.Value}\"" : "null";
            var parOpJson = ctx.ParentOperation.Value != 0 ? $"\"{ctx.ParentOperation.Value}\"" : "null";
            var bndJson = bundleId.HasValue && bundleId.Value.Value != 0 ? $"\"{bundleId.Value.Value}\"" : "null";
            var instJson = unityInstanceIdHint.HasValue ? unityInstanceIdHint.Value.ToString(CultureInfo.InvariantCulture) : "null";

            Emit($"{{\"kind\":\"object_born\",\"runtime_id\":\"{runtimeId.Value}\",\"content_id\":\"{contentId.Value}\",\"asset_key\":\"{Escape(assetKey)}\",\"name\":\"{Escape(name)}\",\"asset_type\":\"{Escape(assetType)}\",\"bundle_id\":{bndJson},\"instance_id_hint\":{instJson},\"estimated_cpu_bytes\":{estimatedCpuBytes},\"estimated_gpu_bytes\":{estimatedGpuBytes},\"provenance\":\"{provenance}\",\"sync_status\":\"{syncStatus}\",\"root_request_id\":{rootReqJson},\"trigger_op_id\":{trigOpJson},\"parent_op_id\":{parOpJson},\"site_id\":\"{ctx.Site.Value}\"}}");
        }

        public void RecordObjectReady(RuntimeId runtimeId) =>
            Emit($"{{\"kind\":\"object_ready\",\"runtime_id\":\"{runtimeId.Value}\"}}");

        public void RecordObjectDestroyRequested(RuntimeId runtimeId) =>
            Emit($"{{\"kind\":\"object_destroy_requested\",\"runtime_id\":\"{runtimeId.Value}\"}}");

        public void RecordObjectDestroyed(RuntimeId runtimeId) =>
            Emit($"{{\"kind\":\"object_destroyed\",\"runtime_id\":\"{runtimeId.Value}\"}}");

        public void RecordUnloadStageChanged(RuntimeId runtimeId, UnloadStage stage, string policy) =>
            RecordUnloadStageChanged(runtimeId, stage.ToString(), policy);

        public void RecordUnloadStageChanged(RuntimeId runtimeId, string stage, string policy)
        {
            if (stage == null || !Enum.IsDefined(typeof(UnloadStage), stage))
                throw new ArgumentOutOfRangeException(nameof(stage));
            Emit($"{{\"kind\":\"unload_stage_changed\",\"runtime_id\":\"{runtimeId.Value}\",\"stage\":\"{Escape(stage)}\",\"policy\":\"{Escape(policy)}\"}}");

        }

        public void RecordBundleOpened(BundleId bundleId, ContentId contentId, string bundleName, string fileHash, ulong containerBytes) =>
            Emit($"{{\"kind\":\"bundle_opened\",\"bundle_id\":\"{bundleId.Value}\",\"content_id\":\"{contentId.Value}\",\"bundle_name\":\"{Escape(bundleName)}\",\"file_hash\":\"{Escape(fileHash)}\",\"container_bytes\":{containerBytes}}}");

        public void RecordBundleClosed(BundleId bundleId, bool unloadAllLoadedObjects) =>
            Emit($"{{\"kind\":\"bundle_closed\",\"bundle_id\":\"{bundleId.Value}\",\"unload_all_loaded_objects\":{(unloadAllLoadedObjects ? "true" : "false")}}}");

        public void CommitHold(
            EdgeId edgeId,
            GraphNodeKind sourceKind,
            ulong sourceId,
            GraphNodeKind targetKind,
            ulong targetId,
            EdgeSemantic semantic,
            string reason,
            string provider,
            SiteId site,
            RequestId? requestId = null,
            string slot = null)
        {
            var reqJson = requestId.HasValue && requestId.Value.Value != 0 ? $"\"{requestId.Value.Value}\"" : "null";
            var slotJson = !string.IsNullOrEmpty(slot) ? $"\"{Escape(slot)}\"" : "null";
            Emit($"{{\"kind\":\"edge_added\",\"edge_id\":\"{edgeId.Value}\",\"source_kind\":\"{sourceKind}\",\"source_id\":\"{sourceId}\",\"target_kind\":\"{targetKind}\",\"target_id\":\"{targetId}\",\"semantic\":\"{semantic}\",\"reason\":\"{Escape(reason)}\",\"provider\":\"{Escape(provider)}\",\"evidence\":\"Explicit\",\"request_id\":{reqJson},\"site_id\":\"{site.Value}\",\"slot\":{slotJson}}}");
        }

        public void TransferHold(EdgeId oldEdgeId, EdgeId newEdgeId, GraphNodeKind newSourceKind, ulong newSourceId, string reason, SiteId site) =>
            Emit($"{{\"kind\":\"edge_transferred\",\"old_edge_id\":\"{oldEdgeId.Value}\",\"new_edge_id\":\"{newEdgeId.Value}\",\"new_source_kind\":\"{newSourceKind}\",\"new_source_id\":\"{newSourceId}\",\"reason\":\"{Escape(reason)}\",\"site_id\":\"{site.Value}\"}}");

        public void ReleaseHold(EdgeId edgeId, string reason, SiteId site) =>
            Emit($"{{\"kind\":\"edge_removed\",\"edge_id\":\"{edgeId.Value}\",\"reason\":\"{Escape(reason)}\",\"site_id\":\"{site.Value}\"}}");

        public void AttachAllocation(AllocationId allocationId, EdgeId bindingEdgeId, RuntimeId runtimeId, MemoryDomain domain, ulong bytes, string label) =>
            Emit($"{{\"kind\":\"allocation_attached\",\"allocation_id\":\"{allocationId.Value}\",\"binding_edge_id\":\"{bindingEdgeId.Value}\",\"runtime_id\":\"{runtimeId.Value}\",\"domain\":\"{domain}\",\"bytes\":{bytes},\"label\":\"{Escape(label)}\"}}");

        public void DetachAllocation(EdgeId bindingEdgeId) =>
            Emit($"{{\"kind\":\"allocation_detached\",\"binding_edge_id\":\"{bindingEdgeId.Value}\"}}");

        public void FreeAllocation(AllocationId allocationId) =>
            Emit($"{{\"kind\":\"allocation_freed\",\"allocation_id\":\"{allocationId.Value}\"}}");

        public void SampleFootprint(ulong processBytes, ulong nativeBytes, ulong managedBytes, ulong? gpuBytes = null)
        {
            var gpuJson = gpuBytes.HasValue ? gpuBytes.Value.ToString(CultureInfo.InvariantCulture) : "null";
            Emit($"{{\"kind\":\"footprint_sample\",\"process_footprint_bytes\":{processBytes},\"native_bytes\":{nativeBytes},\"managed_bytes\":{managedBytes},\"gpu_bytes\":{gpuJson}}}");
        }

        /// <summary>
        /// Records a violation when an unapproved asynchronous cold-load path bypasses the project's synchronous loading prerequisite.
        /// </summary>
        public void ReportSyncViolation(RequestId? requestId, string assetKey, SyncPrerequisiteStatus status, SiteId site, string detail)
        {
            lock (_gate)
            {
                if (status == SyncPrerequisiteStatus.AsyncBypassDetected)
                {
                    AsyncBypassCount++;
                    SyncPrerequisite = SyncPrerequisiteStatus.AsyncBypassDetected;
                    PolicyRevision++;
                }
            }
            var reqJson = requestId.HasValue && requestId.Value.Value != 0 ? $"\"{requestId.Value.Value}\"" : "null";
            Emit($"{{\"kind\":\"coverage_violation\",\"request_id\":{reqJson},\"asset_key\":\"{Escape(assetKey)}\",\"status\":\"{status}\",\"site_id\":\"{site.Value}\",\"detail\":\"{Escape(detail)}\"}}");
        }

        public void InsertMarker(string label) =>
            Emit($"{{\"kind\":\"marker\",\"label\":\"{Escape(label)}\"}}");

        private void Emit(string payloadJson)
        {
            lock (_gate)
            {
                if (State != AgentTraceState.Recording &&
                    State != AgentTraceState.Starting &&
                    State != AgentTraceState.Stopping)
                {
                    return;
                }
                EmitUnlocked(payloadJson);
            }
        }

        private void EmitUnlocked(string payloadJson)
        {
            _nextSeq++;
            var seq = _nextSeq;
            var ms = _clock.Elapsed.TotalMilliseconds.ToString("F3", CultureInfo.InvariantCulture);
            var tid = Thread.CurrentThread.ManagedThreadId;

            if (_eventJsonRing.Count >= _maxBufferedEvents)
            {
                if (!_overflowInProgress)
                {
                    _overflowInProgress = true;
                    _eventJsonRing.Dequeue();
                    var gapJson = $"{{\"seq\":{seq},\"monotonic_ms\":{ms},\"thread_id\":{tid},\"frame_id\":{_currentFrameId},\"transaction_id\":{seq},\"payload\":{{\"kind\":\"trace_gap\",\"dropped_events\":1,\"reason\":\"RingBufferOverflow\"}}}}";
                    _eventJsonRing.Enqueue(gapJson);
                }
                return;
            }

            _overflowInProgress = false;
            var evJson = $"{{\"seq\":{seq},\"monotonic_ms\":{ms},\"thread_id\":{tid},\"frame_id\":{_currentFrameId},\"transaction_id\":{seq},\"payload\":{payloadJson}}}";
            _eventJsonRing.Enqueue(evJson);
        }

        public static string Escape(string s)
        {
            if (string.IsNullOrEmpty(s)) return "";
            var sb = new StringBuilder(s.Length + 4);
            foreach (var ch in s)
            {
                switch (ch)
                {
                    case '\\': sb.Append("\\\\"); break;
                    case '"': sb.Append("\\\""); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (ch < ' ') sb.Append("\\u").Append(((int)ch).ToString("x4", CultureInfo.InvariantCulture));
                        else sb.Append(ch);
                        break;
                }
            }
            return sb.ToString();
        }
    }
}
