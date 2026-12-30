use crate::unity_views::{format_bytes, format_signed_bytes};
use anyhow::{anyhow, bail, Context, Result};
use byteorder::{LittleEndian, WriteBytesExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::Path;

pub const OBJECT_MEMORY_VERSION_V2: u32 = 2;
pub const OBJECT_MEMORY_VERSION_V3: u32 = 3;
pub const OBJECT_MEMORY_FOOTER_MAGIC: u32 = 0xAFAF_AFAF;

/// Official `GetLoadedObjectReason` enum values from Unity C++ `ObjectMemoryProfiler` (`0..=10`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LoadedObjectReason {
    /// `0`: Scene GameObject / Component / Engine Manager
    SceneObject,
    /// `1`: `Resources/unity_builtin_extra` or `Library/unity default resources`
    BuiltinResources,
    /// `2`: Object has `HideFlags.DontSave` (`DontDestroyOnLoad` or runtime-created procedural asset)
    MarkedDontSave,
    /// `3`: Persistent asset modified/dirty in Unity Editor
    AssetDirtyInEditor,
    /// `5`: Scene asset referenced only by native C++ code (no live managed wrapper)
    SceneAssetReferencedByNativeCodeOnly,
    /// `6`: Scene asset referenced by both native & managed code
    SceneAssetReferenced,
    /// `8`: Project/Bundle asset referenced only by native C++ code (managed wrapper collected or never created)
    AssetReferencedByNativeCodeOnly,
    /// `9`: Project/Bundle asset referenced by managed code (`MonoBehaviour`, static field, etc.)
    AssetReferenced,
    /// `10`: Non-`UnityEngine.Object` entry (GC Root / Stack reference, Native `RootAllocationInfo`, or Heap Summary)
    NotApplicable,
    /// Forward-compatible fallback for unknown future Unity reason codes
    Unknown(i32),
}

impl LoadedObjectReason {
    pub fn from_raw(code: i32) -> Self {
        match code {
            0 => Self::SceneObject,
            1 => Self::BuiltinResources,
            2 => Self::MarkedDontSave,
            3 => Self::AssetDirtyInEditor,
            5 => Self::SceneAssetReferencedByNativeCodeOnly,
            6 => Self::SceneAssetReferenced,
            8 => Self::AssetReferencedByNativeCodeOnly,
            9 => Self::AssetReferenced,
            10 => Self::NotApplicable,
            other => Self::Unknown(other),
        }
    }

    pub fn to_raw(self) -> i32 {
        match self {
            Self::SceneObject => 0,
            Self::BuiltinResources => 1,
            Self::MarkedDontSave => 2,
            Self::AssetDirtyInEditor => 3,
            Self::SceneAssetReferencedByNativeCodeOnly => 5,
            Self::SceneAssetReferenced => 6,
            Self::AssetReferencedByNativeCodeOnly => 8,
            Self::AssetReferenced => 9,
            Self::NotApplicable => 10,
            Self::Unknown(v) => v,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SceneObject => "SceneObject",
            Self::BuiltinResources => "BuiltinResources",
            Self::MarkedDontSave => "MarkedDontSave",
            Self::AssetDirtyInEditor => "AssetDirtyInEditor",
            Self::SceneAssetReferencedByNativeCodeOnly => "SceneAssetReferencedByNativeCodeOnly",
            Self::SceneAssetReferenced => "SceneAssetReferenced",
            Self::AssetReferencedByNativeCodeOnly => "AssetReferencedByNativeCodeOnly",
            Self::AssetReferenced => "AssetReferenced",
            Self::NotApplicable => "System/Root",
            Self::Unknown(_) => "UnknownReason",
        }
    }

    pub fn description_zh(self) -> &'static str {
        match self {
            Self::SceneObject => "当前场景对象或引擎全局 Manager",
            Self::BuiltinResources => "Unity 内置默认资源 (Builtin Resources)",
            Self::MarkedDontSave => "标记为 HideFlags.DontSave (切场景不会自动卸载！)",
            Self::AssetDirtyInEditor => "编辑器中已修改 (Dirty) 的持久化资产",
            Self::SceneAssetReferencedByNativeCodeOnly => "仅被 Native C++ 引用的场景资产",
            Self::SceneAssetReferenced => "被场景与托管脚本引用的场景资产",
            Self::AssetReferencedByNativeCodeOnly => "仅被 Native C++ 引用的外部/Bundle 资产",
            Self::AssetReferenced => "被托管代码或对象引用的外部/Bundle 资产",
            Self::NotApplicable => "GC 根引用 / Native 子系统分配 / 托管堆汇总",
            Self::Unknown(_) => "未知驻留原因",
        }
    }
}

/// Classification of the 4 logical record groups inside `ObjectMemoryProfiler::TakeMemorySnapshot`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectEntryKind {
    /// Loaded `UnityEngine.Object` (`instance_id != 0` or `reason != 10`)
    UnityObject,
    /// Managed GC Root / Stack / Static retention node (`instance_id == 0, memory_size == 0, reason == 10, class_name == ""`)
    GcRootReference,
    /// Native `MemoryProfiler::RootAllocationInfo` subsystem allocation (`instance_id == 0, reason == 10, !class_name.is_empty()`)
    NativeSubsystemAllocation,
    /// Top-level runtime summary (`"Executable & DLLs"`, `"ManagedHeap.UsedSize"`, `"ManagedHeap.ReservedUnusedSize"`)
    RuntimeSummary,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryEntry {
    pub index: usize,
    pub instance_id: i64,
    pub memory_size: i64,
    pub ref_count: usize,
    pub ref_start: usize,
    pub reason: LoadedObjectReason,
    pub name: String,
    pub class_name: String,
    pub kind: ObjectEntryKind,
}

impl ObjectMemoryEntry {
    pub(crate) fn display_class(&self) -> &str {
        if !self.class_name.is_empty() {
            &self.class_name
        } else if self.kind == ObjectEntryKind::RuntimeSummary {
            "RuntimeSummary"
        } else {
            "Object"
        }
    }

    pub fn byte_size(&self) -> u64 {
        self.memory_size.max(0) as u64
    }
}

/// Parsed Unity `ObjectMemoryProfiler` v3 snapshot with bidirectional reference graph.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemorySnapshot {
    pub source_name: String,
    pub is_little_endian: bool,
    pub version: u32,
    pub referenced_indices: Vec<i32>,
    pub entries: Vec<ObjectMemoryEntry>,
    /// `outgoing_refs[i]` = entry indices directly referenced BY `entries[i]`
    pub outgoing_refs: Vec<Vec<usize>>,
    /// `incoming_refs[i]` = entry indices that directly reference `entries[i]` ("Referenced By")
    pub incoming_refs: Vec<Vec<usize>>,
}

fn read_u32_word(bytes: &[u8], word_idx: usize, is_le: bool) -> Result<u32> {
    let off = word_idx
        .checked_mul(4)
        .ok_or_else(|| anyhow!("ObjectMemory word offset overflow"))?;
    if off + 4 > bytes.len() {
        bail!(
            "Unexpected EOF in ObjectMemory stream at byte offset {} (len {})",
            off,
            bytes.len()
        );
    }
    let slice: [u8; 4] = bytes[off..off + 4].try_into().unwrap();
    Ok(if is_le {
        u32::from_le_bytes(slice)
    } else {
        u32::from_be_bytes(slice)
    })
}

