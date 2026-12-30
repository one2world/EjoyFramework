use crate::unity_views::format_bytes;
use anyhow::{anyhow, bail, Context, Result};
use byteorder::{LittleEndian, WriteBytesExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

pub const PD3U_MAGIC_LE: u32 = 0x5533_4450; // b"PD3U"
pub const PD3U_MAGIC_BE: u32 = 0x5044_3355;
pub const PD3U_BLOCK_HEADER_SIG: u32 = 0xB10C_7EAD;
pub const PD3U_BLOCK_FOOTER_SIG: u32 = 0xB10C_F007;
pub const PD3U_SESSION_THREAD_ID: u64 = u64::MAX;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pd3uStreamHeader {
    pub is_little_endian: bool,
    pub platform_id: u16,
    pub platform_name: String,
    pub data_version: u32,
    pub tick_numer: u64,
    pub tick_denom: u64,
    pub main_thread_id: u64,
    pub unity_version: Option<String>,
}

impl Pd3uStreamHeader {
    #[inline]
    pub fn ticks_to_ns(&self, ticks: u64) -> u64 {
        if self.tick_denom == 0 || (self.tick_numer == 1 && self.tick_denom == 1) {
            ticks
        } else {
            let num = self.tick_numer.max(1) as u128;
            let den = self.tick_denom as u128;
            ((ticks as u128).saturating_mul(num) / den) as u64
        }
    }
}

fn runtime_platform_name(id: u16) -> &'static str {
    unity_snap_format::runtime_platform_name(id as i32)
}

/// Official `Unity.Profiling.LowLevel.MarkerFlags` bitmask constants (`UnityEngine.CoreModule`).
pub mod marker_flags {
    pub const SCRIPT: u16 = 0x0002;
    pub const AVAILABILITY_EDITOR: u16 = 0x0004;
    pub const AVAILABILITY_NON_DEV: u16 = 0x0008;
    pub const WARNING: u16 = 0x0010;
    pub const SCRIPT_INVOKE: u16 = 0x0020;
    pub const SCRIPT_DEEP_PROFILER: u16 = 0x0040;
    pub const COUNTER: u16 = 0x0080;
    pub const SAMPLE_GPU: u16 = 0x0100;
}

