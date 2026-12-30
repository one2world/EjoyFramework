use chrono::{DateTime, Utc};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Lossless 64-bit identifier: 8-byte `Copy` `u64` in Rust, serialized as a decimal `String` in JSON
/// so JavaScript / browser clients never suffer IEEE-754 53-bit truncation!
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Debug)]
pub struct Id64(pub u64);

impl Id64 {
    pub const ZERO: Self = Self(0);
    pub const UNKNOWN_ROOT_OWNER: Self = Self(u64::MAX - 1);

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Id64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<u64> for Id64 {
    fn from(v: u64) -> Self {
        Self(v)
    }
}

impl Serialize for Id64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for Id64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Id64Visitor;
        impl<'de> Visitor<'de> for Id64Visitor {
            type Value = Id64;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a uint64 decimal/hex string or integer")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Id64, E> {
                Ok(Id64(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Id64, E> {
                if v < 0 {
                    return Err(E::custom("Id64 cannot be negative"));
                }
                Ok(Id64(v as u64))
            }
            fn visit_str<E: de::Error>(self, s: &str) -> Result<Id64, E> {
                let trimmed = s.trim();
                if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
                {
                    u64::from_str_radix(hex, 16)
                        .map(Id64)
                        .map_err(E::custom)
                } else {
                    trimmed.parse::<u64>().map(Id64).map_err(E::custom)
                }
            }
        }
        deserializer.deserialize_any(Id64Visitor)
    }
}

/// Prerequisite status reported by the connected game's ResourceManager / SDK integration.
/// Note: Synchronous loading is an integration prerequisite owned by the game's asset manager;
/// the tracker observes and audits compliance without altering loading behavior.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncPrerequisiteStatus {
    /// All covered asset/bundle cold-load paths satisfy synchronous ready boundaries.
    VerifiedSync,
    /// Intentional engine async boundary (Scene activation, GPU upload, Streaming mip).
    BoundaryAsync,
    /// Approved exceptions or partial adapter coverage explicitly declared.
    PartialCoverage,
    /// Unapproved async cold-load bypass detected at runtime (`AsyncBypass`).
    AsyncBypassDetected,
    /// Unverified or normal async build (causal attribution gated).
    Unknown,
}