/// Reads a 4-byte-padded null-terminated UTF-8 string from the `i32` word stream, matching
/// Unity's `ReadString<core::basic_string>` (`((strlen / 4) + 1)` 32-bit words).
fn read_padded_cstring(bytes: &[u8], word_cursor: &mut usize) -> Result<String> {
    let start_byte = (*word_cursor)
        .checked_mul(4)
        .ok_or_else(|| anyhow!("String offset overflow"))?;
    if start_byte >= bytes.len() {
        bail!("Unexpected EOF reading ObjectMemory string at offset {start_byte}");
    }
    let rem = &bytes[start_byte..];
    let nul_pos = rem
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| anyhow!("Unterminated C-string in ObjectMemory buffer at offset {start_byte}"))?;
    let s = String::from_utf8_lossy(&rem[..nul_pos]).into_owned();
    let words_consumed = (nul_pos / 4) + 1;
    if start_byte + words_consumed * 4 > bytes.len() {
        bail!("Truncated 4-byte string padding in ObjectMemory buffer");
    }
    *word_cursor += words_consumed;
    Ok(s)
}

fn write_padded_cstring(buf: &mut Vec<u8>, s: &str) {
    let raw = s.as_bytes();
    // Strip any embedded NULs to preserve exact C-string framing
    let clean: Vec<u8> = raw.iter().copied().filter(|&b| b != 0).collect();
    let padded_bytes = ((clean.len() / 4) + 1) * 4;
    buf.extend_from_slice(&clean);
    buf.resize(buf.len() + (padded_bytes - clean.len()), 0);
}

pub(super) fn runtime_summary_key(name: &str, class_name: &str) -> Option<&'static str> {
    for candidate in [class_name, name] {
        match candidate {
            "System.ExecutableAndDlls" | "Executable & DLLs" => {
                return Some("System.ExecutableAndDlls");
            }
            "ManagedHeap.UsedSize" => return Some("ManagedHeap.UsedSize"),
            "ManagedHeap.ReservedUnusedSize" => return Some("ManagedHeap.ReservedUnusedSize"),
            _ => {}
        }
    }
    None
}