/// Official Unity `profiling::BuiltinCategory` IDs (`s_ProfilerCategoryBuiltin` in Unity C++).
pub fn builtin_category_name(id: u16) -> Option<&'static str> {
    match id {
        0 => Some("Render"),
        1 => Some("Scripts"),
        2 => Some("ManagedJobs"),
        3 => Some("BurstJobs"),
        4 => Some("GUI"),
        5 => Some("Physics"),
        6 => Some("Animation"),
        7 => Some("AI"),
        8 => Some("Audio"),
        11 => Some("Particles"),
        13 => Some("Lighting"),
        15 => Some("Loading"),
        16 => Some("Vr"),
        22 => Some("Memory"),
        23 => Some("Internal"),
        24 => Some("VSync"),
        29 => Some("Physics2D"),
        31 => Some("UI"),
        33 => Some("FileIO"),
        _ => None,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfilerCategory {
    pub id: u16,
    pub color: u16,
    pub flags: u16,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkerMetadataDesc {
    pub data_type: u8,
    pub unit: u8,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfilerMarker {
    pub id: u32,
    pub flags: u16,
    pub category_id: u16,
    pub name: String,
    pub metadata_descs: Vec<MarkerMetadataDesc>,
}

impl ProfilerMarker {
    pub fn is_counter(&self) -> bool {
        (self.flags & marker_flags::COUNTER) != 0
    }

    pub fn is_script(&self) -> bool {
        (self.flags
            & (marker_flags::SCRIPT
                | marker_flags::SCRIPT_INVOKE
                | marker_flags::SCRIPT_DEEP_PROFILER))
            != 0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfilerThread {
    pub thread_id: u64,
    pub os_thread_id: u64,
    pub index: u32,
    pub name: String,
    pub group: String,
}

impl ProfilerThread {
    pub fn full_name(&self) -> String {
        if self.group.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.group, self.name)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SampleMetadataValue {
    Int64(i64),
    UInt64(u64),
    Float64(f64),
    Text(String),
    Bytes(Vec<u8>),
}

impl SampleMetadataValue {
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Self::Int64(v) if v >= 0 => Some(v as u64),
            Self::UInt64(v) => Some(v),
            Self::Float64(v) if v >= 0.0 => Some(v as u64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Self::Int64(v) => Some(v as f64),
            Self::UInt64(v) => Some(v as f64),
            Self::Float64(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleMetadataPhase {
    Begin,
    End,
    Point,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SampleMetadataEntry {
    pub slot: usize,
    pub tag: u8,
    pub phase: SampleMetadataPhase,
    pub value: SampleMetadataValue,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompletedSample {
    pub marker_id: u32,
    pub depth: u16,
    pub parent_marker_id: Option<u32>,
    pub start_ns: u64,
    pub duration_ns: u64,
    pub children_ns: u64,
    pub instance_id: Option<i64>,
    pub gc_alloc_bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<SampleMetadataEntry>,
}

impl CompletedSample {
    #[inline]
    pub fn self_ns(&self) -> u64 {
        self.duration_ns.saturating_sub(self.children_ns)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThreadFrameSlice {
    pub thread_id: u64,
    pub start_ns: Option<u64>,
    pub end_ns: Option<u64>,
    pub active_root_ns: u64,
    pub wait_ns: u64,
    pub gc_alloc_bytes: u64,
    pub gc_alloc_count: usize,
    pub samples: Vec<CompletedSample>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfilerFrame {
    pub frame_index: u32,
    pub session_start_ns: Option<u64>,
    pub session_end_ns: Option<u64>,
    pub duration_ns: u64,
    pub main_thread_busy_ns: u64,
    pub main_thread_wait_ns: u64,
    pub render_thread_busy_ns: u64,
    pub worker_threads_busy_ns: u64,
    pub gc_alloc_bytes: u64,
    pub gc_alloc_count: usize,
    pub threads: BTreeMap<u64, ThreadFrameSlice>,
    pub counters: HashMap<u32, f64>,
}

impl ProfilerFrame {
    pub fn frame_ms(&self) -> f64 {
        self.duration_ns as f64 / 1_000_000.0
    }
}

/// Complete parsed Unity `PD3U` CPU / Frame Profiler session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CpuProfileSession {
    pub source_name: String,
    pub raw_byte_len: usize,
    pub header: Pd3uStreamHeader,
    pub categories: HashMap<u16, ProfilerCategory>,
    pub markers: HashMap<u32, ProfilerMarker>,
    pub threads: BTreeMap<u64, ProfilerThread>,
    pub native_types: HashMap<u32, String>,
    pub unity_objects: HashMap<i64, String>,
    pub frames: Vec<ProfilerFrame>,
    pub total_blocks: usize,
}

struct BinCursor<'a> {
    buf: &'a [u8],
    pos: usize,
    is_le: bool,
}

impl<'a> BinCursor<'a> {
    fn new(buf: &'a [u8], is_le: bool) -> Self {
        Self {
            buf,
            pos: 0,
            is_le,
        }
    }

    #[inline]
    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Result<u8> {
        if self.pos + 1 > self.buf.len() {
            bail!("EOF reading u8");
        }
        let v = self.buf[self.pos];
        self.pos += 1;
        Ok(v)
    }

    fn read_u16(&mut self) -> Result<u16> {
        if self.pos + 2 > self.buf.len() {
            bail!("EOF reading u16");
        }
        let arr: [u8; 2] = self.buf[self.pos..self.pos + 2].try_into().unwrap();
        self.pos += 2;
        Ok(if self.is_le {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    }

    fn read_u32(&mut self) -> Result<u32> {
        if self.pos + 4 > self.buf.len() {
            bail!("EOF reading u32");
        }
        let arr: [u8; 4] = self.buf[self.pos..self.pos + 4].try_into().unwrap();
        self.pos += 4;
        Ok(if self.is_le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    }

    fn read_i32(&mut self) -> Result<i32> {
        Ok(self.read_u32()? as i32)
    }

    fn read_u64(&mut self) -> Result<u64> {
        if self.pos + 8 > self.buf.len() {
            bail!("EOF reading u64");
        }
        let arr: [u8; 8] = self.buf[self.pos..self.pos + 8].try_into().unwrap();
        self.pos += 8;
        Ok(if self.is_le {
            u64::from_le_bytes(arr)
        } else {
            u64::from_be_bytes(arr)
        })
    }

    fn read_i64(&mut self) -> Result<i64> {
        Ok(self.read_u64()? as i64)
    }

    fn read_f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    fn read_f64(&mut self) -> Result<f64> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    fn skip(&mut self, n: usize) -> Result<()> {
        if self.pos.saturating_add(n) > self.buf.len() {
            bail!("EOF skipping {n} bytes");
        }
        self.pos += n;
        Ok(())
    }

    fn read_len_prefixed_string(&mut self) -> Result<String> {
        let len = self.read_u32()? as usize;
        if self.pos.saturating_add(len) > self.buf.len() {
            bail!("EOF reading string of len {len}");
        }
        let s = String::from_utf8_lossy(&self.buf[self.pos..self.pos + len]).into_owned();
        self.pos += len;
        Ok(s)
    }

    fn skip_vec_elem(&mut self, elem_size: usize) -> Result<()> {
        let cnt = self.read_u32()? as usize;
        let bytes = cnt
            .checked_mul(elem_size)
            .ok_or_else(|| anyhow!("Vector byte count overflow"))?;
        self.skip(bytes)
    }
}

#[derive(Clone, Debug)]
struct OpenSample {
    marker_id: u32,
    start_ns: u64,
    children_ns: u64,
    instance_id: Option<i64>,
    gc_alloc_bytes: u64,
    metadata: Vec<SampleMetadataEntry>,
}

#[derive(Clone, Copy)]
enum MetadataTarget {
    Open(usize),
    Completed { frame_index: u32, sample_index: usize },
}

#[derive(Default)]
struct PendingMetadataContinuation {
    remaining_items: usize,
    next_slot: usize,
    partial: Option<PartialMetadata>,
    target_marker_id: u32,
    is_counter_event: bool,
    target: Option<MetadataTarget>,
    phase: Option<SampleMetadataPhase>,
}

struct PartialMetadata {
    tag: u8,
    bytes: Vec<u8>,
    // Blob length prefix can itself be split over blocks.
    value_len: Option<usize>,
}

struct ThreadParseState {
    thread_id: u64,
    current_frame_index: Option<u32>,
    explicit_frame: bool,
    open_stack: Vec<OpenSample>,
    pending_meta: PendingMetadataContinuation,
}

impl ThreadParseState {
    fn new(thread_id: u64) -> Self {
        Self {
            thread_id,
            current_frame_index: None,
            explicit_frame: false,
            open_stack: Vec::with_capacity(32),
            pending_meta: PendingMetadataContinuation::default(),
        }
    }
}

pub fn is_idle_or_wait_marker(name: &str) -> bool {
    matches!(
        name,
        "WaitForTargetFPS"
            | "Gfx.WaitForPresentOnGfxThread"
            | "Gfx.WaitForPresent"
            | "Gfx.WaitForCommands"
            | "Gfx.WaitForGfxCommandsFromMainThread"
            | "Gfx.WaitForRenderThread"
            | "Semaphore.WaitForSignal"
            | "Idle"
            | "Sleep"
            | "WaitForJobGroupID"
            | "Job.WaitForJobs"
    )
}

pub fn is_profiler_overhead_name(name: &str) -> bool {
    name.starts_with("Profiler.") || name == "EditorOverhead"
}

pub fn is_marker_wait(
    marker: Option<&ProfilerMarker>,
    categories: &HashMap<u16, ProfilerCategory>,
) -> bool {
    let Some(m) = marker else {
        return false;
    };
    if is_idle_or_wait_marker(&m.name) {
        return true;
    }
    let cat_name = categories
        .get(&m.category_id)
        .map(|c| c.name.as_str())
        .or_else(|| builtin_category_name(m.category_id))
        .unwrap_or("");
    cat_name.eq_ignore_ascii_case("VSync")
}

pub(crate) fn is_render_thread_info(t: Option<&ProfilerThread>) -> bool {
    let Some(info) = t else {
        return false;
    };
    matches!(
        info.group.as_str(),
        "RenderThread" | "Render Thread" | "Graphics" | "GfxDevice"
    ) || matches!(
        info.name.as_str(),
        "UnityGfxDeviceWorker" | "RenderThread" | "Render Thread" | "GfxDeviceWorker"
    )
}

fn is_ui_category_name(cat_name: &str) -> bool {
    matches!(
        cat_name,
        "GUI" | "UI" | "UI Render" | "UI Details" | "UISystem" | "UIToolkit" | "IMGUI"
    )
}

impl CpuProfileSession {
    pub fn load_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let p = path.as_ref();
        let bytes = fs::read(p)
            .with_context(|| format!("Failed to read Unity Profiler .raw file {}", p.display()))?;
        Self::from_bytes(p.display().to_string(), &bytes)
    }

    pub fn from_bytes(source_name: impl Into<String>, bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 36 {
            bail!(
                "Invalid Unity Profiler PD3U file ({} bytes < 36-byte header)",
                bytes.len()
            );
        }

        let magic_raw = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        let is_le = if magic_raw == PD3U_MAGIC_LE {
            bytes[4] == 1
        } else if magic_raw == PD3U_MAGIC_BE {
            false
        } else {
            bail!(
                "Invalid Unity Profiler magic: 0x{magic_raw:08X} (expected 0x{PD3U_MAGIC_LE:08X} 'PD3U')"
            );
        };

        let mut hdr_cur = BinCursor::new(bytes, is_le);
        let _magic = hdr_cur.read_u32()?;
        let _endian = hdr_cur.read_u8()?;
        let _reserved = hdr_cur.read_u8()?;
        let platform_id = hdr_cur.read_u16()?;
        let data_version = hdr_cur.read_u32()?;
        let tick_numer = hdr_cur.read_u64()?;
        let tick_denom = hdr_cur.read_u64()?;
        let main_thread_id = hdr_cur.read_u64()?;
        let unity_version = if data_version >= 0x2021_1028 && bytes.len() >= 56 {
            let v0 = hdr_cur.read_u32()?;
            let v1 = hdr_cur.read_u32()?;
            let v2 = hdr_cur.read_u32()?;
            let v3 = hdr_cur.read_u32()?;
            let _v4 = hdr_cur.read_u32()?;
            if v0 > 0 {
                Some(format!("{v0}.{v1}.{v2}f{v3}"))
            } else {
                None
            }
        } else {
            None
        };

        let header = Pd3uStreamHeader {
            is_little_endian: is_le,
            platform_id,
            platform_name: runtime_platform_name(platform_id).to_string(),
            data_version,
            tick_numer,
            tick_denom,
            main_thread_id,
            unity_version,
        };

        // Scan all self-framing blocks (`0xB10C7EAD` .. `0xB10CF007`)
        let mut raw_blocks: Vec<(u64, &[u8])> = Vec::new();
        let mut pos = hdr_cur.pos;
        while pos + 28 <= bytes.len() {
            let mut bcur = BinCursor::new(&bytes[pos..pos + 20], is_le);
            let sig = bcur.read_u32()?;
            if sig != PD3U_BLOCK_HEADER_SIG {
                break;
            }
            let _flags = bcur.read_u32()?;
            let thread_id = bcur.read_u64()?;
            let payload_size = bcur.read_u32()? as usize;
            if payload_size > 32 * 1024 * 1024 {
                break;
            }
            let total = 20 + payload_size + 8;
            if pos + total > bytes.len() {
                // Gracefully stop at truncated trailing block
                break;
            }
            let footer_off = pos + 20 + payload_size;
            let mut fcur = BinCursor::new(&bytes[footer_off..footer_off + 8], is_le);
            let _footer_w0 = fcur.read_u32()?;
            let footer_sig = fcur.read_u32()?;
            if footer_sig != PD3U_BLOCK_FOOTER_SIG {
                break;
            }
            raw_blocks.push((thread_id, &bytes[pos + 20..footer_off]));
            pos += total;
        }

        let mut categories: HashMap<u16, ProfilerCategory> = HashMap::new();
        let mut markers: HashMap<u32, ProfilerMarker> = HashMap::new();
        let mut threads: BTreeMap<u64, ProfilerThread> = BTreeMap::new();
        let mut native_types: HashMap<u32, String> = HashMap::new();
        let mut unity_objects: HashMap<i64, String> = HashMap::new();
        let mut frames_map: BTreeMap<u32, ProfilerFrame> = BTreeMap::new();
        let mut gc_alloc_marker_ids: std::collections::HashSet<u32> =
            std::collections::HashSet::new();

        // Pass 1: Parse all Global `SessionDeserializer` blocks (`thread_id == u64::MAX`)
        // so 100% of MarkerInfo, CategoryInfo, ThreadInfo, and FrameInfo symbols exist upfront!
        for &(tid, payload) in &raw_blocks {
            if tid != PD3U_SESSION_THREAD_ID {
                continue;
            }
            let mut cur = BinCursor::new(payload, is_le);
            while cur.remaining() >= 2 {
                let Ok(opcode) = cur.read_u16() else {
                    break;
                };
                let step: Result<()> = (|| {
                    match opcode {
                        0x0000 => {
                            // FrameInfo
                            let flags = cur.read_u32()?;
                            let ts_raw = cur.read_u64()?;
                            let frame_idx = cur.read_u32()?;
                            if frame_idx != u32::MAX {
                                let ts_ns = header.ticks_to_ns(ts_raw);
                                let f = frames_map.entry(frame_idx).or_insert_with(|| ProfilerFrame {
                                    frame_index: frame_idx,
                                    session_start_ns: None,
                                    session_end_ns: None,
                                    duration_ns: 0,
                                    main_thread_busy_ns: 0,
                                    main_thread_wait_ns: 0,
                                    render_thread_busy_ns: 0,
                                    worker_threads_busy_ns: 0,
                                    gc_alloc_bytes: 0,
                                    gc_alloc_count: 0,
                                    threads: BTreeMap::new(),
                                    counters: HashMap::new(),
                                });
                                if (flags & 1) != 0 {
                                    f.session_start_ns = Some(
                                        f.session_start_ns.map_or(ts_ns, |old| old.min(ts_ns)),
                                    );
                                } else {
                                    f.session_end_ns =
                                        Some(f.session_end_ns.map_or(ts_ns, |old| old.max(ts_ns)));
                                }
                            }
                        }
                        0x0001 => {
                            // MarkerInfo
                            let marker_id = cur.read_u32()?;
                            let flags = cur.read_u16()?;
                            let category_id = cur.read_u16()?;
                            let name = cur.read_len_prefixed_string()?;
                            let meta_cnt = cur.read_u8()? as usize;
                            let mut metadata_descs = Vec::with_capacity(meta_cnt);
                            for _ in 0..meta_cnt {
                                let tu = cur.read_u16()?;
                                let mname = cur.read_len_prefixed_string()?;
                                metadata_descs.push(MarkerMetadataDesc {
                                    data_type: (tu & 0xFF) as u8,
                                    unit: (tu >> 8) as u8,
                                    name: mname,
                                });
                            }
                            if name == "GC.Alloc" {
                                gc_alloc_marker_ids.insert(marker_id);
                            }
                            markers.insert(
                                marker_id,
                                ProfilerMarker {
                                    id: marker_id,
                                    flags,
                                    category_id,
                                    name,
                                    metadata_descs,
                                },
                            );
                        }
                        0x0008 => {
                            // MethodJitInfo
                            let _addr = cur.read_u64()?;
                            let _size = cur.read_u64()?;
                            let _line = cur.read_u32()?;
                            let _method_name = cur.read_len_prefixed_string()?;
                            let _file_name = cur.read_len_prefixed_string()?;
                            let _flags = cur.read_u32()?;
                        }
                        0x000A => {
                            // UnityNativeTypeInfo
                            let id = cur.read_u32()?;
                            let _base_id = cur.read_u32()?;
                            let name = cur.read_len_prefixed_string()?;
                            native_types.insert(id, name);
                        }
                        0x000B => {
                            // UnityObjectInfo (version-switched!)
                            if data_version >= 0x2026_0108 {
                                let eid = cur.read_i64()?;
                                let _rel = cur.read_i64()?;
                                let name = cur.read_len_prefixed_string()?;
                                let _ntype = cur.read_u32()?;
                                let _flags = cur.read_i32()?;
                                let _sz = cur.read_i64()?;
                                let _ptr = cur.read_u64()?;
                                if !name.is_empty() {
                                    unity_objects.insert(eid, name);
                                }
                            } else if data_version >= 0x2022_0328 {
                                let iid = cur.read_i32()? as i64;
                                let _rel = cur.read_i32()?;
                                let name = cur.read_len_prefixed_string()?;
                                let _ntype = cur.read_u32()?;
                                let _flags = cur.read_i32()?;
                                let _sz = cur.read_i64()?;
                                let _ptr = cur.read_u64()?;
                                if !name.is_empty() {
                                    unity_objects.insert(iid, name);
                                }
                            } else {
                                let iid = cur.read_i32()? as i64;
                                let _rel = cur.read_i32()?;
                                let name = cur.read_len_prefixed_string()?;
                                let _ntype = cur.read_u32()?;
                                let _flags = cur.read_i32()?;
                                if !name.is_empty() {
                                    unity_objects.insert(iid, name);
                                }
                            }
                        }
                        0x000C => {
                            // GfxResourceInfo (24 payload bytes after u16 opcode)
                            cur.skip(24)?;
                        }
                        0x0021 => {
                            // ThreadInfo (Unity serializes group first, name second)
                            let thread_id = cur.read_u64()?;
                            let os_thread_id = cur.read_u64()?;
                            let index = cur.read_u32()?;
                            let group = cur.read_len_prefixed_string()?;
                            let name = cur.read_len_prefixed_string()?;
                            threads.insert(
                                thread_id,
                                ProfilerThread {
                                    thread_id,
                                    os_thread_id,
                                    index,
                                    name,
                                    group,
                                },
                            );
                        }
                        0x003E => {
                            // CategoryInfo
                            let id = cur.read_u16()?;
                            let color = cur.read_u16()?;
                            let flags = cur.read_u16()?;
                            let name = cur.read_len_prefixed_string()?;
                            categories.insert(
                                id,
                                ProfilerCategory {
                                    id,
                                    color,
                                    flags,
                                    name,
                                },
                            );
                        }
                        0x003F => {
                            // CategoryState
                            let _cat_id = cur.read_u16()?;
                            let _enabled = cur.read_u16()?;
                        }
                        _ => {
                            bail!("Unknown SessionDeserializer opcode 0x{opcode:04X}");
                        }
                    }
                    Ok(())
                })();
                if step.is_err() {
                    break;
                }
            }
        }

        // Precompute ordered session frame windows so worker threads that don't emit explicit `0x22`
        // frame markers on every frame can still map timestamps onto the enclosing frame!
        let session_windows: Vec<(u32, u64, u64)> = frames_map
            .values()
            .filter_map(|f| match (f.session_start_ns, f.session_end_ns) {
                (Some(s), Some(e)) if e >= s => Some((f.frame_index, s, e)),
                _ => None,
            })
            .collect();

        let lookup_frame_by_ns = |ts_ns: u64| -> Option<u32> {
            if session_windows.is_empty() {
                return None;
            }
            match session_windows.binary_search_by(|&(_, s, e)| {
                if ts_ns < s {
                    std::cmp::Ordering::Greater
                } else if ts_ns > e {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            }) {
                Ok(idx) => Some(session_windows[idx].0),
                Err(ins) => {
                    if ins > 0 && ins <= session_windows.len() {
                        Some(session_windows[ins - 1].0)
                    } else {
                        session_windows.first().map(|x| x.0)
                    }
                }
            }
        };

        // Pass 2: Parse all Per-Thread `ThreadDeserializer` blocks (`thread_id != u64::MAX`)
        let mut thread_states: HashMap<u64, ThreadParseState> = HashMap::new();

        for &(tid, payload) in &raw_blocks {
            if tid == PD3U_SESSION_THREAD_ID {
                continue;
            }
            let state = thread_states
                .entry(tid)
                .or_insert_with(|| ThreadParseState::new(tid));
            let mut cur = BinCursor::new(payload, is_le);

            // Drain any cross-block metadata continuation first (`m_RemainingMetadataCount > 0`)
            if state.pending_meta.remaining_items > 0 {
                if consume_metadata_items(
                    &mut cur,
                    state,
                    &mut frames_map,
                    &gc_alloc_marker_ids,
                )
                .is_err()
                {
                    state.pending_meta = PendingMetadataContinuation::default();
                    continue;
                }
            }

            while cur.remaining() >= 2 {
                let Ok(opcode) = cur.read_u16() else {
                    break;
                };
                let step: Result<()> = (|| {
                    match opcode {
                        0x0022 => {
                            // End+Begin Frame boundary (`u32 frame_index`, `u64 timestamp`)
                            let frame_idx = cur.read_u32()?;
                            let ts_ns = header.ticks_to_ns(cur.read_u64()?);
                            if let Some(prev_f) = state.current_frame_index {
                                if prev_f != frame_idx {
                                    // Match `ThreadDeserializer::EndFrame`: close any open samples at `ts_ns`
                                    // before transitioning to `frame_idx` so cross-frame / frame-end durations are never lost!
                                    close_all_open_samples(
                                        state,
                                        &mut frames_map,
                                        &lookup_frame_by_ns,
                                        &markers,
                                        ts_ns,
                                    );
                                    if let Some(pf) = frames_map.get_mut(&prev_f) {
                                        let ts_slice = pf
                                            .threads
                                            .entry(tid)
                                            .or_insert_with(|| ThreadFrameSlice {
                                                thread_id: tid,
                                                ..Default::default()
                                            });
                                        ts_slice.end_ns = Some(ts_ns);
                                    }
                                }
                            }
                            state.explicit_frame = frame_idx != u32::MAX;
                            if state.explicit_frame {
                                state.current_frame_index = Some(frame_idx);
                                let f = frames_map.entry(frame_idx).or_insert_with(|| ProfilerFrame {
                                    frame_index: frame_idx,
                                    session_start_ns: None,
                                    session_end_ns: None,
                                    duration_ns: 0,
                                    main_thread_busy_ns: 0,
                                    main_thread_wait_ns: 0,
                                    render_thread_busy_ns: 0,
                                    worker_threads_busy_ns: 0,
                                    gc_alloc_bytes: 0,
                                    gc_alloc_count: 0,
                                    threads: BTreeMap::new(),
                                    counters: HashMap::new(),
                                });
                                let ts_slice =
                                    f.threads.entry(tid).or_insert_with(|| ThreadFrameSlice {
                                        thread_id: tid,
                                        ..Default::default()
                                    });
                                if ts_slice.start_ns.is_none() {
                                    ts_slice.start_ns = Some(ts_ns);
                                }
                            } else {
                                state.current_frame_index = None;
                            }
                        }
                        0x0024 | 0x0026 => {
                            // Sample without metadata/instanceId (`15` bytes incl. u16 opcode)
                            let _sub = cur.read_u8()?;
                            let marker_id = cur.read_u32()?;
                            let ts_ns = header.ticks_to_ns(cur.read_u64()?);
                            let has_end = opcode == 0x0024;
                            handle_begin_or_point_sample(
                                state,
                                &mut frames_map,
                                &lookup_frame_by_ns,
                                marker_id,
                                ts_ns,
                                None,
                                has_end,
                            );
                        }
                        0x0027 | 0x0029 => {
                            // Sample + i32 InstanceId (`19` bytes incl. u16 opcode)
                            let _sub = cur.read_u8()?;
                            let marker_id = cur.read_u32()?;
                            let ts_ns = header.ticks_to_ns(cur.read_u64()?);
                            let iid = cur.read_i32()? as i64;
                            let has_end = opcode == 0x0027;
                            handle_begin_or_point_sample(
                                state,
                                &mut frames_map,
                                &lookup_frame_by_ns,
                                marker_id,
                                ts_ns,
                                Some(iid),
                                has_end,
                            );
                        }
                        0x0040 | 0x0041 => {
                            // Sample + i64 EntityId (`23` bytes incl. u16 opcode)
                            let _sub = cur.read_u8()?;
                            let marker_id = cur.read_u32()?;
                            let ts_ns = header.ticks_to_ns(cur.read_u64()?);
                            let eid = cur.read_i64()?;
                            let has_end = opcode == 0x0040;
                            handle_begin_or_point_sample(
                                state,
                                &mut frames_map,
                                &lookup_frame_by_ns,
                                marker_id,
                                ts_ns,
                                Some(eid),
                                has_end,
                            );
                        }
                        0x002A | 0x002B | 0x002C => {
                            // Sample WITH `u8 metadata_count` (`16` bytes + `metadata_count` items)
                            // Verified from `ThreadDeserializer` (`0x10057d848`):
                            // - `0x002A`: `AddProfilerSample(has_end = true, ...)` + metadata (`BeginSample + Metadata`)
                            // - `0x002B`: `EndProfilerSample(...)` + metadata (`EndSample + Metadata`)
                            // - `0x002C`: `AddProfilerSample(has_end = false, ...)` + metadata (`SingleSample / Counter + Metadata`)
                            let _sub = cur.read_u8()?;
                            let marker_id = cur.read_u32()?;
                            let ts_ns = header.ticks_to_ns(cur.read_u64()?);
                            let meta_cnt = cur.read_u8()? as usize;
                            let is_counter =
                                markers.get(&marker_id).is_some_and(|m| m.is_counter());
                            let phase = match opcode {
                                0x002A => SampleMetadataPhase::Begin,
                                0x002B => SampleMetadataPhase::End,
                                _ => SampleMetadataPhase::Point,
                            };
                            let target = if opcode == 0x002B {
                                handle_end_sample(
                                    state,
                                    &mut frames_map,
                                    &lookup_frame_by_ns,
                                    &markers,
                                    marker_id,
                                    ts_ns,
                                )
                            } else {
                                handle_begin_or_point_sample(
                                    state,
                                    &mut frames_map,
                                    &lookup_frame_by_ns,
                                    marker_id,
                                    ts_ns,
                                    None,
                                    opcode == 0x002A,
                                )
                            };
                            if meta_cnt > 0 {
                                state.pending_meta = PendingMetadataContinuation {
                                    remaining_items: meta_cnt,
                                    target_marker_id: marker_id,
                                    is_counter_event: opcode != 0x002B && is_counter,
                                    target,
                                    phase: Some(phase),
                                    ..Default::default()
                                };
                                consume_metadata_items(
                                    &mut cur,
                                    state,
                                    &mut frames_map,
                                    &gc_alloc_marker_ids,
                                )?;
                            }
                        }
                        0x0025 => {
                            // EndProfilerSample (`15` bytes incl. u16 opcode)
                            let _sub = cur.read_u8()?;
                            let marker_id = cur.read_u32()?;
                            let ts_ns = header.ticks_to_ns(cur.read_u64()?);
                            handle_end_sample(
                                state,
                                &mut frames_map,
                                &lookup_frame_by_ns,
                                &markers,
                                marker_id,
                                ts_ns,
                            );
                        }
                        0x0034 => {
                            // Explicit `GC.Alloc` event (`u32 alloc_bytes`)
                            let alloc_bytes = cur.read_u32()? as u64;
                            record_gc_alloc(state, &mut frames_map, alloc_bytes);
                        }
                        0x0035 => {
                            let _id = cur.read_u32()?;
                        }
                        0x0037 => {
                            // GPUSample (`9` payload bytes)
                            cur.skip(9)?;
                        }
                        0x0038 => {
                            // Timestamp sync (`8` payload bytes)
                            let _ts = cur.read_u64()?;
                        }
                        0x0039 => {
                            // FlowEvent (`u8 flow_type`, `u32 flow_id`)
                            cur.skip(5)?;
                        }
                        0x0003 => {
                            // Callstack (`u32 sample_type`, `u8 count`, `count * u64`)
                            let _stype = cur.read_u32()?;
                            let cnt = cur.read_u8()? as usize;
                            cur.skip(cnt.saturating_mul(8))?;
                        }
                        0x0004 => {
                            // AllProfilerStats (`u32 flags`, `u32 int_count`, `int_count * 4`)
                            let _flags = cur.read_u32()?;
                            cur.skip_vec_elem(4)?;
                        }
                        0x0005 => {
                            // AudioInstanceData (`3x vector<i32> + 1x vector<u8>`)
                            cur.skip_vec_elem(4)?;
                            cur.skip_vec_elem(4)?;
                            cur.skip_vec_elem(4)?;
                            cur.skip_vec_elem(1)?;
                        }
                        0x0006 => {
                            // UISystemCanvas (`2x vector<u8>`)
                            cur.skip_vec_elem(1)?;
                            cur.skip_vec_elem(1)?;
                        }
                        0x0007 => {
                            // UIEvents (`3x vector<u8>`)
                            cur.skip_vec_elem(1)?;
                            cur.skip_vec_elem(1)?;
                            cur.skip_vec_elem(1)?;
                        }
                        0x0021 => {
                            // ThreadInfo emitted inside a thread stream (group first, name second)
                            let thread_id = cur.read_u64()?;
                            let os_thread_id = cur.read_u64()?;
                            let index = cur.read_u32()?;
                            let group = cur.read_len_prefixed_string()?;
                            let name = cur.read_len_prefixed_string()?;
                            threads.entry(thread_id).or_insert(ProfilerThread {
                                thread_id,
                                os_thread_id,
                                index,
                                name,
                                group,
                            });
                        }
                        _ => {
                            bail!("Unknown ThreadDeserializer opcode 0x{opcode:04X}");
                        }
                    }
                    Ok(())
                })();
                if step.is_err() {
                    // Resynchronize cleanly at the next self-framing block
                    state.pending_meta = PendingMetadataContinuation::default();
                    break;
                }
            }
        }

        // Finalize frame durations & thread utilization summaries
        let mut frames: Vec<ProfilerFrame> = frames_map.into_values().collect();
        frames.sort_by_key(|f| f.frame_index);

        for i in 0..frames.len() {
            for ts in frames[i].threads.values_mut() {
                ts.active_root_ns = ts.active_root_ns.saturating_sub(ts.wait_ns);
            }
            // Compute frame wall-clock duration from session start/end, consecutive session starts, or main thread span
            let dur_ns = if let (Some(s), Some(e)) =
                (frames[i].session_start_ns, frames[i].session_end_ns)
            {
                e.saturating_sub(s)
            } else if i + 1 < frames.len()
                && frames[i].session_start_ns.is_some()
                && frames[i + 1].session_start_ns.is_some()
            {
                frames[i + 1]
                    .session_start_ns
                    .unwrap()
                    .saturating_sub(frames[i].session_start_ns.unwrap())
            } else if let Some(mt) = frames[i].threads.get(&header.main_thread_id) {
                match (mt.start_ns, mt.end_ns) {
                    (Some(s), Some(e)) if e >= s => e - s,
                    _ => mt.active_root_ns + mt.wait_ns,
                }
            } else {
                0
            };
            frames[i].duration_ns = dur_ns;

            let mut main_busy = 0u64;
            let mut main_wait = 0u64;
            let mut render_busy = 0u64;
            let mut worker_busy = 0u64;
            let mut f_gc_bytes = 0u64;
            let mut f_gc_cnt = 0usize;

            for (&tid, tslice) in &frames[i].threads {
                f_gc_bytes += tslice.gc_alloc_bytes;
                f_gc_cnt += tslice.gc_alloc_count;
                let tinfo = threads.get(&tid);
                if tid == header.main_thread_id {
                    main_busy += tslice.active_root_ns;
                    main_wait += tslice.wait_ns;
                } else if is_render_thread_info(tinfo) {
                    render_busy += tslice.active_root_ns;
                } else {
                    worker_busy += tslice.active_root_ns;
                }
            }
            frames[i].main_thread_busy_ns = main_busy;
            frames[i].main_thread_wait_ns = main_wait;
            frames[i].render_thread_busy_ns = render_busy;
            frames[i].worker_threads_busy_ns = worker_busy;
            frames[i].gc_alloc_bytes = f_gc_bytes;
            frames[i].gc_alloc_count = f_gc_cnt;
        }

        // Filter out empty boundary stub frames that had 0 samples and 0 duration at start/end of stream
        if frames.len() > 2 {
            frames.retain(|f| {
                f.duration_ns > 0
                    || f.threads.values().any(|t| !t.samples.is_empty())
                    || !f.counters.is_empty()
            });
        }

        Ok(Self {
            source_name: source_name.into(),
            raw_byte_len: bytes.len(),
            header,
            categories,
            markers,
            threads,
            native_types,
            unity_objects,
            frames,
            total_blocks: raw_blocks.len(),
        })
    }

    pub fn analyze(&self, top_n: usize) -> CpuProfileReport {
        analyze_cpu_profile(self, top_n)
    }
}

fn handle_begin_or_point_sample<F>(
    state: &mut ThreadParseState,
    frames_map: &mut BTreeMap<u32, ProfilerFrame>,
    lookup_frame_by_ns: &F,
    marker_id: u32,
    ts_ns: u64,
    instance_id: Option<i64>,
    has_end: bool,
) -> Option<MetadataTarget>
where
    F: Fn(u64) -> Option<u32>,
{
    // Re-evaluate each top-level worker span, keeping nested samples with their parent.
    if !state.explicit_frame && state.open_stack.is_empty() {
        state.current_frame_index = lookup_frame_by_ns(ts_ns);
    }
    if has_end {
        state.open_stack.push(OpenSample {
            marker_id,
            start_ns: ts_ns,
            children_ns: 0,
            instance_id,
            gc_alloc_bytes: 0,
            metadata: Vec::new(),
        });
        Some(MetadataTarget::Open(state.open_stack.len() - 1))
    } else if let Some(fidx) = state.current_frame_index {
        let depth = state.open_stack.len().min(u16::MAX as usize) as u16;
        let parent_marker_id = state.open_stack.last().map(|p| p.marker_id);
        let f = frames_map.entry(fidx).or_insert_with(|| ProfilerFrame {
            frame_index: fidx,
            session_start_ns: None,
            session_end_ns: None,
            duration_ns: 0,
            main_thread_busy_ns: 0,
            main_thread_wait_ns: 0,
            render_thread_busy_ns: 0,
            worker_threads_busy_ns: 0,
            gc_alloc_bytes: 0,
            gc_alloc_count: 0,
            threads: BTreeMap::new(),
            counters: HashMap::new(),
        });
        let ts_slice = f
            .threads
            .entry(state.thread_id)
            .or_insert_with(|| ThreadFrameSlice {
                thread_id: state.thread_id,
                ..Default::default()
            });
        let sample_index = ts_slice.samples.len();
        ts_slice.samples.push(CompletedSample {
            marker_id,
            depth,
            parent_marker_id,
            start_ns: ts_ns,
            duration_ns: 0,
            children_ns: 0,
            instance_id,
            gc_alloc_bytes: 0,
            metadata: Vec::new(),
        });
        Some(MetadataTarget::Completed { frame_index: fidx, sample_index })
    } else {
        None
    }
}

fn pop_one_open_sample<F>(
    state: &mut ThreadParseState,
    frames_map: &mut BTreeMap<u32, ProfilerFrame>,
    lookup_frame_by_ns: &F,
    markers: &HashMap<u32, ProfilerMarker>,
    end_ns: u64,
) -> Option<MetadataTarget>
where
    F: Fn(u64) -> Option<u32>,
{
    let popped = state.open_stack.pop()?;
    let dur_ns = end_ns.saturating_sub(popped.start_ns);
    let depth = state.open_stack.len().min(u16::MAX as usize) as u16;
    let parent_marker_id = state.open_stack.last().map(|p| p.marker_id);
    if let Some(parent) = state.open_stack.last_mut() {
        parent.children_ns = parent.children_ns.saturating_add(dur_ns);
    }

    let fidx = state
        .current_frame_index
        .or_else(|| lookup_frame_by_ns(end_ns));
    let fidx = fidx?;

    let f = frames_map.entry(fidx).or_insert_with(|| ProfilerFrame {
        frame_index: fidx,
        session_start_ns: None,
        session_end_ns: None,
        duration_ns: 0,
        main_thread_busy_ns: 0,
        main_thread_wait_ns: 0,
        render_thread_busy_ns: 0,
        worker_threads_busy_ns: 0,
        gc_alloc_bytes: 0,
        gc_alloc_count: 0,
        threads: BTreeMap::new(),
        counters: HashMap::new(),
    });
    let ts_slice = f
        .threads
        .entry(state.thread_id)
        .or_insert_with(|| ThreadFrameSlice {
            thread_id: state.thread_id,
            ..Default::default()
        });

    let is_wait = is_marker_wait(markers.get(&popped.marker_id), &HashMap::new())
        || markers
            .get(&popped.marker_id)
            .is_some_and(|m| m.category_id == 24);
    let is_overhead = markers
        .get(&popped.marker_id)
        .is_some_and(|m| is_profiler_overhead_name(&m.name));

    if is_wait {
        ts_slice.wait_ns = ts_slice.wait_ns.saturating_add(popped.duration_or_self(dur_ns));
    }
    if depth == 0 && !is_overhead {
        ts_slice.active_root_ns = ts_slice.active_root_ns.saturating_add(dur_ns);
    }

    let sample_index = ts_slice.samples.len();
    ts_slice.samples.push(CompletedSample {
        marker_id: popped.marker_id,
        depth,
        parent_marker_id,
        start_ns: popped.start_ns,
        duration_ns: dur_ns,
        children_ns: popped.children_ns,
        instance_id: popped.instance_id,
        gc_alloc_bytes: popped.gc_alloc_bytes,
        metadata: popped.metadata,
    });
    Some(MetadataTarget::Completed { frame_index: fidx, sample_index })
}

fn handle_end_sample<F>(
    state: &mut ThreadParseState,
    frames_map: &mut BTreeMap<u32, ProfilerFrame>,
    lookup_frame_by_ns: &F,
    markers: &HashMap<u32, ProfilerMarker>,
    end_marker_id: u32,
    end_ns: u64,
) -> Option<MetadataTarget>
where
    F: Fn(u64) -> Option<u32>,
{
    if state.open_stack.is_empty() {
        return None;
    }
    // Match Unity `ThreadDeserializer::EndProfilerSample` (`0x1005773b0`):
    // - `u32::MAX` (or `0` when `0` is not a registered marker) pops top of `open_stack`.
    // - Otherwise, unwind from top down to the matching `marker_id`; if `end_marker_id` is an orphan
    //   from before stream start (not present on `open_stack`), ignore it rather than popping the wrong sample!
    let is_wildcard =
        end_marker_id == u32::MAX || (end_marker_id == 0 && !markers.contains_key(&0));
    if is_wildcard {
        return pop_one_open_sample(state, frames_map, lookup_frame_by_ns, markers, end_ns);
    } else if let Some(target_pos) = state
        .open_stack
        .iter()
        .rposition(|s| s.marker_id == end_marker_id)
    {
        while state.open_stack.len() > target_pos + 1 {
            pop_one_open_sample(state, frames_map, lookup_frame_by_ns, markers, end_ns);
        }
        return pop_one_open_sample(state, frames_map, lookup_frame_by_ns, markers, end_ns);
    }
    None
}

fn close_all_open_samples<F>(
    state: &mut ThreadParseState,
    frames_map: &mut BTreeMap<u32, ProfilerFrame>,
    lookup_frame_by_ns: &F,
    markers: &HashMap<u32, ProfilerMarker>,
    end_ns: u64,
) where
    F: Fn(u64) -> Option<u32>,
{
    while !state.open_stack.is_empty() {
        pop_one_open_sample(state, frames_map, lookup_frame_by_ns, markers, end_ns);
    }
}

impl OpenSample {
    #[inline]
    fn duration_or_self(&self, dur_ns: u64) -> u64 {
        dur_ns.saturating_sub(self.children_ns)
    }
}

fn record_gc_alloc(
    state: &mut ThreadParseState,
    frames_map: &mut BTreeMap<u32, ProfilerFrame>,
    alloc_bytes: u64,
) {
    if alloc_bytes == 0 {
        return;
    }
    if let Some(top) = state.open_stack.last_mut() {
        top.gc_alloc_bytes = top.gc_alloc_bytes.saturating_add(alloc_bytes);
    }
    if let Some(fidx) = state.current_frame_index {
        if let Some(f) = frames_map.get_mut(&fidx) {
            let ts = f
                .threads
                .entry(state.thread_id)
                .or_insert_with(|| ThreadFrameSlice {
                    thread_id: state.thread_id,
                    ..Default::default()
                });
            ts.gc_alloc_bytes = ts.gc_alloc_bytes.saturating_add(alloc_bytes);
            ts.gc_alloc_count += 1;
        }
    }
}

fn consume_metadata_items(
    cur: &mut BinCursor<'_>,
    state: &mut ThreadParseState,
    frames_map: &mut BTreeMap<u32, ProfilerFrame>,
    gc_alloc_marker_ids: &std::collections::HashSet<u32>,
) -> Result<()> {
    fn append_available(cur: &mut BinCursor<'_>, dst: &mut Vec<u8>, len: usize) {
        let take = cur.remaining().min(len.saturating_sub(dst.len()));
        dst.extend_from_slice(&cur.buf[cur.pos..cur.pos + take]);
        cur.pos += take;
    }

    while state.pending_meta.remaining_items > 0 {
        let mut partial = if let Some(partial) = state.pending_meta.partial.take() {
            partial
        } else if cur.remaining() > 0 {
            let tag = cur.read_u8()?;
            PartialMetadata {
                tag,
                bytes: Vec::new(),
                value_len: match tag {
                    1..=3 | 6 => Some(4),
                    4 | 5 | 7 | 12 | 13 => Some(8),
                    8 | 9 | 11 => None,
                    other => bail!("Unknown ReadMetadata type tag {other}"),
                },
            }
        } else {
            break;
        };

        if partial.value_len.is_none() {
            append_available(cur, &mut partial.bytes, 4);
            if partial.bytes.len() < 4 {
                state.pending_meta.partial = Some(partial);
                break;
            }
            let mut prefix = BinCursor::new(&partial.bytes, cur.is_le);
            partial.value_len = Some(prefix.read_u32()? as usize);
            partial.bytes.clear();
        }
        let len = partial.value_len.expect("metadata length resolved");
        append_available(cur, &mut partial.bytes, len);
        if partial.bytes.len() < len {
            state.pending_meta.partial = Some(partial);
            break;
        }

        let tag = partial.tag;
        let mut val = BinCursor::new(&partial.bytes, cur.is_le);
        let value = match tag {
            1 | 2 => SampleMetadataValue::Int64(val.read_i32()? as i64),
            3 => SampleMetadataValue::UInt64(val.read_u32()? as u64),
            4 | 13 => SampleMetadataValue::Int64(val.read_i64()?),
            5 | 12 => SampleMetadataValue::UInt64(val.read_u64()?),
            6 => SampleMetadataValue::Float64(val.read_f32()? as f64),
            7 => SampleMetadataValue::Float64(val.read_f64()?),
            8 => match String::from_utf8(partial.bytes) {
                Ok(s) => SampleMetadataValue::Text(s.trim_end_matches('\0').to_owned()),
                Err(e) => SampleMetadataValue::Bytes(e.into_bytes()),
            },
            9 if len % 2 == 0 => {
                let utf16: Vec<u16> = partial.bytes.chunks_exact(2).map(|p| {
                    if cur.is_le { u16::from_le_bytes([p[0], p[1]]) }
                    else { u16::from_be_bytes([p[0], p[1]]) }
                }).collect();
                match String::from_utf16(&utf16) {
                    Ok(s) => SampleMetadataValue::Text(s.trim_end_matches('\0').to_owned()),
                    Err(_) => SampleMetadataValue::Bytes(partial.bytes),
                }
            }
            9 | 11 => SampleMetadataValue::Bytes(partial.bytes),
            _ => unreachable!(),
        };

        let slot = state.pending_meta.next_slot;
        let target = state.pending_meta.target;
        let marker_id = state.pending_meta.target_marker_id;
        let frame_index = match target {
            Some(MetadataTarget::Completed { frame_index, .. }) => Some(frame_index),
            Some(MetadataTarget::Open(_)) => state.current_frame_index,
            None => None,
        };
        let mut gc = 0;
        if slot == 0 {
            if state.pending_meta.is_counter_event {
                if let (Some(frame), Some(number)) = (frame_index, value.as_f64()) {
                    if let Some(f) = frames_map.get_mut(&frame) {
                        f.counters.insert(marker_id, number);
                    }
                }
            } else if gc_alloc_marker_ids.contains(&marker_id) && target.is_some() {
                gc = value.as_u64().unwrap_or(0);
            }
        }

        let iid = match (&value, tag) {
            (SampleMetadataValue::Int64(v), 1 | 13) => Some(*v),
            _ => None,
        };
        let entry = SampleMetadataEntry {
            slot,
            tag,
            phase: state.pending_meta.phase.expect("metadata phase set"),
            value,
        };
        match target {
            Some(MetadataTarget::Open(index)) => {
                if let Some(sample) = state.open_stack.get_mut(index) {
                    sample.instance_id = iid.or(sample.instance_id);
                    sample.metadata.push(entry);
                    sample.gc_alloc_bytes = sample.gc_alloc_bytes.saturating_add(gc);
                }
            }
            Some(MetadataTarget::Completed { frame_index, sample_index }) => {
                if let Some(sample) = frames_map.get_mut(&frame_index)
                    .and_then(|f| f.threads.get_mut(&state.thread_id))
                    .and_then(|thread| thread.samples.get_mut(sample_index)) {
                    sample.instance_id = iid.or(sample.instance_id);
                    sample.metadata.push(entry);
                    sample.gc_alloc_bytes = sample.gc_alloc_bytes.saturating_add(gc);
                }
            }
            None => {}
        }
        if gc > 0 {
            if let Some(f) = frame_index.and_then(|idx| frames_map.get_mut(&idx)) {
                let ts = f.threads.entry(state.thread_id).or_insert_with(|| ThreadFrameSlice {
                    thread_id: state.thread_id,
                    ..Default::default()
                });
                ts.gc_alloc_bytes = ts.gc_alloc_bytes.saturating_add(gc);
                ts.gc_alloc_count += 1;
            }
        }

        state.pending_meta.remaining_items -= 1;
        state.pending_meta.next_slot += 1;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkerHotspot {
    pub marker_id: u32,
    pub marker_name: String,
    pub category_name: String,
    pub is_wait_marker: bool,
    pub total_calls: usize,
    pub calls_per_frame: f64,
    pub total_ms: f64,
    pub avg_total_ms_per_frame: f64,
    pub self_ms: f64,
    pub avg_self_ms_per_frame: f64,
    pub max_single_call_ms: f64,
    pub gc_alloc_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CallTreeEntry {
    pub path: String,
    pub depth: usize,
    pub calls: usize,
    pub total_ms: f64,
    pub self_ms: f64,
    pub avg_frame_ms: f64,
    pub gc_alloc_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadUtilizationSummary {
    pub thread_id: u64,
    pub thread_name: String,
    pub group_name: String,
    pub avg_busy_ms: f64,
    pub avg_wait_ms: f64,
    pub max_busy_ms: f64,
    pub total_samples: usize,
    pub gc_alloc_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GcAllocHotspot {
    pub marker_name: String,
    pub alloc_count: usize,
    pub total_bytes: u64,
    pub avg_bytes_per_frame: u64,
    pub max_single_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameSpikeEntry {
    pub frame_index: u32,
    pub frame_ms: f64,
    pub main_busy_ms: f64,
    pub render_busy_ms: f64,
    pub gc_alloc_bytes: u64,
    pub dominant_marker: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CpuOptimizationAdvice {
    pub severity: String,
    pub bottleneck_kind: String,
    pub title_zh: String,
    pub title_en: String,
    pub impact_ms_per_frame: f64,
    pub evidence: Vec<String>,
    pub recommendation_zh: String,
    pub recommendation_en: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CpuProfileReport {
    pub source_name: String,
    pub unity_version: Option<String>,
    pub platform: String,
    pub frame_count: usize,
    pub total_duration_ms: f64,
    pub avg_fps: f64,
    pub avg_frame_ms: f64,
    pub p50_frame_ms: f64,
    pub p90_frame_ms: f64,
    pub p95_frame_ms: f64,
    pub p99_frame_ms: f64,
    pub max_frame_ms: f64,
    pub max_frame_index: u32,
    pub avg_main_thread_busy_ms: f64,
    pub avg_main_thread_wait_ms: f64,
    pub avg_render_thread_busy_ms: f64,
    pub total_gc_alloc_bytes: u64,
    pub avg_gc_alloc_bytes_per_frame: u64,
    pub bottleneck_summary_zh: String,
    pub bottleneck_summary_en: String,
    pub health_score: u8,
    pub thread_summaries: Vec<ThreadUtilizationSummary>,
    pub hot_markers_by_self: Vec<MarkerHotspot>,
    pub hot_markers_by_total: Vec<MarkerHotspot>,
    pub main_thread_call_tree: Vec<CallTreeEntry>,
    pub gc_alloc_hotspots: Vec<GcAllocHotspot>,
    pub worst_frames: Vec<FrameSpikeEntry>,
    pub frame_series_ms: Vec<(u32, f64)>,
    pub recommendations: Vec<CpuOptimizationAdvice>,
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub fn analyze_cpu_profile(session: &CpuProfileSession, top_n: usize) -> CpuProfileReport {
    let refs: Vec<&ProfilerFrame> = session.frames.iter().collect();
    analyze_cpu_profile_frames(session, &refs, top_n)
}

pub fn analyze_cpu_profile_frames(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
    top_n: usize,
) -> CpuProfileReport {
    let fcnt = frames.len().max(1);
    let mut frame_ms_list: Vec<f64> = frames.iter().map(|f| f.frame_ms()).collect();
    let total_duration_ms: f64 = frame_ms_list.iter().sum();
    let avg_frame_ms = if frames.is_empty() {
        0.0
    } else {
        total_duration_ms / frames.len() as f64
    };
    let avg_fps = if avg_frame_ms > 0.001 {
        1000.0 / avg_frame_ms
    } else {
        0.0
    };

    frame_ms_list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p50_frame_ms = percentile_sorted(&frame_ms_list, 0.50);
    let p90_frame_ms = percentile_sorted(&frame_ms_list, 0.90);
    let p95_frame_ms = percentile_sorted(&frame_ms_list, 0.95);
    let p99_frame_ms = percentile_sorted(&frame_ms_list, 0.99);
    let (max_frame_index, max_frame_ms) = frames
        .iter()
        .max_by_key(|f| f.duration_ns)
        .map(|f| (f.frame_index, f.frame_ms()))
        .unwrap_or((0, 0.0));

    let avg_main_thread_busy_ms = frames
        .iter()
        .map(|f| f.main_thread_busy_ns as f64 / 1_000_000.0)
        .sum::<f64>()
        / fcnt as f64;
    let avg_main_thread_wait_ms = frames
        .iter()
        .map(|f| f.main_thread_wait_ns as f64 / 1_000_000.0)
        .sum::<f64>()
        / fcnt as f64;
    let avg_render_thread_busy_ms = frames
        .iter()
        .map(|f| f.render_thread_busy_ns as f64 / 1_000_000.0)
        .sum::<f64>()
        / fcnt as f64;

    let total_gc_alloc_bytes: u64 = frames.iter().map(|f| f.gc_alloc_bytes).sum();
    let avg_gc_alloc_bytes_per_frame = total_gc_alloc_bytes / fcnt as u64;

    // Per-thread utilization
    let mut thread_acc: HashMap<u64, (u64, u64, u64, usize, u64)> = HashMap::new();
    // Per-marker stats: (calls, total_ns, self_ns, max_ns, gc_bytes)
    let mut marker_acc: HashMap<u32, (usize, u64, u64, u64, u64)> = HashMap::new();
    // GC alloc attribution by responsible marker name: (count, total_bytes, max_bytes)
    let mut gc_by_marker: HashMap<String, (usize, u64, u64)> = HashMap::new();

    for f in frames {
        for (&tid, ts) in &f.threads {
            let t_entry = thread_acc.entry(tid).or_insert((0, 0, 0, 0, 0));
            t_entry.0 += ts.active_root_ns;
            t_entry.1 += ts.wait_ns;
            t_entry.2 = t_entry.2.max(ts.active_root_ns);
            t_entry.3 += ts.samples.len();
            t_entry.4 += ts.gc_alloc_bytes;

            for s in &ts.samples {
                let m_entry = marker_acc.entry(s.marker_id).or_insert((0, 0, 0, 0, 0));
                m_entry.0 += 1;
                m_entry.1 = m_entry.1.saturating_add(s.duration_ns);
                m_entry.2 = m_entry.2.saturating_add(s.self_ns());
                m_entry.3 = m_entry.3.max(s.duration_ns);
                m_entry.4 = m_entry.4.saturating_add(s.gc_alloc_bytes);

                if s.gc_alloc_bytes > 0 {
                    let raw_name = session
                        .markers
                        .get(&s.marker_id)
                        .map(|m| m.name.as_str())
                        .unwrap_or("<Marker>");
                    // If the sample itself is `GC.Alloc`, attribute to its caller (`parent_marker_id`) so developers see WHICH C#/Unity method allocated!
                    let owner_name = if raw_name == "GC.Alloc" {
                        s.parent_marker_id
                            .and_then(|pid| session.markers.get(&pid))
                            .map(|pm| format!("{} -> GC.Alloc", pm.name))
                            .unwrap_or_else(|| "GC.Alloc".to_string())
                    } else {
                        raw_name.to_string()
                    };
                    let g = gc_by_marker.entry(owner_name).or_insert((0, 0, 0));
                    g.0 += 1;
                    g.1 += s.gc_alloc_bytes;
                    g.2 = g.2.max(s.gc_alloc_bytes);
                }
            }
        }
    }

    let mut thread_summaries: Vec<ThreadUtilizationSummary> = thread_acc
        .into_iter()
        .map(|(tid, (busy_ns, wait_ns, max_ns, samples, gc_b))| {
            let (tname, gname) = session
                .threads
                .get(&tid)
                .map(|t| (t.name.clone(), t.group.clone()))
                .unwrap_or_else(|| {
                    if tid == session.header.main_thread_id {
                        ("Main Thread".to_string(), String::new())
                    } else {
                        (format!("Thread 0x{tid:X}"), String::new())
                    }
                });
            ThreadUtilizationSummary {
                thread_id: tid,
                thread_name: tname,
                group_name: gname,
                avg_busy_ms: (busy_ns as f64 / 1_000_000.0) / fcnt as f64,
                avg_wait_ms: (wait_ns as f64 / 1_000_000.0) / fcnt as f64,
                max_busy_ms: max_ns as f64 / 1_000_000.0,
                total_samples: samples,
                gc_alloc_bytes: gc_b,
            }
        })
        .collect();
    thread_summaries.sort_by(|a, b| {
        b.avg_busy_ms
            .partial_cmp(&a.avg_busy_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let all_hotspots: Vec<MarkerHotspot> = marker_acc
        .into_iter()
        .map(|(mid, (calls, tot_ns, self_ns, max_ns, gc_b))| {
            let (mname, cat_name, is_wait) = if let Some(m) = session.markers.get(&mid) {
                let cname = session
                    .categories
                    .get(&m.category_id)
                    .map(|c| c.name.clone())
                    .or_else(|| builtin_category_name(m.category_id).map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("Cat#{}", m.category_id));
                let wait = is_marker_wait(Some(m), &session.categories);
                (m.name.clone(), cname, wait)
            } else {
                (format!("Marker#{mid}"), "Unknown".to_string(), false)
            };
            let total_ms = tot_ns as f64 / 1_000_000.0;
            let self_ms = self_ns as f64 / 1_000_000.0;
            MarkerHotspot {
                marker_id: mid,
                marker_name: mname,
                category_name: cat_name,
                is_wait_marker: is_wait,
                total_calls: calls,
                calls_per_frame: calls as f64 / fcnt as f64,
                total_ms,
                avg_total_ms_per_frame: total_ms / fcnt as f64,
                self_ms,
                avg_self_ms_per_frame: self_ms / fcnt as f64,
                max_single_call_ms: max_ns as f64 / 1_000_000.0,
                gc_alloc_bytes: gc_b,
            }
        })
        .collect();

    let mut hot_markers_by_self: Vec<MarkerHotspot> = all_hotspots
        .iter()
        .filter(|m| !m.is_wait_marker && !is_profiler_overhead_name(&m.marker_name))
        .cloned()
        .collect();
    hot_markers_by_self.sort_by(|a, b| {
        b.self_ms
            .partial_cmp(&a.self_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hot_markers_by_self.truncate(top_n.max(10));

    let mut hot_markers_by_total: Vec<MarkerHotspot> = all_hotspots
        .iter()
        .filter(|m| !m.is_wait_marker && !is_profiler_overhead_name(&m.marker_name))
        .cloned()
        .collect();
    hot_markers_by_total.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hot_markers_by_total.truncate(top_n.max(10));

    // Reconstruct Main Thread aggregated Call Tree (up to depth 5)
    // Note: in `ThreadFrameSlice.samples`, children are pushed at `EndSample` BEFORE their parent is popped,
    // so iterating `samples.iter().rev()` visits every parent right before its children in exact pre-order!
    let mut tree_acc: HashMap<String, (usize, usize, u64, u64, u64)> = HashMap::new();
    let main_tid = session.header.main_thread_id;
    for f in frames {
        if let Some(mt) = f.threads.get(&main_tid) {
            let mut path_stack: Vec<&str> = Vec::with_capacity(16);
            for s in mt.samples.iter().rev() {
                let d = s.depth as usize;
                if d > 5 || d > path_stack.len() {
                    continue;
                }
                path_stack.truncate(d);
                let mname = session
                    .markers
                    .get(&s.marker_id)
                    .map(|m| m.name.as_str())
                    .unwrap_or("Marker");
                path_stack.push(mname);
                let key = path_stack.join(" > ");
                let entry = tree_acc.entry(key).or_insert((d, 0, 0, 0, 0));
                entry.1 += 1;
                entry.2 += s.duration_ns;
                entry.3 += s.self_ns();
                entry.4 += s.gc_alloc_bytes;
            }
        }
    }
    let mut main_thread_call_tree: Vec<CallTreeEntry> = tree_acc
        .into_iter()
        .map(|(path, (depth, calls, tot_ns, self_ns, gc_b))| {
            let total_ms = tot_ns as f64 / 1_000_000.0;
            CallTreeEntry {
                path,
                depth,
                calls,
                total_ms,
                self_ms: self_ns as f64 / 1_000_000.0,
                avg_frame_ms: total_ms / fcnt as f64,
                gc_alloc_bytes: gc_b,
            }
        })
        .collect();
    main_thread_call_tree.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    main_thread_call_tree.truncate(top_n.max(20));

    let mut gc_alloc_hotspots: Vec<GcAllocHotspot> = gc_by_marker
        .into_iter()
        .map(|(marker_name, (alloc_count, total_bytes, max_single_bytes))| GcAllocHotspot {
            marker_name,
            alloc_count,
            total_bytes,
            avg_bytes_per_frame: total_bytes / fcnt as u64,
            max_single_bytes,
        })
        .collect();
    gc_alloc_hotspots.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));
    gc_alloc_hotspots.truncate(top_n.max(10));

    // Worst spike frames:
    // 1) Frames breaching the 60 FPS VSync budget (>= 18.0 ms) rank FIRST by wall-clock duration.
    // 2) Among VSync-locked frames (< 18.0 ms), rank by effective CPU workload (`max(main_busy, render_busy)`)
    //    so heavy UI/Render frames surface instead of 1.1 ms idle frames with slight VSync phase jitter!
    let mut frames_sorted_desc: Vec<&ProfilerFrame> = frames.to_vec();
    let vsync_breach_ns = 18_000_000u64;
    frames_sorted_desc.sort_by(|a, b| {
        let a_breach = a.duration_ns >= vsync_breach_ns;
        let b_breach = b.duration_ns >= vsync_breach_ns;
        match (b_breach, a_breach) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (true, true) => b.duration_ns.cmp(&a.duration_ns),
            (false, false) => {
                let wb = b.main_thread_busy_ns.max(b.render_thread_busy_ns);
                let wa = a.main_thread_busy_ns.max(a.render_thread_busy_ns);
                wb.cmp(&wa).then_with(|| b.duration_ns.cmp(&a.duration_ns))
            }
        }
    });
    let worst_frames: Vec<FrameSpikeEntry> = frames_sorted_desc
        .into_iter()
        .take(10)
        .map(|f| {
            // Aggregate per-marker self_ns across Main + Render threads for this frame,
            // excluding VSync/Wait markers, Profiler.* instrumentation overhead, and outer PlayerLoop wrappers.
            let mut per_marker_self: HashMap<u32, u64> = HashMap::new();
            for (&tid, ts) in &f.threads {
                let tinfo = session.threads.get(&tid);
                if tid != main_tid && !is_render_thread_info(tinfo) {
                    continue;
                }
                for s in &ts.samples {
                    let Some(m) = session.markers.get(&s.marker_id) else {
                        continue;
                    };
                    if is_marker_wait(Some(m), &session.categories)
                        || is_profiler_overhead_name(&m.name)
                        || matches!(m.name.as_str(), "PlayerLoop" | "Initialization" | "EarlyUpdate")
                    {
                        continue;
                    }
                    *per_marker_self.entry(s.marker_id).or_insert(0) += s.self_ns();
                }
            }
            let dominant_marker = per_marker_self
                .into_iter()
                .max_by_key(|&(_, sns)| sns)
                .and_then(|(mid, sns)| {
                    session
                        .markers
                        .get(&mid)
                        .map(|m| format!("{} ({:.2} ms self)", m.name, sns as f64 / 1_000_000.0))
                })
                .unwrap_or_else(|| "PlayerLoop".to_string());

            FrameSpikeEntry {
                frame_index: f.frame_index,
                frame_ms: f.frame_ms(),
                main_busy_ms: f.main_thread_busy_ns as f64 / 1_000_000.0,
                render_busy_ms: f.render_thread_busy_ns as f64 / 1_000_000.0,
                gc_alloc_bytes: f.gc_alloc_bytes,
                dominant_marker,
            }
        })
        .collect();

    let frame_series_ms: Vec<(u32, f64)> = frames
        .iter()
        .map(|f| (f.frame_index, f.frame_ms()))
        .collect();

    // Automated Bottleneck Classification & CPU Optimization Advisor (driven by CategoryInfo & Unity sync markers)
    let gfx_wait_ms: f64 = all_hotspots
        .iter()
        .filter(|m| {
            matches!(
                m.marker_name.as_str(),
                "Gfx.WaitForPresentOnGfxThread"
                    | "Gfx.WaitForPresent"
                    | "Gfx.PresentFrame"
                    | "Gfx.WaitForCommands"
                    | "Gfx.WaitForRenderThread"
            )
        })
        .map(|m| m.avg_self_ms_per_frame)
        .sum();
    let fps_cap_wait_ms: f64 = all_hotspots
        .iter()
        .filter(|m| {
            m.category_name.eq_ignore_ascii_case("VSync") || m.marker_name == "WaitForTargetFPS"
        })
        .map(|m| m.avg_self_ms_per_frame)
        .sum();

    let (bottleneck_summary_zh, bottleneck_summary_en) = if fps_cap_wait_ms > avg_frame_ms * 0.35
        && p95_frame_ms <= 18.0
    {
        (
            format!(
                "VSync / Application.targetFrameRate 限帧健康态（主线程有效负载 {:.2} ms/帧，WaitForTargetFPS 余量 {:.2} ms/帧）",
                avg_main_thread_busy_ms, fps_cap_wait_ms
            ),
            format!(
                "Healthy VSync / TargetFrameRate Capped (Main Thread busy {:.2} ms/frame, {:.2} ms/frame headroom)",
                avg_main_thread_busy_ms, fps_cap_wait_ms
            ),
        )
    } else if gfx_wait_ms >= 3.0 || avg_render_thread_busy_ms > avg_main_thread_busy_ms * 1.15 {
        (
            format!(
                "GPU / RenderThread 渲染受限（Gfx.WaitForPresent {:.2} ms/帧，RenderThread {:.2} ms/帧）",
                gfx_wait_ms, avg_render_thread_busy_ms
            ),
            format!(
                "GPU / Render-Thread Bound (Gfx.WaitForPresent {:.2} ms/frame, RenderThread {:.2} ms/frame)",
                gfx_wait_ms, avg_render_thread_busy_ms
            ),
        )
    } else {
        (
            format!(
                "Main Thread CPU 逻辑受限（主线程负载 {:.2} ms/帧，P95 帧耗时 {:.2} ms，峰值 {:.2} ms）",
                avg_main_thread_busy_ms, p95_frame_ms, max_frame_ms
            ),
            format!(
                "Main-Thread CPU Bound (Main Thread busy {:.2} ms/frame, P95 {:.2} ms, Max {:.2} ms)",
                avg_main_thread_busy_ms, p95_frame_ms, max_frame_ms
            ),
        )
    };

    let mut recommendations = Vec::new();

    // Rule 1: Per-frame GC.Alloc pressure
    if avg_gc_alloc_bytes_per_frame >= 1024 || total_gc_alloc_bytes >= 256 * 1024 {
        let ev: Vec<String> = gc_alloc_hotspots
            .iter()
            .take(5)
            .map(|g| {
                format!(
                    "{}: total {} ({}/frame, {} allocs, max {})",
                    g.marker_name,
                    format_bytes(g.total_bytes),
                    format_bytes(g.avg_bytes_per_frame),
                    g.alloc_count,
                    format_bytes(g.max_single_bytes)
                )
            })
            .collect();
        recommendations.push(CpuOptimizationAdvice {
            severity: if avg_gc_alloc_bytes_per_frame >= 16 * 1024 {
                "CRITICAL".to_string()
            } else {
                "HIGH".to_string()
            },
            bottleneck_kind: "GC.Alloc".to_string(),
            title_zh: format!(
                "消除每帧托管堆分配热点（平均 {}/帧，采样期共分配 {}）",
                format_bytes(avg_gc_alloc_bytes_per_frame),
                format_bytes(total_gc_alloc_bytes)
            ),
            title_en: format!(
                "Eliminate per-frame GC.Alloc hotspots ({}/frame avg, {} total)",
                format_bytes(avg_gc_alloc_bytes_per_frame),
                format_bytes(total_gc_alloc_bytes)
            ),
            impact_ms_per_frame: (avg_gc_alloc_bytes_per_frame as f64 / 8192.0).clamp(0.3, 6.0),
            evidence: ev,
            recommendation_zh: "高频 Update / UI 刷新中的字符串拼接、LINQ、闭包捕获和装箱会持续触发 GC.Collect 卡顿尖峰。优先将热路径改为 StringBuilder 复用、struct 枚举器与对象池。".to_string(),
            recommendation_en: "Replace per-frame string formatting, LINQ, boxing, and lambda closures in Update/UI loops with pooled buffers and non-alloc APIs.".to_string(),
        });
    }

    // Rule 2: UI / GUI Category hotspots (classified via `ProfilerCategory` `GUI` / `UI` / `UISystem` / `UIToolkit`)
    let ui_hotspots: Vec<&MarkerHotspot> = hot_markers_by_total
        .iter()
        .filter(|m| is_ui_category_name(&m.category_name))
        .collect();
    let ui_ms: f64 = ui_hotspots
        .iter()
        .take(3)
        .map(|m| m.avg_self_ms_per_frame)
        .sum();
    if ui_ms >= 0.8 {
        recommendations.push(CpuOptimizationAdvice {
            severity: if ui_ms >= 3.5 {
                "HIGH".to_string()
            } else {
                "MEDIUM".to_string()
            },
            bottleneck_kind: "UI/Canvas".to_string(),
            title_zh: format!("拆分动静 UGUI Canvas 与 TMP 文本网格重建（约 {:.2} ms/帧）", ui_ms),
            title_en: format!(
                "Reduce UGUI Canvas & TextMeshPro rebuild overhead (~{:.2} ms/frame)",
                ui_ms
            ),
            impact_ms_per_frame: ui_ms,
            evidence: ui_hotspots
                .iter()
                .take(4)
                .map(|m| {
                    format!(
                        "{}: avg {:.2} ms total / {:.2} ms self ({:.1} calls/frame, max {:.2} ms)",
                        m.marker_name,
                        m.avg_total_ms_per_frame,
                        m.avg_self_ms_per_frame,
                        m.calls_per_frame,
                        m.max_single_call_ms
                    )
                })
                .collect(),
            recommendation_zh: "将高频跳字/血条/倒计时拆入独立子 Canvas，关闭纯展示节点的 Raycast Target，并避免每帧重复赋相同字符串触发 TMP_Text 网格重建。".to_string(),
            recommendation_en: "Isolate dynamic HUD elements into dedicated sub-Canvases, disable unnecessary Raycast Targets, and guard TMP_Text.SetText() against unchanged values.".to_string(),
        });
    }

    // Rule 3: Frame time jitter / hitch spikes (`max_frame_ms > 2.2 * p50_frame_ms && max_frame_ms >= 22.0`)
    if max_frame_ms >= 22.0 && max_frame_ms > p50_frame_ms * 1.8 {
        recommendations.push(CpuOptimizationAdvice {
            severity: if max_frame_ms >= 50.0 {
                "CRITICAL".to_string()
            } else {
                "HIGH".to_string()
            },
            bottleneck_kind: "FrameSpike".to_string(),
            title_zh: format!(
                "治理单帧卡顿尖峰（Frame #{} 高达 {:.2} ms，中位数 {:.2} ms）",
                max_frame_index, max_frame_ms, p50_frame_ms
            ),
            title_en: format!(
                "Eliminate frame hitch spikes (Frame #{} hit {:.2} ms vs P50 {:.2} ms)",
                max_frame_index, max_frame_ms, p50_frame_ms
            ),
            impact_ms_per_frame: (max_frame_ms - p50_frame_ms).min(16.0),
            evidence: worst_frames
                .iter()
                .take(4)
                .map(|w| {
                    format!(
                        "Frame #{}: {:.2} ms (Main {:.2} ms, Render {:.2} ms, GC {}, Top: {})",
                        w.frame_index,
                        w.frame_ms,
                        w.main_busy_ms,
                        w.render_busy_ms,
                        format_bytes(w.gc_alloc_bytes),
                        w.dominant_marker
                    )
                })
                .collect(),
            recommendation_zh: "检查尖峰帧上的同步资源加载 (Instantiate / AssetBundle.LoadAsset)、Shader 变体实时编译 (Shader.CreateGPUProgram) 或 GC.Collect，改为异步预热与分帧实例化。".to_string(),
            recommendation_en: "Inspect worst spike frames for synchronous asset instantiation, Shader compilation, or GC.Collect; prewarm shaders and spread heavy spawns across frames.".to_string(),
        });
    }

    // Rule 4: Top CPU self-time hotspot (excluding Profiler's own streaming overhead markers)
    if let Some(top_self) = hot_markers_by_self
        .iter()
        .find(|m| m.category_name != "Overhead" && !m.marker_name.starts_with("Profiler."))
    {
        if top_self.avg_self_ms_per_frame >= 1.2 {
            recommendations.push(CpuOptimizationAdvice {
                severity: if top_self.avg_self_ms_per_frame >= 4.5 {
                    "HIGH".to_string()
                } else {
                    "MEDIUM".to_string()
                },
                bottleneck_kind: "HotMarker".to_string(),
                title_zh: format!(
                    "优化头号 CPU 自耗时热点 `{}`（平均 {:.2} ms/帧，{:.1} 次调用/帧）",
                    top_self.marker_name, top_self.avg_self_ms_per_frame, top_self.calls_per_frame
                ),
                title_en: format!(
                    "Optimize #1 CPU self-time hotspot `{}` ({:.2} ms/frame, {:.1} calls/frame)",
                    top_self.marker_name, top_self.avg_self_ms_per_frame, top_self.calls_per_frame
                ),
                impact_ms_per_frame: top_self.avg_self_ms_per_frame * 0.5,
                evidence: hot_markers_by_self
                    .iter()
                    .filter(|m| m.category_name != "Overhead" && !m.marker_name.starts_with("Profiler."))
                    .take(4)
                    .map(|m| {
                        format!(
                            "{} [{}]: {:.2} ms self/frame, {:.2} ms total/frame ({:.1} calls/frame)",
                            m.marker_name,
                            m.category_name,
                            m.avg_self_ms_per_frame,
                            m.avg_total_ms_per_frame,
                            m.calls_per_frame
                        )
                    })
                    .collect(),
                recommendation_zh: "对该热点采取降频轮询（如每 3~5 帧更新非关键 AI/UI）、批处理替代分散 MonoBehaviour.Update，或迁移至 Burst + C# Job System。".to_string(),
                recommendation_en: "Throttle update frequency for non-critical logic, batch MonoBehaviour.Update loops, or offload heavy math to Burst + Job System.".to_string(),
            });
        }
    }

    recommendations.sort_by(|a, b| {
        b.impact_ms_per_frame
            .partial_cmp(&a.impact_ms_per_frame)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut penalty = 0u32;
    if p95_frame_ms > 33.3 {
        penalty += 25;
    } else if p95_frame_ms > 18.0 {
        penalty += 10;
    }
    if max_frame_ms > 50.0 {
        penalty += 15;
    }
    if avg_gc_alloc_bytes_per_frame >= 16 * 1024 {
        penalty += 20;
    } else if avg_gc_alloc_bytes_per_frame >= 2048 {
        penalty += 8;
    }
    let health_score = 100u32.saturating_sub(penalty).max(20) as u8;

    CpuProfileReport {
        source_name: session.source_name.clone(),
        unity_version: session.header.unity_version.clone(),
        platform: session.header.platform_name.clone(),
        frame_count: frames.len(),
        total_duration_ms,
        avg_fps,
        avg_frame_ms,
        p50_frame_ms,
        p90_frame_ms,
        p95_frame_ms,
        p99_frame_ms,
        max_frame_ms,
        max_frame_index,
        avg_main_thread_busy_ms,
        avg_main_thread_wait_ms,
        avg_render_thread_busy_ms,
        total_gc_alloc_bytes,
        avg_gc_alloc_bytes_per_frame,
        bottleneck_summary_zh,
        bottleneck_summary_en,
        health_score,
        thread_summaries,
        hot_markers_by_self,
        hot_markers_by_total,
        main_thread_call_tree,
        gc_alloc_hotspots,
        worst_frames,
        frame_series_ms,
        recommendations,
    }
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Exports a standalone dark-themed HTML5 Unity CPU / Frame Profiler Diagnosis & Flame/Bar Report.
pub fn export_cpu_profile_html(session: &CpuProfileSession, top_n: usize) -> String {
    let rep = session.analyze(top_n);
    let mut html = String::with_capacity(48 * 1024);
    let max_bar_ms = rep.max_frame_ms.max(33.3);

    html.push_str(&format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"/>
<title>Unity CPU Profiler Report — {src}</title>
<style>
  body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0b1120; color: #e2e8f0; margin: 0; padding: 24px; }}
  .container {{ max-width: 1280px; margin: 0 auto; }}
  h1, h2 {{ color: #f8fafc; margin-top: 0; }}
  .cards {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(190px, 1fr)); gap: 12px; margin-bottom: 20px; }}
  .card {{ background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 14px; }}
  .card .label {{ font-size: 11px; color: #94a3b8; text-transform: uppercase; }}
  .card .val {{ font-size: 21px; font-weight: 700; color: #38bdf8; margin-top: 5px; }}
  .section {{ background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 20px; margin-bottom: 20px; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
  th, td {{ text-align: left; padding: 8px 10px; border-bottom: 1px solid #334155; }}
  th {{ color: #94a3b8; }}
  .timeline {{ display: flex; align-items: flex-end; gap: 2px; height: 130px; background: #0f172a; padding: 12px; border-radius: 8px; overflow-x: auto; }}
  .fbar {{ min-width: 5px; flex: 1; border-radius: 2px 2px 0 0; }}
  .badge {{ display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11px; font-weight: 700; }}
  .CRITICAL {{ background: #7f1d1d; color: #fecaca; }}
  .HIGH {{ background: #7c2d12; color: #fed7aa; }}
  .MEDIUM {{ background: #713f12; color: #fef08a; }}
  code {{ background: #0f172a; padding: 2px 6px; border-radius: 4px; color: #cbd5e1; font-size: 12px; }}
</style>
</head>
<body>
<div class="container">
  <h1>Unity CPU / Frame Profiler 性能诊断报告</h1>
  <p style="color:#94a3b8">数据源: <code>{src}</code> · Unity: <b>{uver}</b> · 平台: <b>{plat}</b> · 帧数: <b>{fcnt}</b><br/>
  <b>瓶颈定性:</b> {bneck}</p>
  <div class="cards">
    <div class="card"><div class="label">Health Score</div><div class="val">{score}/100</div></div>
    <div class="card"><div class="label">Avg FPS / Frame</div><div class="val">{fps:.1} FPS ({avg:.2} ms)</div></div>
    <div class="card"><div class="label">P50 / P95 / P99</div><div class="val">{p50:.1} / {p95:.1} / {p99:.1} ms</div></div>
    <div class="card"><div class="label">Worst Spike</div><div class="val">#{maxf} ({maxms:.2} ms)</div></div>
    <div class="card"><div class="label">Main / Render Busy</div><div class="val">{mbusy:.2} / {rbusy:.2} ms</div></div>
    <div class="card"><div class="label">GC.Alloc / Frame</div><div class="val">{gcf} ({gctot})</div></div>
  </div>
"#,
        src = html_esc(&rep.source_name),
        uver = html_esc(rep.unity_version.as_deref().unwrap_or("Unknown")),
        plat = html_esc(&rep.platform),
        fcnt = rep.frame_count,
        bneck = html_esc(&rep.bottleneck_summary_zh),
        score = rep.health_score,
        fps = rep.avg_fps,
        avg = rep.avg_frame_ms,
        p50 = rep.p50_frame_ms,
        p95 = rep.p95_frame_ms,
        p99 = rep.p99_frame_ms,
        maxf = rep.max_frame_index,
        maxms = rep.max_frame_ms,
        mbusy = rep.avg_main_thread_busy_ms,
        rbusy = rep.avg_render_thread_busy_ms,
        gcf = format_bytes(rep.avg_gc_alloc_bytes_per_frame),
        gctot = format_bytes(rep.total_gc_alloc_bytes),
    ));

    // Frame Timeline Histogram
    html.push_str("<div class=\"section\"><h2>帧耗时时间线 (Frame Time Histogram — 绿 &le;16.7ms / 黄 &le;33.3ms / 红 &gt;33.3ms)</h2><div class=\"timeline\">");
    for &(fidx, fms) in &rep.frame_series_ms {
        let pct = ((fms / max_bar_ms) * 100.0).clamp(4.0, 100.0);
        let color = if fms > 33.3 {
            "#ef4444"
        } else if fms > 16.8 {
            "#f59e0b"
        } else {
            "#22c55e"
        };
        html.push_str(&format!(
            "<div class=\"fbar\" style=\"height:{pct:.1}%;background:{color}\" title=\"Frame #{fidx}: {fms:.2} ms\"></div>"
        ));
    }
    html.push_str("</div></div>");

    if !rep.recommendations.is_empty() {
        html.push_str("<div class=\"section\"><h2>CPU 优化建议 (Optimization Advisor)</h2>");
        for r in &rep.recommendations {
            html.push_str(&format!(
                "<div style=\"margin-bottom:16px;padding-bottom:12px;border-bottom:1px solid #334155\">\
                 <div><span class=\"badge {sev}\">{sev}</span> <b>{title}</b></div>\
                 <p style=\"color:#cbd5e1;margin:6px 0\">{desc}</p><ul>",
                sev = html_esc(&r.severity),
                title = html_esc(&r.title_zh),
                desc = html_esc(&r.recommendation_zh),
            ));
            for ev in &r.evidence {
                html.push_str(&format!("<li><code>{}</code></li>", html_esc(ev)));
            }
            html.push_str("</ul></div>");
        }
        html.push_str("</div>");
    }

    html.push_str("<div class=\"section\"><h2>CPU 自耗时热点榜 (Top Markers by Self Time, 已剥离空闲等待)</h2><table><thead><tr><th>Marker</th><th>Category</th><th>Self ms/frame</th><th>Total ms/frame</th><th>Calls/frame</th><th>Max Single</th><th>GC.Alloc</th></tr></thead><tbody>");
    for m in &rep.hot_markers_by_self {
        html.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td><b>{:.3} ms</b></td><td>{:.3} ms</td><td>{:.1}</td><td>{:.2} ms</td><td>{}</td></tr>",
            html_esc(&m.marker_name),
            html_esc(&m.category_name),
            m.avg_self_ms_per_frame,
            m.avg_total_ms_per_frame,
            m.calls_per_frame,
            m.max_single_call_ms,
            format_bytes(m.gc_alloc_bytes),
        ));
    }
    html.push_str("</tbody></table></div>");

    html.push_str("<div class=\"section\"><h2>主线程调用树热点 (Main Thread Call Tree)</h2><table><thead><tr><th>Hierarchy Path</th><th>Avg ms/frame</th><th>Total ms</th><th>Self ms</th><th>Calls</th><th>GC.Alloc</th></tr></thead><tbody>");
    for c in &rep.main_thread_call_tree {
        html.push_str(&format!(
            "<tr><td><code>{}{}</code></td><td><b>{:.3} ms</b></td><td>{:.2} ms</td><td>{:.2} ms</td><td>{}</td><td>{}</td></tr>",
            "&nbsp;&nbsp;".repeat(c.depth),
            html_esc(&c.path),
            c.avg_frame_ms,
            c.total_ms,
            c.self_ms,
            c.calls,
            format_bytes(c.gc_alloc_bytes),
        ));
    }
    html.push_str("</tbody></table></div>");

    if !rep.gc_alloc_hotspots.is_empty() {
        html.push_str("<div class=\"section\"><h2>GC.Alloc 托管内存分配热点</h2><table><thead><tr><th>Caller / Marker</th><th>Avg / Frame</th><th>Total Allocated</th><th>Alloc Count</th><th>Max Single</th></tr></thead><tbody>");
        for g in &rep.gc_alloc_hotspots {
            html.push_str(&format!(
                "<tr><td><code>{}</code></td><td><b>{}</b></td><td>{}</td><td>{}</td><td>{}</td></tr>",
                html_esc(&g.marker_name),
                format_bytes(g.avg_bytes_per_frame),
                format_bytes(g.total_bytes),
                g.alloc_count,
                format_bytes(g.max_single_bytes),
            ));
        }
        html.push_str("</tbody></table></div>");
    }

    html.push_str("<div class=\"section\"><h2>线程负载统计 (Threads)</h2><table><thead><tr><th>Thread</th><th>Group</th><th>Avg Busy ms/frame</th><th>Avg Wait ms/frame</th><th>Max Busy ms</th><th>GC.Alloc</th></tr></thead><tbody>");
    for t in &rep.thread_summaries {
        html.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td><b>{:.2} ms</b></td><td>{:.2} ms</td><td>{:.2} ms</td><td>{}</td></tr>",
            html_esc(&t.thread_name),
            html_esc(&t.group_name),
            t.avg_busy_ms,
            t.avg_wait_ms,
            t.max_busy_ms,
            format_bytes(t.gc_alloc_bytes),
        ));
    }
    html.push_str("</tbody></table></div></div></body></html>");
    html
}

fn write_pd3u_block(out: &mut Vec<u8>, thread_id: u64, payload: &[u8]) {
    out.write_u32::<LittleEndian>(PD3U_BLOCK_HEADER_SIG)
        .unwrap();
    out.write_u32::<LittleEndian>(1).unwrap();
    out.write_u64::<LittleEndian>(thread_id).unwrap();
    out.write_u32::<LittleEndian>(payload.len() as u32).unwrap();
    out.extend_from_slice(payload);
    out.write_u32::<LittleEndian>((20 + payload.len() + 8) as u32)
        .unwrap();
    out.write_u32::<LittleEndian>(PD3U_BLOCK_FOOTER_SIG)
        .unwrap();
}

fn write_len_str(out: &mut Vec<u8>, s: &str) {
    out.write_u32::<LittleEndian>(s.len() as u32).unwrap();
    out.extend_from_slice(s.as_bytes());
}

/// Builds an authentic Unity 6 `PD3U` (`.raw`) binary stream for deterministic unit & roundtrip testing!
pub fn build_synthetic_pd3u_stream(frame_count: u32) -> Vec<u8> {
    let mut stream = Vec::new();
    // 56-byte `PD3U` v20260108 StreamHeader
    stream.write_u32::<LittleEndian>(PD3U_MAGIC_LE).unwrap();
    stream.push(1); // LE
    stream.push(0);
    stream.write_u16::<LittleEndian>(8).unwrap(); // IPhonePlayer
    stream.write_u32::<LittleEndian>(0x2025_0101).unwrap();
    stream.write_u64::<LittleEndian>(1000).unwrap(); // 1 tick = 1000 ns (1 us) -> tests tick_numer/tick_denom scaling!
    stream.write_u64::<LittleEndian>(1).unwrap();
    let main_tid = 0x1001u64;
    let render_tid = 0x1002u64;
    stream.write_u64::<LittleEndian>(main_tid).unwrap();
    for v in [6000u32, 4, 8, 1, 0] {
        stream.write_u32::<LittleEndian>(v).unwrap();
    }

    // Global Session metadata block: Categories, Markers, Threads
    let mut sess = Vec::new();
    for (cid, cname) in [(1u16, "Scripts"), (2u16, "GUI"), (3u16, "Render"), (4u16, "GC")] {
        sess.write_u16::<LittleEndian>(0x003E).unwrap();
        sess.write_u16::<LittleEndian>(cid).unwrap();
        sess.write_u16::<LittleEndian>(0).unwrap();
        sess.write_u16::<LittleEndian>(0).unwrap();
        write_len_str(&mut sess, cname);
    }
    for (tid, idx, tname, gname) in [
        (main_tid, 0u32, "Main Thread", ""),
        (render_tid, 1u32, "UnityGfxDeviceWorker", "RenderThread"),
    ] {
        sess.write_u16::<LittleEndian>(0x0021).unwrap();
        sess.write_u64::<LittleEndian>(tid).unwrap();
        sess.write_u64::<LittleEndian>(tid).unwrap();
        sess.write_u32::<LittleEndian>(idx).unwrap();
        write_len_str(&mut sess, gname);
        write_len_str(&mut sess, tname);
    }
    let marker_defs = [
        (10u32, 0u16, 1u16, "PlayerLoop"),
        (11u32, 0u16, 1u16, "Update.ScriptRunBehaviourUpdate"),
        (12u32, 0u16, 2u16, "Canvas.SendWillRenderCanvases"),
        (13u32, 0u16, 2u16, "TMP_Text.GenerateTextMesh"),
        (14u32, 0u16, 3u16, "WaitForTargetFPS"),
        (15u32, 0u16, 4u16, "GC.Alloc"),
        (16u32, 0u16, 3u16, "Gfx.PresentFrame"),
    ];
    for (mid, flags, cid, mname) in marker_defs {
        sess.write_u16::<LittleEndian>(0x0001).unwrap();
        sess.write_u32::<LittleEndian>(mid).unwrap();
        sess.write_u16::<LittleEndian>(flags).unwrap();
        sess.write_u16::<LittleEndian>(cid).unwrap();
        write_len_str(&mut sess, mname);
        sess.push(0); // 0 metadata descriptions
    }
    write_pd3u_block(&mut stream, PD3U_SESSION_THREAD_ID, &sess);

    // Emit `frame_count` frames (with a spike on frame 3!)
    let mut cur_ticks = 1_000_000u64;
    for f in 0..frame_count {
        let is_spike = f == frame_count / 2;
        let script_ticks = if is_spike { 18_000 } else { 4_200 }; // 18ms vs 4.2ms
        let ui_ticks = if is_spike { 9_500 } else { 2_100 }; // 9.5ms vs 2.1ms
        let wait_ticks = if is_spike { 0 } else { 9_500 };
        let frame_ticks = script_ticks + ui_ticks + wait_ticks + 800;

        let mut f_sess = Vec::new();
        // Frame Begin (`flags = 1`)
        f_sess.write_u16::<LittleEndian>(0x0000).unwrap();
        f_sess.write_u32::<LittleEndian>(1).unwrap();
        f_sess.write_u64::<LittleEndian>(cur_ticks).unwrap();
        f_sess.write_u32::<LittleEndian>(100 + f).unwrap();

        let mut mt = Vec::new();
        // 0x22 Frame boundary on Main Thread
        mt.write_u16::<LittleEndian>(0x0022).unwrap();
        mt.write_u32::<LittleEndian>(100 + f).unwrap();
        mt.write_u64::<LittleEndian>(cur_ticks).unwrap();

        let emit_begin = |b: &mut Vec<u8>, mid: u32, ts: u64| {
            b.write_u16::<LittleEndian>(0x0024).unwrap();
            b.push(0);
            b.write_u32::<LittleEndian>(mid).unwrap();
            b.write_u64::<LittleEndian>(ts).unwrap();
        };
        let emit_end = |b: &mut Vec<u8>, mid: u32, ts: u64| {
            b.write_u16::<LittleEndian>(0x0025).unwrap();
            b.push(0);
            b.write_u32::<LittleEndian>(mid).unwrap();
            b.write_u64::<LittleEndian>(ts).unwrap();
        };

        let t0 = cur_ticks + 100;
        emit_begin(&mut mt, 10, t0); // PlayerLoop
        emit_begin(&mut mt, 11, t0 + 50); // ScriptRunBehaviourUpdate
        // Emit GC.Alloc (`0x34`) inside ScriptRunBehaviourUpdate!
        mt.write_u16::<LittleEndian>(0x0034).unwrap();
        mt.write_u32::<LittleEndian>(if is_spike { 32_768 } else { 4_096 })
            .unwrap();
        let t1 = t0 + 50 + script_ticks;
        emit_end(&mut mt, 11, t1);

        emit_begin(&mut mt, 12, t1 + 20); // Canvas
        emit_begin(&mut mt, 13, t1 + 40); // TMP_Text
        let t2 = t1 + 20 + ui_ticks;
        emit_end(&mut mt, 13, t2 - 10);
        emit_end(&mut mt, 12, t2);

        let mut t3 = t2;
        if wait_ticks > 0 {
            emit_begin(&mut mt, 14, t2 + 10); // WaitForTargetFPS
            t3 = t2 + 10 + wait_ticks;
            emit_end(&mut mt, 14, t3);
        }
        emit_end(&mut mt, 10, t3 + 50);
        write_pd3u_block(&mut stream, main_tid, &mt);

        // Render thread block
        let mut rt = Vec::new();
        rt.write_u16::<LittleEndian>(0x0022).unwrap();
        rt.write_u32::<LittleEndian>(100 + f).unwrap();
        rt.write_u64::<LittleEndian>(cur_ticks).unwrap();
        emit_begin(&mut rt, 16, cur_ticks + 200);
        emit_end(&mut rt, 16, cur_ticks + 200 + 3_100);
        write_pd3u_block(&mut stream, render_tid, &rt);

        cur_ticks += frame_ticks;
        // Frame End (`flags = 0`)
        f_sess.write_u16::<LittleEndian>(0x0000).unwrap();
        f_sess.write_u32::<LittleEndian>(0).unwrap();
        f_sess.write_u64::<LittleEndian>(cur_ticks).unwrap();
        f_sess.write_u32::<LittleEndian>(100 + f).unwrap();
        write_pd3u_block(&mut stream, PD3U_SESSION_THREAD_ID, &f_sess);
    }

    stream
}

#[cfg(test)]
mod tests_sample_metadata {
    use super::*;

    #[test]
    fn metadata_continuations_keep_exact_target_slot_type_and_value() {
        let mut state = ThreadParseState::new(7);
        let mut frames = BTreeMap::new();
        let frame_at = |_: u64| Some(100);
        let markers = HashMap::new();
        let gc_ids = std::collections::HashSet::new();
        let target = handle_begin_or_point_sample(
            &mut state, &mut frames, &frame_at, 3, 4, None, true,
        );
        state.pending_meta = PendingMetadataContinuation {
            remaining_items: 3,
            target_marker_id: 3,
            phase: Some(SampleMetadataPhase::Begin),
            target,
            ..Default::default()
        };
        // A string byte length split over block boundaries, UTF-16 data split mid-code-unit,
        // and a binary field with its value split independently.
        let mut payload = vec![9, 4, 0, 0, 0, 0x2d, 0x4e, 0, 0, 11, 3, 0, 0, 0, 0, 0xff, 3, 5];
        payload.extend_from_slice(&u64::MAX.to_le_bytes());
        for chunk in payload.chunks(2) {
            let mut cur = BinCursor::new(chunk, true);
            consume_metadata_items(&mut cur, &mut state, &mut frames, &gc_ids).unwrap();
            assert_eq!(cur.remaining(), 0);
        }
        assert_eq!(state.pending_meta.remaining_items, 0);
        let target = handle_end_sample(
            &mut state, &mut frames, &frame_at, &markers, 3, 10,
        );
        state.pending_meta = PendingMetadataContinuation {
            remaining_items: 1,
            target_marker_id: 3,
            phase: Some(SampleMetadataPhase::End),
            target,
            ..Default::default()
        };
        let end = [1, 0x34, 0x12, 0, 0];
        consume_metadata_items(&mut BinCursor::new(&end, true), &mut state, &mut frames, &gc_ids)
            .unwrap();

        // Unmatched ends must not attach metadata to the previous completed node.
        let target = handle_end_sample(
            &mut state, &mut frames, &frame_at, &markers, 999, 20,
        );
        assert!(target.is_none());
        state.pending_meta = PendingMetadataContinuation {
            remaining_items: 1,
            target_marker_id: 999,
            phase: Some(SampleMetadataPhase::End),
            target,
            ..Default::default()
        };
        let orphan = [1, 1, 0, 0, 0];
        consume_metadata_items(&mut BinCursor::new(&orphan, true), &mut state, &mut frames, &gc_ids)
            .unwrap();

        let parsed = &frames[&100].threads[&7].samples[0];
        assert_eq!(parsed.instance_id, Some(0x1234));
        assert_eq!(parsed.metadata.len(), 4);
        assert!(matches!(&parsed.metadata[0].value, SampleMetadataValue::Text(v) if v == "中"));
        assert!(matches!(&parsed.metadata[1].value, SampleMetadataValue::Bytes(v) if v == &[0, 0xff, 3]));
        assert!(matches!(parsed.metadata[2].value, SampleMetadataValue::UInt64(u64::MAX)));
        assert_eq!(parsed.metadata[2].slot, 2);
        assert_eq!(parsed.metadata[3].phase, SampleMetadataPhase::End);
        assert!(matches!(parsed.metadata[3].value, SampleMetadataValue::Int64(0x1234)));
    }

    #[test]
    #[ignore = "provide an iPhone PD3U capture via UNITY_PROFILER_TEST_IPHONE_RAW"]
    fn verifies_real_pd3u_metadata_and_detail() {
        use crate::cpu_analysis::{
            detail_flame, detail_marker_series, detail_path_metadata, detail_threads, CpuQueryFilter,
        };

        let path = std::env::var("UNITY_PROFILER_TEST_IPHONE_RAW").unwrap();
        let bytes = std::fs::read(path).unwrap();
        let session = CpuProfileSession::from_bytes("real-iPhone", &bytes).unwrap();
        assert_eq!(session.frames.len(), 118);
        let filters = CpuQueryFilter { exclude_wait_and_overhead: false, ..Default::default() };
        let threads = detail_threads(&session);
        assert!(threads.iter().any(|t| t.role == "main"));
        assert!(threads.iter().any(|t| t.role == "render"));
        let mut camera_count = 0;
        for t in threads.iter().filter(|t| matches!(t.role, "main" | "render")) {
            let tid = t.id.parse::<u64>().unwrap();
            let forward = detail_flame(&session, &filters, tid, false);
            let inverted = detail_flame(&session, &filters, tid, true);
            assert!(forward.total_ms > 0.0);
            assert!((forward.total_ms - inverted.total_ms).abs() < 0.00001);
            let camera = session.markers.values().find(|m| m.name == "Camera.Render").unwrap();
            let series = detail_marker_series(&session, &filters, tid, camera.id);
            assert_eq!(series.len(), 118);
            camera_count += series.iter().filter_map(|p| p.calls).sum::<usize>();
            let report = detail_path_metadata(&session, &filters, tid, &[camera.id], true, 0, 4);
            assert!(report.matched_calls > 0);
            assert!(report.records.iter().all(|r| r.marker_id == camera.id && r.thread_key == t.id));
        }
        // Cross-thread aggregate seen before the redesign was 236; exact-thread totals agree.
        assert_eq!(camera_count, 236);

        let sample = session.frames.iter().flat_map(|f| f.threads.values())
            .flat_map(|t| t.samples.iter())
            .find(|sample| {
                session.markers[&sample.marker_id].name == "Profiler.SessionMetadata"
                    && sample.metadata.iter().any(|m| matches!(&m.value,
                        SampleMetadataValue::Bytes(v) if v == b"iPhone10,3"))
            }).expect("typed iPhone machine ID metadata");
        assert!(sample.metadata.iter().any(|m| {
            m.slot == 1 && matches!(m.value, SampleMetadataValue::Int64(15))
        }));
    }
}

#[test]
fn worker_points_follow_time_but_explicit_lanes_keep_their_frame() {
    let mut state = ThreadParseState::new(7);
    let mut frames = BTreeMap::new();
    for ts in [1, 11, 21] {
        handle_begin_or_point_sample(&mut state, &mut frames, &|ns| Some((ns/10) as u32), 1, ts, None, false);
        record_gc_alloc(&mut state,&mut frames,8);
    }
    assert_eq!(frames.len(),3);
    state.explicit_frame = true;
    handle_begin_or_point_sample(&mut state, &mut frames, &|_| Some(3),1,31,None,false);
    assert_eq!(frames[&2].threads[&7].samples.len(),2);
}
