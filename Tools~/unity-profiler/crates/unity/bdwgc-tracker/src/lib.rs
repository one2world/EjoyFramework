use anyhow::{bail, Context, Result};
use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

pub const UGCA_MAGIC: u32 = 0x4143_4755; // "UGCA" LE
pub const UGCA_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GcaTrackMode {
    PlanAIl2CppMarkBit,
    PlanBBdwgcSourceHook,
    HybridPlanAAndB,
    Unknown(u8),
}

impl GcaTrackMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::PlanAIl2CppMarkBit,
            2 => Self::PlanBBdwgcSourceHook,
            3 => Self::HybridPlanAAndB,
            other => Self::Unknown(other),
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::PlanAIl2CppMarkBit => 1,
            Self::PlanBBdwgcSourceHook => 2,
            Self::HybridPlanAAndB => 3,
            Self::Unknown(v) => v,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PlanAIl2CppMarkBit => "Plan A (IL2CPP Profiler + RECLAIM_END MarkBit)",
            Self::PlanBBdwgcSourceHook => "Plan B (BDWGC Reclaim/Disclaim/Free Source Hook)",
            Self::HybridPlanAAndB => "Hybrid (Plan A Managed + Plan B Raw BDWGC)",
            Self::Unknown(_) => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GcaPlatform {
    Unknown,
    Ios,
    Android,
    Windows,
    MacOs,
    Linux,
}