fn read_i64_words(bytes: &[u8], word_idx: usize, is_le: bool) -> Result<i64> {
    let w0 = read_u32_word(bytes, word_idx, is_le)? as u64;
    let w1 = read_u32_word(bytes, word_idx + 1, is_le)? as u64;
    Ok(if is_le {
        ((w1 << 32) | w0) as i64
    } else {
        ((w0 << 32) | w1) as i64
    })
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum EntryIdWidthMode {
    /// Unity 2019..6000.3 standard v3 (`5` `i32` words before strings: `i32 instanceId`, `i64 memorySize`, `i32 count`, `i32 reason`).
    Classic32,
    /// Unity 6000.6 `TakeMemorySnapshot` hybrid (`6` `i32` words for Group 1 `UnityEngine.Object` with 64-bit `EntityId`,
    /// followed by `5` `i32` words for Groups 2..4 where `instanceId == 0` and `reason == 10`).
    Unity6000_6Hybrid,
    /// Full 64-bit `EntityId` across all groups (`6` `i32` words before strings for every entry).
    Full64,
}

fn try_parse_entry_table(
    bytes: &[u8],
    start_cursor: usize,
    info_count: usize,
    is_le: bool,
    mode: EntryIdWidthMode,
) -> Result<Vec<ObjectMemoryEntry>> {
    let total_words = bytes.len() / 4;
    let mut cursor = start_cursor;
    let mut entries = Vec::with_capacity(info_count.min(65536));
    let mut ref_slice_cursor = 0usize;
    let mut in_tail_groups = false;

    for index in 0..info_count {
        let use_64_id = match mode {
            EntryIdWidthMode::Classic32 => false,
            EntryIdWidthMode::Full64 => true,
            EntryIdWidthMode::Unity6000_6Hybrid => {
                if !in_tail_groups && cursor + 5 <= total_words {
                    let w0 = read_u32_word(bytes, cursor, is_le)?;
                    let w4_reason = read_u32_word(bytes, cursor + 4, is_le)? as i32;
                    // Check if a 6-word Group 1 entry (`reason` in `0..=9` at `cursor + 5`) vs 5-word tail group (`w0 == 0 && w4 == 10`)
                    let w5_reason = if cursor + 6 <= total_words {
                        Some(read_u32_word(bytes, cursor + 5, is_le)? as i32)
                    } else {
                        None
                    };
                    if w0 == 0 && w4_reason == 10 && !matches!(w5_reason, Some(0..=9)) {
                        in_tail_groups = true;
                    }
                }
                !in_tail_groups
            }
        };

        let (instance_id, memory_size, raw_count, raw_reason) = if use_64_id {
            let iid = read_i64_words(bytes, cursor, is_le)?;
            let msz = read_i64_words(bytes, cursor + 2, is_le)?;
            let cnt = read_u32_word(bytes, cursor + 4, is_le)? as i32;
            let rsn = read_u32_word(bytes, cursor + 5, is_le)? as i32;
            cursor += 6;
            (iid, msz, cnt, rsn)
        } else {
            let iid = (read_u32_word(bytes, cursor, is_le)? as i32) as i64;
            let msz = read_i64_words(bytes, cursor + 1, is_le)?;
            let cnt = read_u32_word(bytes, cursor + 3, is_le)? as i32;
            let rsn = read_u32_word(bytes, cursor + 4, is_le)? as i32;
            cursor += 5;
            (iid, msz, cnt, rsn)
        };

        if !(0..=32).contains(&raw_reason) || raw_count < 0 {
            bail!("Implausible ObjectMemory entry header at #{index} (reason={raw_reason}, count={raw_count})");
        }

        let name = read_padded_cstring(bytes, &mut cursor)?;
        let class_name = read_padded_cstring(bytes, &mut cursor)?;

        let ref_count = raw_count as usize;
        let ref_start = ref_slice_cursor;
        ref_slice_cursor = ref_slice_cursor.saturating_add(ref_count);

        let reason = LoadedObjectReason::from_raw(raw_reason);
        let kind = classify_entry(instance_id, memory_size, reason, &name, &class_name);

        entries.push(ObjectMemoryEntry {
            index,
            instance_id,
            memory_size,
            ref_count,
            ref_start,
            reason,
            name,
            class_name,
            kind,
        });
    }

    let footer = read_u32_word(bytes, cursor, is_le)?;
    if footer != OBJECT_MEMORY_FOOTER_MAGIC || cursor + 1 != total_words {
        bail!(
            "Invalid ObjectMemory footer at word {cursor}/{total_words}: expected 0x{OBJECT_MEMORY_FOOTER_MAGIC:08X}, got 0x{footer:08X}"
        );
    }

    Ok(entries)
}

fn classify_entry(
    instance_id: i64,
    memory_size: i64,
    reason: LoadedObjectReason,
    name: &str,
    class_name: &str,
) -> ObjectEntryKind {
    if reason == LoadedObjectReason::NotApplicable && instance_id == 0 {
        if runtime_summary_key(name, class_name).is_some() {
            ObjectEntryKind::RuntimeSummary
        } else if class_name.is_empty() && memory_size == 0 {
            ObjectEntryKind::GcRootReference
        } else {
            ObjectEntryKind::NativeSubsystemAllocation
        }
    } else {
        ObjectEntryKind::UnityObject
    }
}

impl ObjectMemorySnapshot {
    pub fn load_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let p = path.as_ref();
        let bytes = fs::read(p)
            .with_context(|| format!("Failed to read ObjectMemory file {}", p.display()))?;
        Self::from_bytes(p.display().to_string(), &bytes)
    }

    pub fn from_bytes(source_name: impl Into<String>, bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 20 || bytes.len() % 4 != 0 {
            bail!(
                "Invalid ObjectMemory buffer length: {} bytes (expected 4-byte aligned stream >= 20 bytes)",
                bytes.len()
            );
        }

        let endian_flag = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        let is_le = match endian_flag {
            1 => true,
            0 => false,
            other => bail!(
                "Invalid ObjectMemory endianness header: 0x{other:08X} (expected 1 for LE or 0 for BE)"
            ),
        };

        let mut cursor = 1usize;
        let version = read_u32_word(bytes, cursor, is_le)?;
        cursor += 1;
        if version != OBJECT_MEMORY_VERSION_V2 && version != OBJECT_MEMORY_VERSION_V3 {
            bail!(
                "Unsupported ObjectMemoryProfiler version: {version} (expected version {OBJECT_MEMORY_VERSION_V2} or {OBJECT_MEMORY_VERSION_V3})"
            );
        }

        let ref_len = read_u32_word(bytes, cursor, is_le)? as usize;
        cursor += 1;
        if cursor.saturating_add(ref_len).saturating_mul(4) > bytes.len() {
            bail!(
                "Invalid ObjectMemory referenced_indices count: {ref_len} exceeds buffer ({} bytes)",
                bytes.len()
            );
        }
        let mut referenced_indices = Vec::with_capacity(ref_len);
        for _ in 0..ref_len {
            referenced_indices.push(read_u32_word(bytes, cursor, is_le)? as i32);
            cursor += 1;
        }

        let info_count = read_u32_word(bytes, cursor, is_le)? as usize;
        cursor += 1;
        if info_count > 10_000_000 {
            bail!("Unreasonable ObjectMemory entry count: {info_count}");
        }

        // Deterministically parse entry table across Classic 32-bit `InstanceID` (`5` words, Unity 2019..6000.3),
        // Unity 6000.6 `TakeMemorySnapshot` Hybrid (`6` words Group 1 + `5` words Groups 2..4),
        // and Full 64-bit `EntityId` (`6` words all groups), verified against exact `0xAFAFAFAF` footer at EOF.
        let entries = try_parse_entry_table(
            bytes,
            cursor,
            info_count,
            is_le,
            EntryIdWidthMode::Classic32,
        )
        .or_else(|_| {
            try_parse_entry_table(
                bytes,
                cursor,
                info_count,
                is_le,
                EntryIdWidthMode::Unity6000_6Hybrid,
            )
        })
        .or_else(|e| {
            try_parse_entry_table(bytes, cursor, info_count, is_le, EntryIdWidthMode::Full64)
                .map_err(|_| e)
        })?;

        let mut outgoing_refs = vec![Vec::new(); entries.len()];
        let mut incoming_refs = vec![Vec::new(); entries.len()];
        for entry in &entries {
            if entry.ref_count > 0 && entry.ref_start < referenced_indices.len() {
                let end = (entry.ref_start + entry.ref_count).min(referenced_indices.len());
                for &target_raw in &referenced_indices[entry.ref_start..end] {
                    if target_raw >= 0 && (target_raw as usize) < entries.len() {
                        let target = target_raw as usize;
                        outgoing_refs[entry.index].push(target);
                        incoming_refs[target].push(entry.index);
                    }
                }
            }
        }
        for v in &mut outgoing_refs {
            v.sort_unstable();
            v.dedup();
        }
        for v in &mut incoming_refs {
            v.sort_unstable();
            v.dedup();
        }

        Ok(Self {
            source_name: source_name.into(),
            is_little_endian: is_le,
            version,
            referenced_indices,
            entries,
            outgoing_refs,
            incoming_refs,
        })
    }

    /// Encodes this snapshot back into Unity's exact Little-Endian `ObjectMemoryProfiler` v3 binary format (`.omem`).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut flat_refs: Vec<i32> = Vec::new();
        let mut rebuilt_counts: Vec<i32> = Vec::with_capacity(self.entries.len());
        for i in 0..self.entries.len() {
            if let Some(out) = self.outgoing_refs.get(i) {
                rebuilt_counts.push(out.len() as i32);
                for &t in out {
                    flat_refs.push(t as i32);
                }
            } else {
                rebuilt_counts.push(0);
            }
        }

        let needs_64bit_id = self
            .entries
            .iter()
            .any(|e| i32::try_from(e.instance_id).is_err());
        let out_version = if needs_64bit_id {
            OBJECT_MEMORY_VERSION_V3
        } else if self.version == OBJECT_MEMORY_VERSION_V2 || self.version == OBJECT_MEMORY_VERSION_V3
        {
            self.version
        } else {
            OBJECT_MEMORY_VERSION_V3
        };

        let mut buf = Vec::with_capacity(64 + flat_refs.len() * 4 + self.entries.len() * 40);
        buf.write_u32::<LittleEndian>(1)?; // is_little_endian = 1
        buf.write_u32::<LittleEndian>(out_version)?;
        buf.write_u32::<LittleEndian>(flat_refs.len() as u32)?;
        for &r in &flat_refs {
            buf.write_i32::<LittleEndian>(r)?;
        }
        buf.write_u32::<LittleEndian>(self.entries.len() as u32)?;
        for (idx, e) in self.entries.iter().enumerate() {
            if needs_64bit_id {
                let id_u64 = e.instance_id as u64;
                buf.write_u32::<LittleEndian>(id_u64 as u32)?;
                buf.write_u32::<LittleEndian>((id_u64 >> 32) as u32)?;
            } else {
                buf.write_i32::<LittleEndian>(e.instance_id as i32)?;
            }

            let sz_u64 = e.memory_size as u64;
            buf.write_u32::<LittleEndian>(sz_u64 as u32)?;
            buf.write_u32::<LittleEndian>((sz_u64 >> 32) as u32)?;

            buf.write_i32::<LittleEndian>(rebuilt_counts[idx])?;
            buf.write_i32::<LittleEndian>(e.reason.to_raw())?;
            write_padded_cstring(&mut buf, &e.name);
            write_padded_cstring(&mut buf, &e.class_name);
        }
        buf.write_u32::<LittleEndian>(OBJECT_MEMORY_FOOTER_MAGIC)?;
        Ok(buf)
    }

    /// Finds an entry by `#index`, `id:<instance_id>`, or case-insensitive substring of `name` / `class_name`.
    pub fn find_entry(&self, query: &str) -> Option<usize> {
        let q = query.trim();
        if let Some(idx_str) = q.strip_prefix('#') {
            if let Ok(idx) = idx_str.parse::<usize>() {
                if idx < self.entries.len() {
                    return Some(idx);
                }
            }
        }
        if let Some(id_str) = q.strip_prefix("id:") {
            if let Ok(iid) = id_str.parse::<i64>() {
                if let Some(e) = self.entries.iter().find(|e| e.instance_id == iid) {
                    return Some(e.index);
                }
            }
        }
        if let Ok(idx) = q.parse::<usize>() {
            if idx < self.entries.len() {
                return Some(idx);
            }
        }
        let q_lower = q.to_lowercase();
        // Prefer exact name match with largest memory_size, then substring match with largest memory_size
        if let Some(e) = self
            .entries
            .iter()
            .filter(|e| e.name.to_lowercase() == q_lower)
            .max_by_key(|e| e.memory_size)
        {
            return Some(e.index);
        }
        self.entries
            .iter()
            .filter(|e| {
                e.name.to_lowercase().contains(&q_lower)
                    || e.class_name.to_lowercase().contains(&q_lower)
            })
            .max_by_key(|e| e.memory_size)
            .map(|e| e.index)
    }

    /// Traces up to `max_paths` shortest "Referenced By" retention chains from GC Roots / Scene Roots to `target_idx`.
    pub fn find_retention_paths(
        &self,
        target_idx: usize,
        max_depth: usize,
        max_paths: usize,
    ) -> Vec<Vec<usize>> {
        if target_idx >= self.entries.len() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut queue: VecDeque<Vec<usize>> = VecDeque::new();
        queue.push_back(vec![target_idx]);

        while let Some(path) = queue.pop_front() {
            if results.len() >= max_paths {
                break;
            }
            let head = *path.last().unwrap();
            let parents = &self.incoming_refs[head];
            if parents.is_empty() || path.len() > max_depth {
                if path.len() > 1 {
                    let mut forward = path;
                    forward.reverse();
                    results.push(forward);
                }
                continue;
            }

            let mut expanded = false;
            for &p in parents.iter().take(8) {
                if !path.contains(&p) {
                    let mut next = path.clone();
                    next.push(p);
                    queue.push_back(next);
                    expanded = true;
                }
            }
            if !expanded && path.len() > 1 {
                let mut forward = path;
                forward.reverse();
                results.push(forward);
            }
        }
        results
    }

    pub fn format_entry_short(&self, idx: usize) -> String {
        let Some(e) = self.entries.get(idx) else {
            return format!("#{idx}");
        };
        match e.kind {
            ObjectEntryKind::GcRootReference => {
                format!("[GCRoot] {}", if e.name.is_empty() { "<Root>" } else { &e.name })
            }
            ObjectEntryKind::UnityObject => {
                format!(
                    "{} \"{}\" ({}, {})",
                    e.class_name,
                    e.name,
                    format_bytes(e.byte_size()),
                    e.reason.label()
                )
            }
            ObjectEntryKind::NativeSubsystemAllocation => {
                format!(
                    "[Native:{}] \"{}\" ({})",
                    e.class_name,
                    e.name,
                    format_bytes(e.byte_size())
                )
            }
            ObjectEntryKind::RuntimeSummary => {
                let label = if e.name.is_empty() {
                    &e.class_name
                } else {
                    &e.name
                };
                format!("[Summary] {} ({})", label, format_bytes(e.byte_size()))
            }
        }
    }

    pub fn analyze(&self) -> ObjectMemoryReport {
        analyze_object_memory(self)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectClassGroup {
    pub class_name: String,
    pub count: usize,
    pub total_bytes: u64,
    pub max_bytes: u64,
    pub dont_save_count: usize,
    pub dont_save_bytes: u64,
    pub top_objects: Vec<ObjectSummaryItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectSummaryItem {
    pub index: usize,
    pub instance_id: i64,
    pub name: String,
    pub class_name: String,
    pub bytes: u64,
    pub reason: String,
    pub referenced_by_count: usize,
    pub sample_retainer: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReasonBreakdownItem {
    pub reason: String,
    pub description_zh: String,
    pub count: usize,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeAreaGroup {
    pub area_name: String,
    pub count: usize,
    pub total_bytes: u64,
    pub top_allocations: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectDuplicateCluster {
    pub class_name: String,
    pub name: String,
    pub each_bytes: u64,
    pub copies: usize,
    pub wasted_bytes: u64,
    pub instance_ids: Vec<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectOptimizationAdvice {
    pub severity: String,
    pub title_zh: String,
    pub title_en: String,
    pub estimated_savings_bytes: u64,
    pub evidence: Vec<String>,
    pub recommendation_zh: String,
    pub recommendation_en: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryReport {
    pub source_name: String,
    pub total_tracked_bytes: u64,
    pub unity_objects_bytes: u64,
    pub unity_objects_count: usize,
    pub managed_heap_used_bytes: u64,
    pub managed_heap_reserved_unused_bytes: u64,
    pub executable_and_dlls_bytes: u64,
    pub native_subsystem_bytes: u64,
    pub gc_root_entries_count: usize,
    pub health_score: u8,
    pub class_groups: Vec<ObjectClassGroup>,
    pub reason_breakdown: Vec<ReasonBreakdownItem>,
    pub native_areas: Vec<NativeAreaGroup>,
    pub duplicate_clusters: Vec<ObjectDuplicateCluster>,
    pub top_unity_objects: Vec<ObjectSummaryItem>,
    pub recommendations: Vec<ObjectOptimizationAdvice>,
}

pub fn analyze_object_memory(snap: &ObjectMemorySnapshot) -> ObjectMemoryReport {
    let mut unity_objects_bytes = 0u64;
    let mut unity_objects_count = 0usize;
    let mut managed_heap_used_bytes = 0u64;
    let mut managed_heap_reserved_unused_bytes = 0u64;
    let mut executable_and_dlls_bytes = 0u64;
    let mut native_subsystem_bytes = 0u64;
    let mut gc_root_entries_count = 0usize;

    let mut by_class: HashMap<String, Vec<&ObjectMemoryEntry>> = HashMap::new();
    let mut by_reason: BTreeMap<LoadedObjectReason, (usize, u64)> = BTreeMap::new();
    let mut by_area: HashMap<String, Vec<(&str, u64)>> = HashMap::new();
    let mut dup_map: HashMap<(String, String, u64), Vec<i64>> = HashMap::new();
    let mut font_dup_map: HashMap<String, Vec<(i64, u64)>> = HashMap::new();
    let mut all_unity_objs: Vec<&ObjectMemoryEntry> = Vec::new();

    for e in &snap.entries {
        let sz = e.byte_size();
        match e.kind {
            ObjectEntryKind::UnityObject => {
                unity_objects_count += 1;
                unity_objects_bytes += sz;
                let cname = if e.class_name.is_empty() {
                    "Object".to_string()
                } else {
                    e.class_name.clone()
                };
                by_class.entry(cname.clone()).or_default().push(e);
                let r_stat = by_reason.entry(e.reason).or_insert((0, 0));
                r_stat.0 += 1;
                r_stat.1 += sz;
                if cname == "Font" && !e.name.is_empty() && sz >= 64 * 1024 {
                    font_dup_map
                        .entry(e.name.clone())
                        .or_default()
                        .push((e.instance_id, sz));
                } else if !e.name.is_empty() && sz >= 4096 {
                    dup_map
                        .entry((cname, e.name.clone(), sz))
                        .or_default()
                        .push(e.instance_id);
                }
                all_unity_objs.push(e);
            }
            ObjectEntryKind::GcRootReference => {
                gc_root_entries_count += 1;
            }
            ObjectEntryKind::NativeSubsystemAllocation => {
                native_subsystem_bytes += sz;
                let area = if e.class_name.is_empty() {
                    "Native".to_string()
                } else {
                    e.class_name.clone()
                };
                by_area.entry(area).or_default().push((e.name.as_str(), sz));
            }
            ObjectEntryKind::RuntimeSummary => match runtime_summary_key(&e.name, &e.class_name) {
                Some("ManagedHeap.UsedSize") => managed_heap_used_bytes += sz,
                Some("ManagedHeap.ReservedUnusedSize") => {
                    managed_heap_reserved_unused_bytes += sz
                }
                Some("System.ExecutableAndDlls") => executable_and_dlls_bytes += sz,
                _ => native_subsystem_bytes += sz,
            },
        }
    }

    let make_item = |e: &ObjectMemoryEntry| -> ObjectSummaryItem {
        let ref_by = snap.incoming_refs[e.index].len();
        let sample_retainer = snap
            .find_retention_paths(e.index, 4, 1)
            .into_iter()
            .next()
            .map(|p| {
                p.into_iter()
                    .map(|idx| snap.format_entry_short(idx))
                    .collect::<Vec<_>>()
                    .join(" -> ")
            });
        ObjectSummaryItem {
            index: e.index,
            instance_id: e.instance_id,
            name: e.name.clone(),
            class_name: e.class_name.clone(),
            bytes: e.byte_size(),
            reason: e.reason.label().to_string(),
            referenced_by_count: ref_by,
            sample_retainer,
        }
    };

    let mut class_groups: Vec<ObjectClassGroup> = by_class
        .into_iter()
        .map(|(class_name, mut list)| {
            list.sort_by(|a, b| b.memory_size.cmp(&a.memory_size));
            let total_bytes: u64 = list.iter().map(|e| e.byte_size()).sum();
            let max_bytes = list.first().map(|e| e.byte_size()).unwrap_or(0);
            let dont_save_count = list
                .iter()
                .filter(|e| e.reason == LoadedObjectReason::MarkedDontSave)
                .count();
            let dont_save_bytes: u64 = list
                .iter()
                .filter(|e| e.reason == LoadedObjectReason::MarkedDontSave)
                .map(|e| e.byte_size())
                .sum();
            let top_objects = list.iter().take(5).map(|e| make_item(e)).collect();
            ObjectClassGroup {
                class_name,
                count: list.len(),
                total_bytes,
                max_bytes,
                dont_save_count,
                dont_save_bytes,
                top_objects,
            }
        })
        .collect();
    class_groups.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));

    all_unity_objs.sort_by(|a, b| b.memory_size.cmp(&a.memory_size));
    let top_unity_objects: Vec<ObjectSummaryItem> =
        all_unity_objs.iter().take(25).map(|e| make_item(e)).collect();

    let mut reason_breakdown: Vec<ReasonBreakdownItem> = by_reason
        .into_iter()
        .map(|(r, (count, total_bytes))| ReasonBreakdownItem {
            reason: r.label().to_string(),
            description_zh: r.description_zh().to_string(),
            count,
            total_bytes,
        })
        .collect();
    reason_breakdown.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));

    let mut native_areas: Vec<NativeAreaGroup> = by_area
        .into_iter()
        .map(|(area_name, mut allocs)| {
            allocs.sort_by(|a, b| b.1.cmp(&a.1));
            let total_bytes: u64 = allocs.iter().map(|x| x.1).sum();
            let count = allocs.len();
            let top_allocations = allocs
                .into_iter()
                .take(5)
                .map(|(n, sz)| (n.to_string(), sz))
                .collect();
            NativeAreaGroup {
                area_name,
                count,
                total_bytes,
                top_allocations,
            }
        })
        .collect();
    native_areas.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));

    let mut duplicate_clusters: Vec<ObjectDuplicateCluster> = dup_map
        .into_iter()
        .filter_map(|((class_name, name, each_bytes), mut ids)| {
            if ids.len() >= 2 {
                ids.sort_unstable();
                let copies = ids.len();
                Some(ObjectDuplicateCluster {
                    class_name,
                    name,
                    each_bytes,
                    copies,
                    wasted_bytes: each_bytes * (copies as u64 - 1),
                    instance_ids: ids,
                })
            } else {
                None
            }
        })
        .collect();
    for (fname, mut items) in font_dup_map {
        if items.len() >= 2 {
            // Sort largest first (`#4251 SimHei 9.50 MiB`, `#273 SimHei 9.29 MiB`)
            items.sort_by(|a, b| b.1.cmp(&a.1));
            let max_sz = items[0].1;
            let min_sz = items.last().unwrap().1;
            // Same font loaded twice (e.g. Builtin/Resources + AssetBundle) differs slightly by dynamic glyph table size
            if min_sz * 10 >= max_sz * 8 {
                let wasted_bytes: u64 = items.iter().skip(1).map(|x| x.1).sum();
                let instance_ids: Vec<i64> = items.iter().map(|x| x.0).collect();
                duplicate_clusters.push(ObjectDuplicateCluster {
                    class_name: "Font".to_string(),
                    name: fname,
                    each_bytes: min_sz,
                    copies: instance_ids.len(),
                    wasted_bytes,
                    instance_ids,
                });
            }
        }
    }
    duplicate_clusters.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));

    // Build optimization advisor recommendations
    let mut recommendations = Vec::new();
    let dup_waste: u64 = duplicate_clusters.iter().map(|d| d.wasted_bytes).sum();
    if dup_waste >= 256 * 1024 {
        let ev: Vec<String> = duplicate_clusters
            .iter()
            .take(5)
            .map(|d| {
                format!(
                    "{} \"{}\" x{} copies ({} each -> {} redundant)",
                    d.class_name,
                    d.name,
                    d.copies,
                    format_bytes(d.each_bytes),
                    format_bytes(d.wasted_bytes)
                )
            })
            .collect();
        recommendations.push(ObjectOptimizationAdvice {
            severity: if dup_waste >= 16 * 1024 * 1024 {
                "CRITICAL".to_string()
            } else {
                "HIGH".to_string()
            },
            title_zh: format!(
                "清理重复驻留的同名同尺寸 Unity 对象（预计可省 {}）",
                format_bytes(dup_waste)
            ),
            title_en: format!(
                "Deduplicate redundant Unity Objects in memory (Est. savings: {})",
                format_bytes(dup_waste)
            ),
            estimated_savings_bytes: dup_waste,
            evidence: ev,
            recommendation_zh: "检查是否存在 Resources 与 AssetBundle 双重打包、Prefab 实例化深拷贝材质/纹理，或 TMP 动态字体多页冗余图集子资产。".to_string(),
            recommendation_en: "Inspect AssetBundle vs Resources duplication, runtime Material/Mesh instantiation, or orphaned TMP dynamic font sub-atlases.".to_string(),
        });
    }

    let dont_save_objs: Vec<&ObjectMemoryEntry> = all_unity_objs
        .iter()
        .copied()
        .filter(|e| e.reason == LoadedObjectReason::MarkedDontSave && e.byte_size() >= 64 * 1024)
        .collect();
    let dont_save_total: u64 = dont_save_objs.iter().map(|e| e.byte_size()).sum();
    if dont_save_total >= 4 * 1024 * 1024 {
        let ev: Vec<String> = dont_save_objs
            .iter()
            .take(5)
            .map(|e| {
                format!(
                    "{} \"{}\" ({}, InstanceID={})",
                    e.class_name,
                    e.name,
                    format_bytes(e.byte_size()),
                    e.instance_id
                )
            })
            .collect();
        recommendations.push(ObjectOptimizationAdvice {
            severity: if dont_save_total >= 32 * 1024 * 1024 {
                "HIGH".to_string()
            } else {
                "MEDIUM".to_string()
            },
            title_zh: format!(
                "审查 MarkedDontSave 常驻大对象（共 {}，Resources.UnloadUnusedAssets 不会自动回收！）",
                format_bytes(dont_save_total)
            ),
            title_en: format!(
                "Audit MarkedDontSave objects ({} pinned across scene loads)",
                format_bytes(dont_save_total)
            ),
            estimated_savings_bytes: dont_save_total / 3,
            evidence: ev,
            recommendation_zh: "带有 HideFlags.DontSave 的 RenderTexture、Texture2D、Mesh 或 DontDestroyOnLoad 节点在切场景和 UnloadUnusedAssets 时永不卸载，需在业务退出时显式 DestroyImmediate / Release。".to_string(),
            recommendation_en: "Objects with HideFlags.DontSave survive scene transitions and Resources.UnloadUnusedAssets(); explicitly Destroy() unused procedural textures/render targets.".to_string(),
        });
    }

    let native_only_objs: Vec<&ObjectMemoryEntry> = all_unity_objs
        .iter()
        .copied()
        .filter(|e| {
            matches!(
                e.reason,
                LoadedObjectReason::AssetReferencedByNativeCodeOnly
                    | LoadedObjectReason::SceneAssetReferencedByNativeCodeOnly
            ) && snap.incoming_refs[e.index].is_empty()
        })
        .collect();
    let native_only_unreferenced_bytes: u64 = native_only_objs.iter().map(|e| e.byte_size()).sum();
    if native_only_unreferenced_bytes >= 2 * 1024 * 1024 {
        let ev: Vec<String> = native_only_objs
            .iter()
            .take(5)
            .map(|e| {
                format!(
                    "{} \"{}\" ({}, {})",
                    e.class_name,
                    e.name,
                    format_bytes(e.byte_size()),
                    e.reason.label()
                )
            })
            .collect();
        recommendations.push(ObjectOptimizationAdvice {
            severity: "MEDIUM".to_string(),
            title_zh: format!(
                "触发 Resources.UnloadUnusedAssets 回收无父引用的 Native-Only 残留资产（{}）",
                format_bytes(native_only_unreferenced_bytes)
            ),
            title_en: format!(
                "Reclaim unreferenced NativeCodeOnly assets via UnloadUnusedAssets ({})",
                format_bytes(native_only_unreferenced_bytes)
            ),
            estimated_savings_bytes: native_only_unreferenced_bytes,
            evidence: ev,
            recommendation_zh: "这些资产已无托管脚本包装器且在引用图中入度为 0，在场景切换或大型 UI 关闭后调用 Resources.UnloadUnusedAssets() 或卸载对应 AssetBundle 即可释放。".to_string(),
            recommendation_en: "These assets have no managed C# wrapper and 0 incoming object references; call Resources.UnloadUnusedAssets() or AssetBundle.Unload(true) after transitions.".to_string(),
        });
    }

    if managed_heap_reserved_unused_bytes > 16 * 1024 * 1024
        && managed_heap_reserved_unused_bytes > managed_heap_used_bytes
    {
        recommendations.push(ObjectOptimizationAdvice {
            severity: "MEDIUM".to_string(),
            title_zh: format!(
                "托管堆空闲预留偏高（Used {} vs ReservedUnused {}）",
                format_bytes(managed_heap_used_bytes),
                format_bytes(managed_heap_reserved_unused_bytes)
            ),
            title_en: format!(
                "High Managed Heap fragmentation/headroom (Used {} vs Unused {})",
                format_bytes(managed_heap_used_bytes),
                format_bytes(managed_heap_reserved_unused_bytes)
            ),
            estimated_savings_bytes: managed_heap_reserved_unused_bytes / 2,
            evidence: vec![format!(
                "ManagedHeap.UsedSize = {}, ManagedHeap.ReservedUnusedSize = {}",
                format_bytes(managed_heap_used_bytes),
                format_bytes(managed_heap_reserved_unused_bytes)
            )],
            recommendation_zh: "Boehm GC 堆在峰值分配后不会轻易向 OS 归还大块页。请结合 CPU Profiler 的 GC.Alloc 热点定位初始化期间的临时大数组/字符串分配峰值，并开启 Incremental GC。".to_string(),
            recommendation_en: "Boehm GC retains peak heap pages; eliminate startup/loading transient array allocations and enable Incremental GC.".to_string(),
        });
    }

    recommendations.sort_by(|a, b| b.estimated_savings_bytes.cmp(&a.estimated_savings_bytes));

    let total_tracked_bytes = unity_objects_bytes
        + managed_heap_used_bytes
        + managed_heap_reserved_unused_bytes
        + executable_and_dlls_bytes
        + native_subsystem_bytes;

    let mut penalty = 0u32;
    if dup_waste >= 32 * 1024 * 1024 {
        penalty += 22;
    } else if dup_waste >= 2 * 1024 * 1024 {
        penalty += 10;
    }
    if dont_save_total >= 64 * 1024 * 1024 {
        penalty += 15;
    } else if dont_save_total >= 8 * 1024 * 1024 {
        penalty += 6;
    }
    if native_only_unreferenced_bytes >= 16 * 1024 * 1024 {
        penalty += 10;
    }
    let health_score = 100u32.saturating_sub(penalty).max(20) as u8;

    ObjectMemoryReport {
        source_name: snap.source_name.clone(),
        total_tracked_bytes,
        unity_objects_bytes,
        unity_objects_count,
        managed_heap_used_bytes,
        managed_heap_reserved_unused_bytes,
        executable_and_dlls_bytes,
        native_subsystem_bytes,
        gc_root_entries_count,
        health_score,
        class_groups,
        reason_breakdown,
        native_areas,
        duplicate_clusters,
        top_unity_objects,
        recommendations,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectClassDiff {
    pub class_name: String,
    pub count_a: usize,
    pub count_b: usize,
    pub delta_count: isize,
    pub bytes_a: u64,
    pub bytes_b: u64,
    pub delta_bytes: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryDiffReport {
    pub base_name: String,
    pub current_name: String,
    pub delta_total_tracked: i64,
    pub delta_unity_objects: i64,
    pub delta_managed_used: i64,
    pub class_diffs: Vec<ObjectClassDiff>,
    pub new_objects: Vec<ObjectSummaryItem>,
}

pub fn diff_object_memory(
    base: &ObjectMemorySnapshot,
    current: &ObjectMemorySnapshot,
) -> ObjectMemoryDiffReport {
    let rep_a = base.analyze();
    let rep_b = current.analyze();

    let mut map_a: HashMap<String, (usize, u64)> = HashMap::new();
    for g in &rep_a.class_groups {
        map_a.insert(g.class_name.clone(), (g.count, g.total_bytes));
    }
    let mut all_classes: BTreeMap<String, ((usize, u64), (usize, u64))> = BTreeMap::new();
    for (k, v) in map_a {
        all_classes.entry(k).or_default().0 = v;
    }
    for g in &rep_b.class_groups {
        all_classes.entry(g.class_name.clone()).or_default().1 = (g.count, g.total_bytes);
    }

    let mut class_diffs: Vec<ObjectClassDiff> = all_classes
        .into_iter()
        .map(|(class_name, ((ca, ba), (cb, bb)))| ObjectClassDiff {
            class_name,
            count_a: ca,
            count_b: cb,
            delta_count: cb as isize - ca as isize,
            bytes_a: ba,
            bytes_b: bb,
            delta_bytes: bb as i64 - ba as i64,
        })
        .filter(|d| d.delta_bytes != 0 || d.delta_count != 0)
        .collect();
    class_diffs.sort_by(|a, b| b.delta_bytes.abs().cmp(&a.delta_bytes.abs()));

    let base_ids: std::collections::HashSet<i64> = base
        .entries
        .iter()
        .filter(|e| e.kind == ObjectEntryKind::UnityObject && e.instance_id != 0)
        .map(|e| e.instance_id)
        .collect();

    let mut new_entries: Vec<&ObjectMemoryEntry> = current
        .entries
        .iter()
        .filter(|e| {
            e.kind == ObjectEntryKind::UnityObject
                && e.instance_id != 0
                && !base_ids.contains(&e.instance_id)
        })
        .collect();
    new_entries.sort_by(|a, b| b.memory_size.cmp(&a.memory_size));

    let new_objects = new_entries
        .into_iter()
        .take(25)
        .map(|e| ObjectSummaryItem {
            index: e.index,
            instance_id: e.instance_id,
            name: e.name.clone(),
            class_name: e.class_name.clone(),
            bytes: e.byte_size(),
            reason: e.reason.label().to_string(),
            referenced_by_count: current.incoming_refs[e.index].len(),
            sample_retainer: None,
        })
        .collect();

    ObjectMemoryDiffReport {
        base_name: base.source_name.clone(),
        current_name: current.source_name.clone(),
        delta_total_tracked: rep_b.total_tracked_bytes as i64 - rep_a.total_tracked_bytes as i64,
        delta_unity_objects: rep_b.unity_objects_bytes as i64 - rep_a.unity_objects_bytes as i64,
        delta_managed_used: rep_b.managed_heap_used_bytes as i64
            - rep_a.managed_heap_used_bytes as i64,
        class_diffs,
        new_objects,
    }
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Exports a standalone dark-themed HTML5 Unity ObjectMemory ("Take Sample") diagnosis report.
pub fn export_object_memory_html(
    snap: &ObjectMemorySnapshot,
    diff: Option<&ObjectMemoryDiffReport>,
) -> String {
    let rep = snap.analyze();
    let mut html = String::with_capacity(32 * 1024);
    html.push_str(&format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"/>
<title>Unity ObjectMemory Report — {title}</title>
<style>
  body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; padding: 24px; }}
  .container {{ max-width: 1240px; margin: 0 auto; }}
  h1, h2, h3 {{ color: #f8fafc; margin-top: 0; }}
  .cards {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(210px, 1fr)); gap: 14px; margin-bottom: 24px; }}
  .card {{ background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 16px; }}
  .card .label {{ font-size: 12px; color: #94a3b8; text-transform: uppercase; }}
  .card .val {{ font-size: 22px; font-weight: 700; color: #38bdf8; margin-top: 6px; }}
  .section {{ background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 20px; margin-bottom: 20px; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
  th, td {{ text-align: left; padding: 8px 10px; border-bottom: 1px solid #334155; }}
  th {{ color: #94a3b8; font-weight: 600; }}
  .badge {{ display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11px; font-weight: 700; }}
  .CRITICAL {{ background: #7f1d1d; color: #fecaca; }}
  .HIGH {{ background: #7c2d12; color: #fed7aa; }}
  .MEDIUM {{ background: #713f12; color: #fef08a; }}
  code {{ background: #0f172a; padding: 2px 6px; border-radius: 4px; color: #cbd5e1; font-size: 12px; }}
</style>
</head>
<body>
<div class="container">
  <h1>Unity ObjectMemory 快照诊断报告</h1>
  <p style="color:#94a3b8">数据源: <code>{title}</code> · Unity Objects: <b>{obj_cnt}</b> · GC Roots: <b>{root_cnt}</b></p>
  <div class="cards">
    <div class="card"><div class="label">Health Score</div><div class="val">{score}/100</div></div>
    <div class="card"><div class="label">Total Tracked</div><div class="val">{tot}</div></div>
    <div class="card"><div class="label">Unity Objects</div><div class="val">{uobj}</div></div>
    <div class="card"><div class="label">Managed Heap (Used / Unused)</div><div class="val">{m_used} / {m_unused}</div></div>
    <div class="card"><div class="label">Native Subsystems</div><div class="val">{nat}</div></div>
    <div class="card"><div class="label">Executable &amp; DLLs</div><div class="val">{exe}</div></div>
  </div>
"#,
        title = html_esc(&rep.source_name),
        obj_cnt = rep.unity_objects_count,
        root_cnt = rep.gc_root_entries_count,
        score = rep.health_score,
        tot = format_bytes(rep.total_tracked_bytes),
        uobj = format_bytes(rep.unity_objects_bytes),
        m_used = format_bytes(rep.managed_heap_used_bytes),
        m_unused = format_bytes(rep.managed_heap_reserved_unused_bytes),
        nat = format_bytes(rep.native_subsystem_bytes),
        exe = format_bytes(rep.executable_and_dlls_bytes),
    ));

    if !rep.recommendations.is_empty() {
        html.push_str("<div class=\"section\"><h2>优化建议 (Optimization Advisor)</h2>");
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

    if let Some(d) = diff {
        html.push_str(&format!(
            "<div class=\"section\"><h2>快照对比 (Diff vs <code>{}</code>)</h2>\
             <p>总追踪变化: <b>{}</b> · Unity 对象变化: <b>{}</b> · 托管堆变化: <b>{}</b></p>\
             <table><thead><tr><th>Class</th><th>Count (A -> B)</th><th>Delta Bytes</th></tr></thead><tbody>",
            html_esc(&d.base_name),
            format_signed_bytes(d.delta_total_tracked),
            format_signed_bytes(d.delta_unity_objects),
            format_signed_bytes(d.delta_managed_used),
        ));
        for cd in d.class_diffs.iter().take(20) {
            html.push_str(&format!(
                "<tr><td><code>{}</code></td><td>{} -> {} ({:+})</td><td>{}</td></tr>",
                html_esc(&cd.class_name),
                cd.count_a,
                cd.count_b,
                cd.delta_count,
                format_signed_bytes(cd.delta_bytes),
            ));
        }
        html.push_str("</tbody></table></div>");
    }

    html.push_str("<div class=\"section\"><h2>按 Unity 类型统计 (Top Classes)</h2><table><thead><tr><th>Class</th><th>Count</th><th>Total Size</th><th>Max Single</th><th>MarkedDontSave</th></tr></thead><tbody>");
    for g in rep.class_groups.iter().take(25) {
        html.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td><b>{}</b></td><td>{}</td><td>{} ({})</td></tr>",
            html_esc(&g.class_name),
            g.count,
            format_bytes(g.total_bytes),
            format_bytes(g.max_bytes),
            g.dont_save_count,
            format_bytes(g.dont_save_bytes),
        ));
    }
    html.push_str("</tbody></table></div>");

    html.push_str("<div class=\"section\"><h2>按驻留原因分布 (LoadedObjectReason)</h2><table><thead><tr><th>Reason</th><th>Count</th><th>Total Size</th><th>说明</th></tr></thead><tbody>");
    for r in &rep.reason_breakdown {
        html.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td><b>{}</b></td><td>{}</td></tr>",
            html_esc(&r.reason),
            r.count,
            format_bytes(r.total_bytes),
            html_esc(&r.description_zh),
        ));
    }
    html.push_str("</tbody></table></div>");

    html.push_str("<div class=\"section\"><h2>最大 Unity 对象与引用链 (Top Objects &amp; Referenced By)</h2><table><thead><tr><th>#</th><th>Class</th><th>Name</th><th>Size</th><th>Reason</th><th>Referenced By Chain</th></tr></thead><tbody>");
    for o in &rep.top_unity_objects {
        html.push_str(&format!(
            "<tr><td>#{}</td><td><code>{}</code></td><td><code>{}</code></td><td><b>{}</b></td><td>{}</td><td><code>{}</code></td></tr>",
            o.index,
            html_esc(&o.class_name),
            html_esc(&o.name),
            format_bytes(o.bytes),
            html_esc(&o.reason),
            html_esc(o.sample_retainer.as_deref().unwrap_or("<Root / Native>")),
        ));
    }
    html.push_str("</tbody></table></div></div></body></html>");
    html
}

/// Builds a deterministic synthetic `ObjectMemorySnapshot` for unit tests and CLI/REPL demos.
pub fn build_synthetic_object_memory_snapshot(post_wave: bool) -> Vec<u8> {
    let mut entries = vec![
        ObjectMemoryEntry {
            index: 0,
            instance_id: 10200,
            memory_size: 16 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::AssetReferenced,
            name: "UI_MainAtlas_2048".to_string(),
            class_name: "Texture2D".to_string(),
            kind: ObjectEntryKind::UnityObject,
        },
        ObjectMemoryEntry {
            index: 1,
            instance_id: 10204,
            memory_size: 16 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::AssetReferencedByNativeCodeOnly,
            name: "UI_MainAtlas_2048".to_string(),
            class_name: "Texture2D".to_string(),
            kind: ObjectEntryKind::UnityObject,
        },
        ObjectMemoryEntry {
            index: 2,
            instance_id: 10310,
            memory_size: 8 * 1024 * 1024,
            ref_count: 1,
            ref_start: 0,
            reason: LoadedObjectReason::MarkedDontSave,
            name: "Camera_HDR_ColorRT".to_string(),
            class_name: "RenderTexture".to_string(),
            kind: ObjectEntryKind::UnityObject,
        },
        ObjectMemoryEntry {
            index: 3,
            instance_id: 10400,
            memory_size: 4096,
            ref_count: 1,
            ref_start: 0,
            reason: LoadedObjectReason::SceneObject,
            name: "Game.UI.HomeForm".to_string(),
            class_name: "MonoBehaviour".to_string(),
            kind: ObjectEntryKind::UnityObject,
        },
        ObjectMemoryEntry {
            index: 4,
            instance_id: 0,
            memory_size: 0,
            ref_count: 1,
            ref_start: 0,
            reason: LoadedObjectReason::NotApplicable,
            name: "GCHandle -> Game.UIManager.s_Instance".to_string(),
            class_name: String::new(),
            kind: ObjectEntryKind::GcRootReference,
        },
        ObjectMemoryEntry {
            index: 5,
            instance_id: 0,
            memory_size: 12 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::NotApplicable,
            name: "GfxDeviceMetal".to_string(),
            class_name: "GfxDevice".to_string(),
            kind: ObjectEntryKind::NativeSubsystemAllocation,
        },
        ObjectMemoryEntry {
            index: 6,
            instance_id: 0,
            memory_size: 42 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::NotApplicable,
            name: String::new(),
            class_name: "System.ExecutableAndDlls".to_string(),
            kind: ObjectEntryKind::RuntimeSummary,
        },
        ObjectMemoryEntry {
            index: 7,
            instance_id: 0,
            memory_size: 18 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::NotApplicable,
            name: String::new(),
            class_name: "ManagedHeap.UsedSize".to_string(),
            kind: ObjectEntryKind::RuntimeSummary,
        },
        ObjectMemoryEntry {
            index: 8,
            instance_id: 0,
            memory_size: 24 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::NotApplicable,
            name: String::new(),
            class_name: "ManagedHeap.ReservedUnusedSize".to_string(),
            kind: ObjectEntryKind::RuntimeSummary,
        },
    ];

    let mut outgoing_refs = vec![Vec::new(); entries.len()];
    // Root(4) -> HomeForm(3) -> UI_MainAtlas_2048(0)
    outgoing_refs[4] = vec![3];
    outgoing_refs[3] = vec![0];

    if post_wave {
        let extra_idx = entries.len();
        entries.push(ObjectMemoryEntry {
            index: extra_idx,
            instance_id: 20990,
            memory_size: 6 * 1024 * 1024,
            ref_count: 0,
            ref_start: 0,
            reason: LoadedObjectReason::MarkedDontSave,
            name: "BattleWave_ProceduralMesh".to_string(),
            class_name: "Mesh".to_string(),
            kind: ObjectEntryKind::UnityObject,
        });
        outgoing_refs.push(Vec::new());
    }

    let snap = ObjectMemorySnapshot {
        source_name: "synthetic.omem".to_string(),
        is_little_endian: true,
        version: OBJECT_MEMORY_VERSION_V3,
        referenced_indices: Vec::new(),
        entries,
        outgoing_refs,
        incoming_refs: Vec::new(),
    };
    snap.to_bytes().expect("serialize synthetic ObjectMemory")
}