impl Default for SyncPrerequisiteStatus {
    fn default() -> Self {
        Self::VerifiedSync
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentTraceState {
    Disabled,
    Idle,
    Starting,
    Recording,
    Stopping,
    Flushing,
    Faulted,
    Offline,
}

impl Default for AgentTraceState {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionStatus {
    Creating,
    Recording,
    Finalizing,
    Complete,
    Incomplete,
    Failed,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provenance {
    Explicit,
    NativeObserved,
    SnapshotObserved,
    CatalogOnly,
    Inferred,
    PreExisting,
    Unknown,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestIntent {
    Preload,
    Demand,
    Cache,
    Internal,
    Unknown,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestRoute {
    ReadyHit,
    Cold,
    Reentrant,
    Unsupported,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestOutcome {
    Pending,
    Delivered,
    Failed,
    Cancelled,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoldState {
    Pending,
    Active,
    Released,
    RevokedDangling,
    AmbiguousReleased,
}

/// Strictly separated edge semantics (Section 2.2):
/// Holding edges (`Lease`, `Retention`, `Reference`) vs non-holding auxiliary edges (`CatalogDependency`, `MemoryBinding`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeSemantic {
    /// Active business manager lease (`Owner -> Asset/Bundle`). Participates in release simulation.
    Lease,
    /// Verified runtime retention (`Prefab -> Material -> Texture`, `Pool -> Asset`, `Bundle -> Asset`). Participates in simulation.
    Retention,
    /// Runtime object reference (`Renderer -> Material`) matching unload reachability. Participates in simulation.
    Reference,
    /// Static build/catalog dependency (`BundleA -> BundleB`). NEVER treated as an active hold edge!
    CatalogDependency,
    /// Physical/observed memory binding (`RuntimeId -> AllocationId`). Used ONLY for allocation deduplication!
    MemoryBinding,
}

impl EdgeSemantic {
    pub fn is_holding_edge(self) -> bool {
        matches!(self, Self::Lease | Self::Retention | Self::Reference)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GraphNodeKind {
    Owner,
    Asset,
    Bundle,
    Allocation,
    UnknownRoot,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectLifecycleState {
    Born,
    Ready,
    DestroyRequested,
    Destroyed,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnloadStage {
    None,
    UnloadEligible,
    UnloadScheduled,
    UnloadBegin,
    UnloadEnd,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemoryDomain {
    CpuNative,
    Managed,
    GpuEstimate,
    BundleData,
    Staging,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CallsiteEntry {
    pub site_id: Id64,
    pub file: String,
    pub function: String,
    pub line: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TraceDictionary {
    pub dictionary_version: u32,
    pub callsites: Vec<CallsiteEntry>,
}

/// Immutable historical record of what originally triggered a cold load of an asset (Section 2.2 & 4.1.2).
/// Subsequent `ReadyHit`, `Demand`, or `Transfer` events NEVER overwrite this record.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FirstLoadCause {
    pub root_request_id: Id64,
    pub root_owner_id: Id64,
    pub root_owner_name: String,
    pub root_intent: RequestIntent,
    pub trigger_op_id: Id64,
    pub parent_op_id: Option<Id64>,
    pub site_id: Id64,
    pub first_seq: u64,
    pub first_time_ms: f64,
    pub provenance: Provenance,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OwnerRecord {
    pub owner_id: Id64,
    pub owner_type: String,
    pub name: String,
    pub parent_owner_id: Option<Id64>,
    pub site_id: Id64,
    pub opened_seq: u64,
    pub opened_time_ms: f64,
    pub closed_seq: Option<u64>,
    pub closed_time_ms: Option<f64>,
    pub is_unknown_root: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RequestRecord {
    pub request_id: Id64,
    pub owner_id: Id64,
    pub asset_key: String,
    pub content_id: Option<Id64>,
    pub intent: RequestIntent,
    pub site_id: Id64,
    pub route: Option<RequestRoute>,
    pub op_id: Option<Id64>,
    pub delivered_runtime_id: Option<Id64>,
    pub outcome: RequestOutcome,
    pub begin_seq: u64,
    pub begin_time_ms: f64,
    pub ready_seq: Option<u64>,
    pub ready_time_ms: Option<f64>,
    pub end_seq: Option<u64>,
    pub end_time_ms: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OperationRecord {
    pub op_id: Id64,
    pub trigger_request_id: Id64,
    pub root_request_id: Id64,
    pub parent_op_id: Option<Id64>,
    pub asset_key: String,
    pub stage: String,
    pub execution_mode: SyncPrerequisiteStatus,
    pub begin_seq: u64,
    pub begin_time_ms: f64,
    pub end_seq: Option<u64>,
    pub end_time_ms: Option<f64>,
    pub succeeded: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssetObjectRecord {
    pub runtime_id: Id64,
    pub content_id: Id64,
    pub asset_key: String,
    pub name: String,
    pub asset_type: String,
    pub bundle_id: Option<Id64>,
    pub instance_id_hint: Option<i64>,
    pub state: ObjectLifecycleState,
    pub unload_stage: UnloadStage,
    pub unload_policy: String,
    pub estimated_cpu_bytes: u64,
    pub estimated_gpu_bytes: u64,
    pub provenance: Provenance,
    pub sync_status: SyncPrerequisiteStatus,
    pub first_load_cause: Option<FirstLoadCause>,
    pub born_seq: u64,
    pub born_time_ms: f64,
    pub ready_seq: Option<u64>,
    pub ready_time_ms: Option<f64>,
    pub destroy_requested_seq: Option<u64>,
    pub destroy_requested_time_ms: Option<f64>,
    pub destroyed_seq: Option<u64>,
    pub destroyed_time_ms: Option<f64>,
    pub last_hold_released_seq: Option<u64>,
    pub last_hold_released_time_ms: Option<f64>,
}

impl AssetObjectRecord {
    pub fn total_estimated_bytes(&self) -> u64 {
        self.estimated_cpu_bytes.saturating_add(self.estimated_gpu_bytes)
    }

    pub fn is_alive(&self) -> bool {
        self.state != ObjectLifecycleState::Destroyed
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BundleRecord {
    pub bundle_id: Id64,
    pub content_id: Id64,
    pub bundle_name: String,
    pub file_hash: String,
    pub container_bytes: u64,
    pub is_open: bool,
    pub unloaded_with_false: bool,
    pub opened_seq: u64,
    pub opened_time_ms: f64,
    pub closed_seq: Option<u64>,
    pub closed_time_ms: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AllocationRecord {
    pub allocation_id: Id64,
    pub domain: MemoryDomain,
    pub bytes: u64,
    pub label: String,
    pub created_seq: u64,
    pub created_time_ms: f64,
    pub freed_seq: Option<u64>,
    pub freed_time_ms: Option<f64>,
}

impl AllocationRecord {
    pub fn is_live(&self) -> bool {
        self.freed_seq.is_none()
    }
}

/// Half-open sequence interval `[valid_from_seq, valid_to_seq)` preventing boundary double-counting.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EdgeIntervalRecord {
    pub edge_id: Id64,
    pub source_kind: GraphNodeKind,
    pub source_id: Id64,
    pub target_kind: GraphNodeKind,
    pub target_id: Id64,
    pub semantic: EdgeSemantic,
    pub state: HoldState,
    pub reason: String,
    pub provider: String,
    pub evidence: Provenance,
    pub request_id: Option<Id64>,
    pub create_site_id: Id64,
    pub remove_site_id: Option<Id64>,
    pub slot: Option<String>,
    pub valid_from_seq: u64,
    pub valid_from_ms: f64,
    pub valid_to_seq: Option<u64>,
    pub valid_to_ms: Option<f64>,
}

impl EdgeIntervalRecord {
    pub fn is_active_at(&self, seq: u64) -> bool {
        self.valid_from_seq <= seq
            && self.valid_to_seq.map_or(true, |end| seq < end)
            && matches!(self.state, HoldState::Active | HoldState::Pending)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FootprintSamplePoint {
    pub seq: u64,
    pub time_ms: f64,
    pub process_footprint_bytes: u64,
    pub native_bytes: u64,
    pub managed_bytes: u64,
    pub gpu_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CoverageViolationRecord {
    pub seq: u64,
    pub time_ms: f64,
    pub request_id: Option<Id64>,
    pub asset_key: String,
    pub status: SyncPrerequisiteStatus,
    pub site_id: Id64,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceGapRecord {
    pub seq: u64,
    pub time_ms: f64,
    pub dropped_events: u64,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceMarkerRecord {
    pub seq: u64,
    pub time_ms: f64,
    pub frame_id: u32,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TraceEventPayload {
    OwnerOpened {
        owner_id: Id64,
        owner_type: String,
        name: String,
        parent_owner_id: Option<Id64>,
        site_id: Id64,
    },
    OwnerClosed {
        owner_id: Id64,
    },
    RequestBegin {
        request_id: Id64,
        owner_id: Id64,
        asset_key: String,
        content_id: Option<Id64>,
        intent: RequestIntent,
        site_id: Id64,
    },
    RequestRouted {
        request_id: Id64,
        op_id: Option<Id64>,
        route: RequestRoute,
    },
    RequestReady {
        request_id: Id64,
        runtime_id: Id64,
    },
    RequestEnd {
        request_id: Id64,
        outcome: RequestOutcome,
        delivered_runtime_id: Option<Id64>,
    },
    OperationBegin {
        op_id: Id64,
        trigger_request_id: Id64,
        root_request_id: Id64,
        parent_op_id: Option<Id64>,
        asset_key: String,
        stage: String,
        execution_mode: SyncPrerequisiteStatus,
    },
    OperationEnd {
        op_id: Id64,
        succeeded: bool,
    },
    ObjectBorn {
        /// Complete load-time call stack in root-to-leaf order, when actually captured.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        load_stack: Vec<String>,
        runtime_id: Id64,
        content_id: Id64,
        asset_key: String,
        name: String,
        asset_type: String,
        bundle_id: Option<Id64>,
        instance_id_hint: Option<i64>,
        estimated_cpu_bytes: u64,
        estimated_gpu_bytes: u64,
        provenance: Provenance,
        sync_status: SyncPrerequisiteStatus,
        root_request_id: Option<Id64>,
        trigger_op_id: Option<Id64>,
        parent_op_id: Option<Id64>,
        site_id: Id64,
    },
    ObjectReady {
        runtime_id: Id64,
    },
    ObjectDestroyRequested {
        runtime_id: Id64,
    },
    ObjectDestroyed {
        runtime_id: Id64,
    },
    UnloadStageChanged {
        runtime_id: Id64,
        stage: UnloadStage,
        policy: String,
    },
    BundleOpened {
        bundle_id: Id64,
        content_id: Id64,
        bundle_name: String,
        file_hash: String,
        container_bytes: u64,
    },
    BundleClosed {
        bundle_id: Id64,
        unload_all_loaded_objects: bool,
    },
    EdgeAdded {
        edge_id: Id64,
        source_kind: GraphNodeKind,
        source_id: Id64,
        target_kind: GraphNodeKind,
        target_id: Id64,
        semantic: EdgeSemantic,
        reason: String,
        provider: String,
        evidence: Provenance,
        request_id: Option<Id64>,
        site_id: Id64,
        slot: Option<String>,
    },
    EdgeTransferred {
        old_edge_id: Id64,
        new_edge_id: Id64,
        new_source_kind: GraphNodeKind,
        new_source_id: Id64,
        reason: String,
        site_id: Id64,
    },
    EdgeRemoved {
        edge_id: Id64,
        reason: String,
        site_id: Id64,
    },
    AmbiguousRelease {
        owner_id: Id64,
        candidate_edge_ids: Vec<Id64>,
        reason: String,
    },
    AllocationAttached {
        allocation_id: Id64,
        binding_edge_id: Id64,
        runtime_id: Id64,
        domain: MemoryDomain,
        bytes: u64,
        label: String,
    },
    AllocationDetached {
        binding_edge_id: Id64,
    },
    AllocationFreed {
        allocation_id: Id64,
    },
    FootprintSample {
        process_footprint_bytes: u64,
        native_bytes: u64,
        managed_bytes: u64,
        gpu_bytes: Option<u64>,
    },
    CoverageViolation {
        request_id: Option<Id64>,
        asset_key: String,
        status: SyncPrerequisiteStatus,
        site_id: Id64,
        detail: String,
    },
    TraceGap {
        dropped_events: u64,
        reason: String,
    },
    Marker {
        label: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceEvent {
    pub seq: u64,
    pub monotonic_ms: f64,
    pub thread_id: u32,
    pub frame_id: u32,
    pub transaction_id: u64,
    pub payload: TraceEventPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionManifest {
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub original_filename: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub captured_at_utc: Option<DateTime<Utc>>,
    pub session_id: String,
    pub process_id: String,
    pub project: String,
    pub build_id: String,
    pub catalog_revision: String,
    pub platform: String,
    pub scene_label: String,
    pub sync_prerequisite: SyncPrerequisiteStatus,
    pub policy_revision: u32,
    pub status: SessionStatus,
    pub data_revision: u64,
    pub baseline_seq: u64,
    pub durable_seq: u64,
    pub analyzed_seq: u64,
    pub end_seq: Option<u64>,
    pub total_events: usize,
    pub gap_count: usize,
    pub async_bypass_count: usize,
    pub created_at_utc: DateTime<Utc>,
}