impl GcaPlatform {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Ios,
            2 => Self::Android,
            3 => Self::Windows,
            4 => Self::MacOs,
            5 => Self::Linux,
            _ => Self::Unknown,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Ios => 1,
            Self::Android => 2,
            Self::Windows => 3,
            Self::MacOs => 4,
            Self::Linux => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GcaAllocKind {
    ManagedObject,
    ManagedPtrFree,
    ManagedVector,
    BaselineLive,
    RawGcBlock,
    Uncollectable,
}

impl GcaAllocKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::ManagedObject,
            1 => Self::ManagedPtrFree,
            2 => Self::ManagedVector,
            3 => Self::BaselineLive,
            4 => Self::RawGcBlock,
            5 => Self::Uncollectable,
            _ => Self::ManagedObject,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GcaFreeReason {
    MarkSweepReclaimEnd,
    ReclaimSweep,
    DisclaimCallback,
    ExplicitFree,
}

impl GcaFreeReason {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::MarkSweepReclaimEnd,
            1 => Self::ReclaimSweep,
            2 => Self::DisclaimCallback,
            3 => Self::ExplicitFree,
            _ => Self::MarkSweepReclaimEnd,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaHeader {
    pub version: u16,
    pub mode: GcaTrackMode,
    pub platform: GcaPlatform,
    pub ptr_size: u8,
    pub flags: u32,
    pub sample_bytes: u64,
    pub start_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaTypeDef {
    pub type_id: u32,
    pub name: String,
    pub instance_size: u32,
    pub is_valuetype: bool,
    pub is_array: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaStackDef {
    pub stack_id: u32,
    pub frames: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaModuleInfo {
    pub base_address: u64,
    pub size_bytes: u64,
    pub path: String,
    pub uuid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaAllocEvent {
    pub seq: u64,
    pub timestamp_us: u64,
    pub obj_addr: u64,
    pub req_size: u32,
    pub slot_size: u32,
    pub type_id: u32,
    pub stack_id: u32,
    pub thread_id: u32,
    pub gc_no: u32,
    pub kind: GcaAllocKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaFreeEvent {
    pub seq: u64,
    pub timestamp_us: u64,
    pub obj_addr: u64,
    pub slot_size: u32,
    pub gc_no: u32,
    pub reason: GcaFreeReason,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaGcCycleEvent {
    pub timestamp_us: u64,
    pub duration_us: u64,
    pub heap_size_bytes: u64,
    pub free_bytes: u64,
    pub tracked_live_bytes: u64,
    pub freed_in_cycle: u64,
    pub gc_no: u32,
    pub freed_objects: u32,
    pub live_objects: u32,
    pub is_full_gc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaFrameMarker {
    pub timestamp_us: u64,
    pub frame_index: u32,
    pub label: String,
    pub after_alloc_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GcaTimelineEvent {
    Alloc(GcaAllocEvent),
    Free(GcaFreeEvent),
    GcCycle(GcaGcCycleEvent),
    Frame(GcaFrameMarker),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaSession {
    pub header: GcaHeader,
    pub types: BTreeMap<u32, GcaTypeDef>,
    pub stacks: BTreeMap<u32, GcaStackDef>,
    pub modules: Vec<GcaModuleInfo>,
    pub events: Vec<GcaTimelineEvent>,
}

impl GcaSession {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = fs::read(path.as_ref())
            .with_context(|| format!("Failed to read .gca file {}", path.as_ref().display()))?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 32 {
            bail!("Invalid .gca file: shorter than 32-byte UGCA header");
        }
        let mut cur = Cursor::new(bytes);
        let magic = cur.read_u32::<LittleEndian>()?;
        if magic != UGCA_MAGIC {
            bail!(
                "Invalid .gca magic: expected 0x{:08X} (\"UGCA\"), got 0x{:08X}",
                UGCA_MAGIC,
                magic
            );
        }
        let version = cur.read_u16::<LittleEndian>()?;
        if version != UGCA_VERSION {
            bail!("Unsupported .gca version {} (expected {})", version, UGCA_VERSION);
        }
        let mode = GcaTrackMode::from_u8(cur.read_u8()?);
        let platform = GcaPlatform::from_u8(cur.read_u8()?);
        let ptr_size = cur.read_u8()?;
        let mut _res = [0u8; 3];
        cur.read_exact(&mut _res)?;
        let flags = cur.read_u32::<LittleEndian>()?;
        let sample_bytes = cur.read_u64::<LittleEndian>()?;
        let start_unix_ms = cur.read_u64::<LittleEndian>()?;

        let header = GcaHeader {
            version,
            mode,
            platform,
            ptr_size,
            flags,
            sample_bytes,
            start_unix_ms,
        };

        let mut types = BTreeMap::new();
        let mut stacks = BTreeMap::new();
        let mut modules = Vec::new();
        let mut events = Vec::new();
        let mut last_alloc_seq = 0u64;

        while (cur.position() as usize) + 4 <= bytes.len() {
            let tag = cur.read_u8()?;
            let subkind = cur.read_u8()?;
            let payload_len = cur.read_u16::<LittleEndian>()? as usize;
            let pos = cur.position() as usize;
            if pos + payload_len > bytes.len() {
                // Gracefully tolerate truncated tail record from an unclosed crash capture
                break;
            }
            let payload = &bytes[pos..pos + payload_len];
            cur.set_position((pos + payload_len) as u64);

            let mut p = Cursor::new(payload);
            match tag {
                1 => {
                    // UPROF_REC_TYPE_DEF
                    if payload_len < 12 {
                        continue;
                    }
                    let type_id = p.read_u32::<LittleEndian>()?;
                    let instance_size = p.read_u32::<LittleEndian>()?;
                    let flags_vt = p.read_u16::<LittleEndian>()?;
                    let name_len = p.read_u16::<LittleEndian>()? as usize;
                    let end = (12 + name_len).min(payload_len);
                    let name = String::from_utf8_lossy(&payload[12..end]).into_owned();
                    types.insert(
                        type_id,
                        GcaTypeDef {
                            type_id,
                            name,
                            instance_size,
                            is_valuetype: (flags_vt & 1) != 0,
                            is_array: (flags_vt & 2) != 0,
                        },
                    );
                }
                2 => {
                    // UPROF_REC_STACK_DEF
                    if payload_len < 8 {
                        continue;
                    }
                    let stack_id = p.read_u32::<LittleEndian>()?;
                    let frame_count = p.read_u16::<LittleEndian>()? as usize;
                    let _reserved = p.read_u16::<LittleEndian>()?;
                    let avail = (payload_len - 8) / 8;
                    let n = frame_count.min(avail);
                    let mut frames = Vec::with_capacity(n);
                    for _ in 0..n {
                        frames.push(p.read_u64::<LittleEndian>()?);
                    }
                    stacks.insert(stack_id, GcaStackDef { stack_id, frames });
                }
                3 => {
                    // UPROF_REC_MODULE
                    if payload_len < 20 {
                        continue;
                    }
                    let base_address = p.read_u64::<LittleEndian>()?;
                    let size_bytes = p.read_u64::<LittleEndian>()?;
                    let path_len = p.read_u16::<LittleEndian>()? as usize;
                    let uuid_len = p.read_u16::<LittleEndian>()? as usize;
                    let p_end = (20 + path_len).min(payload_len);
                    let u_end = (p_end + uuid_len).min(payload_len);
                    let mod_path = String::from_utf8_lossy(&payload[20..p_end]).into_owned();
                    let uuid = String::from_utf8_lossy(&payload[p_end..u_end]).into_owned();
                    modules.push(GcaModuleInfo {
                        base_address,
                        size_bytes,
                        path: mod_path,
                        uuid,
                    });
                }
                4 => {
                    // UPROF_REC_ALLOC
                    if payload_len < 48 {
                        continue;
                    }
                    let seq = p.read_u64::<LittleEndian>()?;
                    let timestamp_us = p.read_u64::<LittleEndian>()?;
                    let obj_addr = p.read_u64::<LittleEndian>()?;
                    let req_size = p.read_u32::<LittleEndian>()?;
                    let slot_size = p.read_u32::<LittleEndian>()?;
                    let type_id = p.read_u32::<LittleEndian>()?;
                    let stack_id = p.read_u32::<LittleEndian>()?;
                    let thread_id = p.read_u32::<LittleEndian>()?;
                    let gc_no = p.read_u32::<LittleEndian>()?;
                    if seq > last_alloc_seq {
                        last_alloc_seq = seq;
                    }
                    events.push(GcaTimelineEvent::Alloc(GcaAllocEvent {
                        seq,
                        timestamp_us,
                        obj_addr,
                        req_size,
                        slot_size,
                        type_id,
                        stack_id,
                        thread_id,
                        gc_no,
                        kind: GcaAllocKind::from_u8(subkind),
                    }));
                }
                5 => {
                    // UPROF_REC_FREE
                    if payload_len < 32 {
                        continue;
                    }
                    let seq = p.read_u64::<LittleEndian>()?;
                    let timestamp_us = p.read_u64::<LittleEndian>()?;
                    let obj_addr = p.read_u64::<LittleEndian>()?;
                    let slot_size = p.read_u32::<LittleEndian>()?;
                    let gc_no = p.read_u32::<LittleEndian>()?;
                    events.push(GcaTimelineEvent::Free(GcaFreeEvent {
                        seq,
                        timestamp_us,
                        obj_addr,
                        slot_size,
                        gc_no,
                        reason: GcaFreeReason::from_u8(subkind),
                    }));
                }
                6 => {
                    // UPROF_REC_GC_CYCLE
                    if payload_len < 64 {
                        continue;
                    }
                    let timestamp_us = p.read_u64::<LittleEndian>()?;
                    let duration_us = p.read_u64::<LittleEndian>()?;
                    let heap_size_bytes = p.read_u64::<LittleEndian>()?;
                    let free_bytes = p.read_u64::<LittleEndian>()?;
                    let tracked_live_bytes = p.read_u64::<LittleEndian>()?;
                    let freed_in_cycle = p.read_u64::<LittleEndian>()?;
                    let gc_no = p.read_u32::<LittleEndian>()?;
                    let freed_objects = p.read_u32::<LittleEndian>()?;
                    let live_objects = p.read_u32::<LittleEndian>()?;
                    let is_full_gc = p.read_u8()? != 0;
                    events.push(GcaTimelineEvent::GcCycle(GcaGcCycleEvent {
                        timestamp_us,
                        duration_us,
                        heap_size_bytes,
                        free_bytes,
                        tracked_live_bytes,
                        freed_in_cycle,
                        gc_no,
                        freed_objects,
                        live_objects,
                        is_full_gc,
                    }));
                }
                7 => {
                    // UPROF_REC_FRAME
                    if payload_len < 16 {
                        continue;
                    }
                    let timestamp_us = p.read_u64::<LittleEndian>()?;
                    let frame_index = p.read_u32::<LittleEndian>()?;
                    let label_len = p.read_u16::<LittleEndian>()? as usize;
                    let _res = p.read_u16::<LittleEndian>()?;
                    let end = (16 + label_len).min(payload_len);
                    let label = String::from_utf8_lossy(&payload[16..end]).into_owned();
                    events.push(GcaTimelineEvent::Frame(GcaFrameMarker {
                        timestamp_us,
                        frame_index,
                        label,
                        after_alloc_seq: last_alloc_seq,
                    }));
                }
                _ => {}
            }
        }

        Ok(Self {
            header,
            types,
            stacks,
            modules,
            events,
        })
    }

    pub fn type_name(&self, type_id: u32) -> &str {
        if type_id == 0 {
            return "<untyped/raw>";
        }
        self.types
            .get(&type_id)
            .map(|t| t.name.as_str())
            .unwrap_or("<unknown>")
    }
}

// =============================================================================
// Exact `malloc / free`-Style Analysis Report & Replay Engine
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeAllocFreeStats {
    pub type_id: u32,
    pub type_name: String,
    pub alloc_count: u64,
    pub alloc_slot_bytes: u64,
    pub alloc_req_bytes: u64,
    pub free_count: u64,
    pub free_slot_bytes: u64,
    pub live_count: u64,
    pub live_slot_bytes: u64,
    pub internal_frag_bytes: u64,
    pub ephemeral_0_1_gc_count: u64,
    pub ephemeral_ratio_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackAllocHotspot {
    pub stack_id: u32,
    pub top_frames_hex: Vec<String>,
    pub dominant_type: String,
    pub alloc_count: u64,
    pub alloc_bytes: u64,
    pub free_count: u64,
    pub live_count: u64,
    pub live_bytes: u64,
    pub ephemeral_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifetimeGenerationBucket {
    pub survived_gc_cycles_label: String,
    pub freed_objects: u64,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowLeakReport {
    pub enter_phase: String,
    pub return_phase: String,
    pub window_alloc_count: u64,
    pub window_alloc_bytes: u64,
    pub leaked_at_end_count: u64,
    pub leaked_at_end_bytes: u64,
    pub top_leaked_types: Vec<TypeAllocFreeStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcaAnalysisReport {
    pub mode_label: String,
    pub platform: GcaPlatform,
    pub sample_bytes: u64,
    pub duration_ms: f64,
    pub total_alloc_count: u64,
    pub total_alloc_slot_bytes: u64,
    pub total_alloc_req_bytes: u64,
    pub total_internal_frag_bytes: u64,
    pub total_free_count: u64,
    pub total_free_slot_bytes: u64,
    pub unmatched_free_events: u64,
    pub address_reuse_count: u64,
    pub peak_live_count: u64,
    pub peak_live_bytes: u64,
    pub final_live_count: u64,
    pub final_live_bytes: u64,
    pub alloc_rate_mib_per_sec: f64,
    pub ephemeral_churn_bytes: u64,
    pub ephemeral_churn_pct: f64,
    pub gc_cycles: Vec<GcaGcCycleEvent>,
    pub phases: Vec<GcaFrameMarker>,
    pub top_live_types: Vec<TypeAllocFreeStats>,
    pub top_churn_types: Vec<TypeAllocFreeStats>,
    pub top_callstacks: Vec<StackAllocHotspot>,
    pub lifetime_histogram: Vec<LifetimeGenerationBucket>,
    pub window_leak: Option<WindowLeakReport>,
}

pub fn analyze_gca_session(
    session: &GcaSession,
    as_of_time_us: Option<u64>,
    enter_phase: Option<&str>,
    return_phase: Option<&str>,
    top_n: usize,
) -> GcaAnalysisReport {
    #[derive(Clone)]
    struct LiveEntry {
        alloc: GcaAllocEvent,
    }

    #[derive(Default)]
    struct TypeAccum {
        alloc_count: u64,
        alloc_slot_bytes: u64,
        alloc_req_bytes: u64,
        free_count: u64,
        free_slot_bytes: u64,
        live_count: u64,
        live_slot_bytes: u64,
        live_frag_bytes: u64,
        ephemeral_count: u64,
    }

    #[derive(Default)]
    struct StackAccum {
        alloc_count: u64,
        alloc_bytes: u64,
        free_count: u64,
        live_count: u64,
        live_bytes: u64,
        ephemeral_bytes: u64,
        by_type: FxHashMap<u32, u64>,
    }

    let mut live_by_seq: FxHashMap<u64, LiveEntry> = FxHashMap::default();
    let mut active_addr_to_seq: FxHashMap<u64, u64> = FxHashMap::default();
    let mut ever_seen_addrs: FxHashMap<u64, u32> = FxHashMap::default();

    let mut type_acc: FxHashMap<u32, TypeAccum> = FxHashMap::default();
    let mut stack_acc: FxHashMap<u32, StackAccum> = FxHashMap::default();

    let mut total_alloc_count = 0u64;
    let mut total_alloc_slot_bytes = 0u64;
    let mut total_alloc_req_bytes = 0u64;
    let mut total_free_count = 0u64;
    let mut total_free_slot_bytes = 0u64;
    let mut unmatched_free_events = 0u64;
    let mut address_reuse_count = 0u64;

    let mut cur_live_count = 0u64;
    let mut cur_live_bytes = 0u64;
    let mut peak_live_count = 0u64;
    let mut peak_live_bytes = 0u64;
    let mut ephemeral_churn_bytes = 0u64;
    let mut max_ts_us = 0u64;

    // Lifetime buckets: [0..=1 GC (ephemeral), 2..=3 GCs, 4..=19 GCs (generational), >=20 GCs (tenured)]
    let mut hist_counts = [0u64; 4];
    let mut hist_bytes = [0u64; 4];

    let mut gc_cycles = Vec::new();
    let mut phases = Vec::new();

    for ev in &session.events {
        let ts = match ev {
            GcaTimelineEvent::Alloc(a) => a.timestamp_us,
            GcaTimelineEvent::Free(f) => f.timestamp_us,
            GcaTimelineEvent::GcCycle(g) => g.timestamp_us,
            GcaTimelineEvent::Frame(m) => m.timestamp_us,
        };
        if let Some(limit_us) = as_of_time_us {
            if ts > limit_us {
                break;
            }
        }
        if ts > max_ts_us {
            max_ts_us = ts;
        }

        match ev {
            GcaTimelineEvent::Alloc(a) => {
                let seen_cnt = ever_seen_addrs.entry(a.obj_addr).or_insert(0);
                if *seen_cnt > 0 {
                    address_reuse_count += 1;
                }
                *seen_cnt += 1;

                // If previous occupant at `obj_addr` wasn't explicitly closed, close it first
                if let Some(old_seq) = active_addr_to_seq.insert(a.obj_addr, a.seq) {
                    if let Some(old) = live_by_seq.remove(&old_seq) {
                        cur_live_count = cur_live_count.saturating_sub(1);
                        cur_live_bytes = cur_live_bytes.saturating_sub(old.alloc.slot_size as u64);
                    }
                }

                total_alloc_count += 1;
                total_alloc_slot_bytes += a.slot_size as u64;
                total_alloc_req_bytes += a.req_size as u64;
                cur_live_count += 1;
                cur_live_bytes += a.slot_size as u64;
                if cur_live_count > peak_live_count {
                    peak_live_count = cur_live_count;
                }
                if cur_live_bytes > peak_live_bytes {
                    peak_live_bytes = cur_live_bytes;
                }

                let ta = type_acc.entry(a.type_id).or_default();
                ta.alloc_count += 1;
                ta.alloc_slot_bytes += a.slot_size as u64;
                ta.alloc_req_bytes += a.req_size as u64;

                if a.stack_id != 0 {
                    let sa = stack_acc.entry(a.stack_id).or_default();
                    sa.alloc_count += 1;
                    sa.alloc_bytes += a.slot_size as u64;
                    *sa.by_type.entry(a.type_id).or_insert(0) += a.slot_size as u64;
                }

                live_by_seq.insert(a.seq, LiveEntry { alloc: a.clone() });
            }
            GcaTimelineEvent::Free(f) => {
                let matched = if f.seq != 0 {
                    live_by_seq.remove(&f.seq)
                } else if let Some(seq) = active_addr_to_seq.remove(&f.obj_addr) {
                    live_by_seq.remove(&seq)
                } else {
                    None
                };

                if let Some(entry) = matched {
                    if active_addr_to_seq.get(&entry.alloc.obj_addr) == Some(&entry.alloc.seq) {
                        active_addr_to_seq.remove(&entry.alloc.obj_addr);
                    }
                    let sz = entry.alloc.slot_size as u64;
                    total_free_count += 1;
                    total_free_slot_bytes += sz;
                    cur_live_count = cur_live_count.saturating_sub(1);
                    cur_live_bytes = cur_live_bytes.saturating_sub(sz);

                    let survived_gcs = f.gc_no.saturating_sub(entry.alloc.gc_no);
                    let bucket = match survived_gcs {
                        0..=1 => 0,
                        2..=3 => 1,
                        4..=19 => 2,
                        _ => 3,
                    };
                    hist_counts[bucket] += 1;
                    hist_bytes[bucket] += sz;

                    let ta = type_acc.entry(entry.alloc.type_id).or_default();
                    ta.free_count += 1;
                    ta.free_slot_bytes += sz;
                    if survived_gcs <= 1 && entry.alloc.kind != GcaAllocKind::BaselineLive {
                        ta.ephemeral_count += 1;
                        ephemeral_churn_bytes += sz;
                    }

                    if entry.alloc.stack_id != 0 {
                        let sa = stack_acc.entry(entry.alloc.stack_id).or_default();
                        sa.free_count += 1;
                        if survived_gcs <= 1 && entry.alloc.kind != GcaAllocKind::BaselineLive {
                            sa.ephemeral_bytes += sz;
                        }
                    }
                } else {
                    unmatched_free_events += 1;
                }
            }
            GcaTimelineEvent::GcCycle(g) => {
                gc_cycles.push(g.clone());
            }
            GcaTimelineEvent::Frame(m) => {
                phases.push(m.clone());
            }
        }
    }

    // Tally remaining live objects
    for entry in live_by_seq.values() {
        let a = &entry.alloc;
        let sz = a.slot_size as u64;
        let frag = a.slot_size.saturating_sub(a.req_size) as u64;
        let ta = type_acc.entry(a.type_id).or_default();
        ta.live_count += 1;
        ta.live_slot_bytes += sz;
        ta.live_frag_bytes += frag;

        if a.stack_id != 0 {
            let sa = stack_acc.entry(a.stack_id).or_default();
            sa.live_count += 1;
            sa.live_bytes += sz;
        }
    }

    let mut all_types: Vec<TypeAllocFreeStats> = type_acc
        .into_iter()
        .map(|(tid, acc)| TypeAllocFreeStats {
            type_id: tid,
            type_name: session.type_name(tid).to_string(),
            alloc_count: acc.alloc_count,
            alloc_slot_bytes: acc.alloc_slot_bytes,
            alloc_req_bytes: acc.alloc_req_bytes,
            free_count: acc.free_count,
            free_slot_bytes: acc.free_slot_bytes,
            live_count: acc.live_count,
            live_slot_bytes: acc.live_slot_bytes,
            internal_frag_bytes: acc.live_frag_bytes,
            ephemeral_0_1_gc_count: acc.ephemeral_count,
            ephemeral_ratio_pct: if acc.alloc_count > 0 {
                (acc.ephemeral_count as f64 * 100.0) / (acc.alloc_count as f64)
            } else {
                0.0
            },
        })
        .collect();

    all_types.sort_by(|a, b| {
        b.live_slot_bytes
            .cmp(&a.live_slot_bytes)
            .then_with(|| b.alloc_slot_bytes.cmp(&a.alloc_slot_bytes))
    });
    let top_live_types: Vec<TypeAllocFreeStats> = all_types.iter().take(top_n).cloned().collect();

    let mut top_churn_types = all_types;
    top_churn_types.sort_by(|a, b| {
        b.alloc_slot_bytes
            .cmp(&a.alloc_slot_bytes)
            .then_with(|| b.ephemeral_0_1_gc_count.cmp(&a.ephemeral_0_1_gc_count))
    });
    top_churn_types.truncate(top_n);

    let mut top_callstacks: Vec<StackAllocHotspot> = stack_acc
        .into_iter()
        .map(|(sid, sa)| {
            let frames_hex = session
                .stacks
                .get(&sid)
                .map(|s| {
                    s.frames
                        .iter()
                        .take(6)
                        .map(|ip| format!("0x{:X}", ip))
                        .collect()
                })
                .unwrap_or_default();
            let dom_tid = sa
                .by_type
                .into_iter()
                .max_by_key(|(_, bytes)| *bytes)
                .map(|(tid, _)| tid)
                .unwrap_or(0);
            StackAllocHotspot {
                stack_id: sid,
                top_frames_hex: frames_hex,
                dominant_type: session.type_name(dom_tid).to_string(),
                alloc_count: sa.alloc_count,
                alloc_bytes: sa.alloc_bytes,
                free_count: sa.free_count,
                live_count: sa.live_count,
                live_bytes: sa.live_bytes,
                ephemeral_bytes: sa.ephemeral_bytes,
            }
        })
        .collect();
    top_callstacks.sort_by(|a, b| {
        b.live_bytes
            .cmp(&a.live_bytes)
            .then_with(|| b.alloc_bytes.cmp(&a.alloc_bytes))
    });
    top_callstacks.truncate(top_n);

    // Optional `A -> B -> A'` Phase Window Leak Analysis:
    // Finds all objects allocated strictly inside `(enter_seq ..= return_seq]` that remain LIVE at `as_of_time_us` (after post-return GCs)!
    let resolved_window = resolve_phase_window(&phases, enter_phase, return_phase);
    let window_leak = resolved_window.map(|(enter_m, return_m)| {
        let mut win_alloc_cnt = 0u64;
        let mut win_alloc_bytes = 0u64;
        for ev in &session.events {
            if let GcaTimelineEvent::Alloc(a) = ev {
                if let Some(lim) = as_of_time_us {
                    if a.timestamp_us > lim {
                        break;
                    }
                }
                if a.seq > enter_m.after_alloc_seq && a.seq <= return_m.after_alloc_seq {
                    win_alloc_cnt += 1;
                    win_alloc_bytes += a.slot_size as u64;
                }
            }
        }

        let mut leak_by_type: FxHashMap<u32, (u64, u64, u64)> = FxHashMap::default();
        let mut leaked_cnt = 0u64;
        let mut leaked_bytes = 0u64;
        for entry in live_by_seq.values() {
            let a = &entry.alloc;
            if a.seq > enter_m.after_alloc_seq && a.seq <= return_m.after_alloc_seq {
                leaked_cnt += 1;
                leaked_bytes += a.slot_size as u64;
                let e = leak_by_type.entry(a.type_id).or_insert((0, 0, 0));
                e.0 += 1;
                e.1 += a.slot_size as u64;
                e.2 += a.req_size as u64;
            }
        }

        let mut top_leaked: Vec<TypeAllocFreeStats> = leak_by_type
            .into_iter()
            .map(|(tid, (cnt, slot_b, req_b))| TypeAllocFreeStats {
                type_id: tid,
                type_name: session.type_name(tid).to_string(),
                alloc_count: cnt,
                alloc_slot_bytes: slot_b,
                alloc_req_bytes: req_b,
                free_count: 0,
                free_slot_bytes: 0,
                live_count: cnt,
                live_slot_bytes: slot_b,
                internal_frag_bytes: slot_b.saturating_sub(req_b),
                ephemeral_0_1_gc_count: 0,
                ephemeral_ratio_pct: 0.0,
            })
            .collect();
        top_leaked.sort_by(|a, b| b.live_slot_bytes.cmp(&a.live_slot_bytes));
        top_leaked.truncate(top_n);

        WindowLeakReport {
            enter_phase: enter_m.label.clone(),
            return_phase: return_m.label.clone(),
            window_alloc_count: win_alloc_cnt,
            window_alloc_bytes: win_alloc_bytes,
            leaked_at_end_count: leaked_cnt,
            leaked_at_end_bytes: leaked_bytes,
            top_leaked_types: top_leaked,
        }
    });

    let duration_ms = (max_ts_us as f64) / 1000.0;
    let alloc_rate_mib_per_sec = if max_ts_us > 0 {
        (total_alloc_slot_bytes as f64 / (1024.0 * 1024.0)) / (max_ts_us as f64 / 1_000_000.0)
    } else {
        0.0
    };
    let ephemeral_churn_pct = if total_alloc_slot_bytes > 0 {
        (ephemeral_churn_bytes as f64 * 100.0) / (total_alloc_slot_bytes as f64)
    } else {
        0.0
    };

    let labels = [
        "0–1 GC (Ephemeral Churn)",
        "2–3 GCs (Short-Lived / Resurrected Finalizers)",
        "4–19 GCs (Incremental Generational Survivors)",
        "20+ GCs (Long-Lived / Tenured)",
    ];
    let lifetime_histogram = (0..4)
        .map(|i| LifetimeGenerationBucket {
            survived_gc_cycles_label: labels[i].to_string(),
            freed_objects: hist_counts[i],
            freed_bytes: hist_bytes[i],
        })
        .collect();

    GcaAnalysisReport {
        mode_label: session.header.mode.label().to_string(),
        platform: session.header.platform,
        sample_bytes: session.header.sample_bytes,
        duration_ms,
        total_alloc_count,
        total_alloc_slot_bytes,
        total_alloc_req_bytes,
        total_internal_frag_bytes: total_alloc_slot_bytes.saturating_sub(total_alloc_req_bytes),
        total_free_count,
        total_free_slot_bytes,
        unmatched_free_events,
        address_reuse_count,
        peak_live_count,
        peak_live_bytes,
        final_live_count: cur_live_count,
        final_live_bytes: cur_live_bytes,
        alloc_rate_mib_per_sec,
        ephemeral_churn_bytes,
        ephemeral_churn_pct,
        gc_cycles,
        phases,
        top_live_types,
        top_churn_types,
        top_callstacks,
        lifetime_histogram,
        window_leak,
    }
}

fn resolve_phase_window<'a>(
    phases: &'a [GcaFrameMarker],
    enter_phase: Option<&str>,
    return_phase: Option<&str>,
) -> Option<(&'a GcaFrameMarker, &'a GcaFrameMarker)> {
    if let (Some(ep), Some(rp)) = (enter_phase, return_phase) {
        let e = phases
            .iter()
            .find(|m| m.label.eq_ignore_ascii_case(ep) || m.label.contains(ep))?;
        let r = phases
            .iter()
            .rev()
            .find(|m| m.label.eq_ignore_ascii_case(rp) || m.label.contains(rp))?;
        if r.after_alloc_seq >= e.after_alloc_seq {
            return Some((e, r));
        }
    }
    // Auto-detect standard `Enter*` -> `Return*` markers if present in stream
    let named: Vec<&GcaFrameMarker> = phases.iter().filter(|m| !m.label.is_empty()).collect();
    if named.len() >= 2 {
        let e = named
            .iter()
            .copied()
            .find(|m| m.label.contains("EnterBattle"))
            .or_else(|| named.iter().copied().find(|m| m.label.starts_with("Enter")));
        let r = named
            .iter()
            .rev()
            .copied()
            .find(|m| m.label.contains("Return") || m.label.contains("Exit"));
        if let (Some(em), Some(rm)) = (e, r) {
            if rm.after_alloc_seq > em.after_alloc_seq {
                return Some((em, rm));
            }
        }
    }
    None
}

// =============================================================================
// Synthetic `.gca` Stream Builder (for CLI testing & unit verification)
// =============================================================================
pub fn build_synthetic_gca_bytes(mode: GcaTrackMode) -> Vec<u8> {
    let mut out = Vec::new();
    out.write_u32::<LittleEndian>(UGCA_MAGIC).unwrap();
    out.write_u16::<LittleEndian>(UGCA_VERSION).unwrap();
    out.write_u8(mode.to_u8()).unwrap();
    out.write_u8(GcaPlatform::Ios.to_u8()).unwrap();
    out.write_u8(8).unwrap();
    out.extend_from_slice(&[0u8; 3]);
    out.write_u32::<LittleEndian>(0x06).unwrap(); // callstacks + baseline
    out.write_u64::<LittleEndian>(0).unwrap(); // 100% exact
    out.write_u64::<LittleEndian>(1_765_000_000_000).unwrap();

    let emit_rec = |out: &mut Vec<u8>, tag: u8, sub: u8, payload: &[u8]| {
        out.write_u8(tag).unwrap();
        out.write_u8(sub).unwrap();
        out.write_u16::<LittleEndian>(payload.len() as u16).unwrap();
        out.extend_from_slice(payload);
    };

    // Type defs
    for (tid, inst, flags, name) in [
        (1u32, 64u32, 0u16, "Game.Core.GameManager"),
        (2u32, 128u32, 0u16, "Game.Battle.BattleUnit"),
        (3u32, 32u32, 2u16, "System.Byte[]"),
        (4u32, 64u32, 0u16, "Game.Battle.NativeFxFinalizable"),
    ] {
        let mut p = Vec::new();
        p.write_u32::<LittleEndian>(tid).unwrap();
        p.write_u32::<LittleEndian>(inst).unwrap();
        p.write_u16::<LittleEndian>(flags).unwrap();
        p.write_u16::<LittleEndian>(name.len() as u16).unwrap();
        p.extend_from_slice(name.as_bytes());
        emit_rec(&mut out, 1, 0, &p);
    }

    // Stack def #1
    {
        let mut p = Vec::new();
        p.write_u32::<LittleEndian>(1).unwrap();
        p.write_u16::<LittleEndian>(2).unwrap();
        p.write_u16::<LittleEndian>(0).unwrap();
        p.write_u64::<LittleEndian>(0x10040_2180).unwrap();
        p.write_u64::<LittleEndian>(0x10040_1040).unwrap();
        emit_rec(&mut out, 2, 0, &p);
    }

    let emit_alloc = |out: &mut Vec<u8>,
                      seq: u64,
                      ts: u64,
                      addr: u64,
                      req: u32,
                      slot: u32,
                      tid: u32,
                      gc_no: u32,
                      kind: u8| {
        let mut p = Vec::new();
        p.write_u64::<LittleEndian>(seq).unwrap();
        p.write_u64::<LittleEndian>(ts).unwrap();
        p.write_u64::<LittleEndian>(addr).unwrap();
        p.write_u32::<LittleEndian>(req).unwrap();
        p.write_u32::<LittleEndian>(slot).unwrap();
        p.write_u32::<LittleEndian>(tid).unwrap();
        p.write_u32::<LittleEndian>(1).unwrap();
        p.write_u32::<LittleEndian>(101).unwrap();
        p.write_u32::<LittleEndian>(gc_no).unwrap();
        emit_rec(out, 4, kind, &p);
    };

    let emit_free =
        |out: &mut Vec<u8>, seq: u64, ts: u64, addr: u64, slot: u32, gc_no: u32, reason: u8| {
            let mut p = Vec::new();
            p.write_u64::<LittleEndian>(seq).unwrap();
            p.write_u64::<LittleEndian>(ts).unwrap();
            p.write_u64::<LittleEndian>(addr).unwrap();
            p.write_u32::<LittleEndian>(slot).unwrap();
            p.write_u32::<LittleEndian>(gc_no).unwrap();
            emit_rec(out, 5, reason, &p);
        };

    let emit_phase = |out: &mut Vec<u8>, ts: u64, frame: u32, label: &str| {
        let mut p = Vec::new();
        p.write_u64::<LittleEndian>(ts).unwrap();
        p.write_u32::<LittleEndian>(frame).unwrap();
        p.write_u16::<LittleEndian>(label.len() as u16).unwrap();
        p.write_u16::<LittleEndian>(0).unwrap();
        p.extend_from_slice(label.as_bytes());
        emit_rec(out, 7, 1, &p);
    };

    // Baseline singleton
    emit_alloc(&mut out, 1, 100, 0x2000_0000, 64, 64, 1, 1, 3);
    emit_phase(&mut out, 1_000, 10, "EnterBattle");
    // Leaked BattleUnit (seq=2) + Ephemeral Byte[] (seq=3) + Resurrected Finalizable (seq=4)
    emit_alloc(&mut out, 2, 2_000, 0x2000_1000, 120, 128, 2, 1, 0);
    emit_alloc(&mut out, 3, 3_000, 0x2000_2000, 4000, 4096, 3, 1, 2);
    emit_alloc(&mut out, 4, 3_500, 0x2000_3000, 64, 64, 4, 1, 0);

    // GC #2 reclaims Byte[] (seq=3), while Finalizable (seq=4) survives one extra cycle via resurrection
    emit_free(&mut out, 3, 10_000, 0x2000_2000, 4096, 2, 0);
    emit_phase(&mut out, 20_000, 50, "ReturnedLobby");
    // GC #3 reclaims Finalizable (seq=4), then reuses 0x2000_3000 for seq=5!
    emit_free(&mut out, 4, 25_000, 0x2000_3000, 64, 3, 0);
    emit_alloc(&mut out, 5, 26_000, 0x2000_3000, 64, 64, 1, 3, 0);
    emit_free(&mut out, 5, 30_000, 0x2000_3000, 64, 4, 0);

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_allocations_do_not_hide_following_records() {
        for len in 44..48 {
            let mut raw = build_synthetic_gca_bytes(GcaTrackMode::PlanAIl2CppMarkBit);
            let mut record = vec![4, 0, len, 0];
            record.resize(4 + usize::from(len), 0);
            raw.splice(32..32, record);
            let session = GcaSession::from_bytes(&raw).unwrap();
            assert_eq!(analyze_gca_session(&session, None, None, None, 10).total_alloc_count, 5);
        }
    }

    #[test]
    fn roundtrip_synthetic_gca_and_verify_exact_malloc_free_pairing() {
        let raw = build_synthetic_gca_bytes(GcaTrackMode::PlanAIl2CppMarkBit);
        let session = GcaSession::from_bytes(&raw).unwrap();
        let report = analyze_gca_session(&session, None, None, None, 10);

        assert_eq!(report.total_alloc_count, 5);
        assert_eq!(report.total_free_count, 3);
        assert_eq!(report.unmatched_free_events, 0);
        assert_eq!(report.address_reuse_count, 1); // 0x2000_3000 reused cleanly across seq=4 and seq=5
        assert_eq!(report.final_live_count, 2); // GameManager (64B) + leaked BattleUnit (128B)
        assert_eq!(report.final_live_bytes, 192);

        // Verify `EnterBattle -> ReturnedLobby` window leak pinpoints ONLY the leaked BattleUnit (128B)!
        let win = report.window_leak.expect("auto-detected window leak");
        assert_eq!(win.enter_phase, "EnterBattle");
        assert_eq!(win.return_phase, "ReturnedLobby");
        assert_eq!(win.leaked_at_end_count, 1);
        assert_eq!(win.leaked_at_end_bytes, 128);
        assert_eq!(win.top_leaked_types[0].type_name, "Game.Battle.BattleUnit");
    }
}
