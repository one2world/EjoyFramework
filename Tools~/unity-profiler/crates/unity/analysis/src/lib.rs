pub mod platform_cpu;
pub mod compare;
pub mod cpu;
pub mod omem;
pub mod snap;
pub mod store;

pub use compare::multi_compare;
pub use cpu::{cpu_analysis, profiler};
pub use omem::object_memory;
pub use snap::{
    advisor, backtrace, crawler, diff, dominator, export, snap_deep, snapshot, unity_views,
};

use advisor::{analyze_optimizations, OptimizationReport};
use anyhow::Result;
use backtrace::BacktraceReport;
use crawler::{NodeKind, ObjectGraph};
use dominator::{DominatorTree, IgnoredBackref};
use snapshot::RawSnapshotData;
use std::path::Path;
use unity_views::{
    build_summary_report, build_unity_objects_breakdown, find_leaked_managed_shells,
    find_bundle_only_assets, find_potential_duplicates_in_graph, BundleOnlyAssetGroup,
    LeakedShellEntry, PotentialDuplicateGroup, SummaryReport,
    UnityObjectTypeGroup,
};

/// High-level analyzed Unity Memory Snapshot combining `MemorySnapshotAnalyzer` graph/dominator/backtrace
/// capabilities with `com.unity.memoryprofiler@1.1.12` Native + Managed views.
pub struct AnalyzedSnapshot {
    pub raw: RawSnapshotData,
    pub graph: ObjectGraph,
    pub dominator: DominatorTree,
    pub ignored_backrefs: Vec<IgnoredBackref>,
}

impl AnalyzedSnapshot {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let raw = RawSnapshotData::load_file(path)?;
        Ok(Self::from_raw(raw))
    }

    pub fn from_bytes(source_name: impl Into<String>, bytes: Vec<u8>) -> Result<Self> {
        let raw = RawSnapshotData::load_bytes(source_name, bytes)?;
        Ok(Self::from_raw(raw))
    }

    pub fn from_raw(mut raw: RawSnapshotData) -> Self {
        let graph = ObjectGraph::crawl(&mut raw);
        let dominator = DominatorTree::compute(&graph, &raw, &[]);
        Self {
            raw,
            graph,
            dominator,
            ignored_backrefs: Vec::new(),
        }
    }

    /// Adds an `ignorebackref` rule and recomputes the Dominator Tree cleanly.
    pub fn add_ignored_backref(&mut self, rule: IgnoredBackref) {
        if !self.ignored_backrefs.contains(&rule) {
            self.ignored_backrefs.push(rule);
            self.recompute_dominators();
        }
    }

    pub fn clear_ignored_backrefs(&mut self) {
        if !self.ignored_backrefs.is_empty() {
            self.ignored_backrefs.clear();
            self.recompute_dominators();
        }
    }

    pub fn recompute_dominators(&mut self) {
        self.dominator =
            DominatorTree::compute(&self.graph, &self.raw, &self.ignored_backrefs);
    }

    pub fn summary(&self) -> SummaryReport {
        build_summary_report(&self.raw, &self.graph, &self.dominator, &self.ignored_backrefs)
    }

    pub fn unity_objects(&self) -> Vec<UnityObjectTypeGroup> {
        build_unity_objects_breakdown(&self.raw, &self.graph)
    }

    pub fn leaked_shells(&self) -> Vec<LeakedShellEntry> {
        find_leaked_managed_shells(
            &self.raw,
            &self.graph,
            &self.dominator,
            &self.ignored_backrefs,
        )
    }

    pub fn potential_duplicates(&self) -> Vec<PotentialDuplicateGroup> {
        find_potential_duplicates_in_graph(&self.raw, &self.graph).0
    }

    /// Same-name groups excluded from duplicate waste (same single AssetBundle siblings / per-owner names).
    pub fn excluded_same_name_groups(&self) -> Vec<PotentialDuplicateGroup> {
        find_potential_duplicates_in_graph(&self.raw, &self.graph).1
    }

    /// Loaded assets referenced only by their AssetBundle (loaded but unused at capture time).
    pub fn bundle_only_assets(&self) -> Vec<BundleOnlyAssetGroup> {
        find_bundle_only_assets(&self.raw, &self.graph)
    }

    pub fn advise(&self, baseline: Option<&AnalyzedSnapshot>) -> OptimizationReport {
        analyze_optimizations(self, baseline)
    }

    pub fn backtrace(&self, node_id: usize, max_depth: usize, group_statics: bool) -> Option<BacktraceReport> {
        BacktraceReport::compute(
            node_id,
            max_depth,
            group_statics,
            &self.graph,
            &self.dominator,
            &self.raw,
            &self.ignored_backrefs,
        )
    }

    /// Resolves a user query (hex address `0x...`, `#node_id`, or `po:postorder_idx`) to a graph `node_id`.
    pub fn resolve_node(&self, target: &str) -> Option<usize> {
        let s = target.trim();
        if let Some(rest) = s.strip_prefix('#') {
            let nid: usize = rest.parse().ok()?;
            return (nid < self.graph.nodes.len()).then_some(nid);
        }
        if let Some(rest) = s.strip_prefix("po:") {
            let po: usize = rest.parse().ok()?;
            return self.graph.postorder_to_node.get(po).copied();
        }
        let addr = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            u64::from_str_radix(hex, 16).ok()?
        } else {
            s.parse::<u64>().ok()?
        };

        if let Some(&m_idx) = self.graph.address_to_managed.get(&addr) {
            return Some(self.graph.managed_to_node[m_idx]);
        }
        for nobj in &self.raw.native_objects {
            if nobj.address == addr {
                return Some(self.graph.native_to_node[nobj.index]);
            }
        }
        if addr < self.graph.nodes.len() as u64 {
            return Some(addr as usize);
        }
        None
    }

    /// Inspects fields and raw values of a Managed Object (`dumpobj`).
    pub fn inspect_managed_object(&self, managed_index: usize) -> Option<ManagedObjectDetails> {
        let m = self.graph.managed_objects.get(managed_index)?;
        let ty = &self.raw.managed_types[m.type_index];
        let node_id = self.graph.managed_to_node[managed_index];
        let mut fields_out = Vec::new();

        if let Some((_, slice)) = self.raw.find_heap_slice(m.address) {
            if ty.is_array() {
                if let (Some(alen), Some(elem_t_idx)) =
                    (m.array_length, ty.base_or_element_type_index)
                {
                    if let Some(elem_ty) = self.raw.managed_types.get(elem_t_idx) {
                        let arr_hdr = self.raw.vm_info.array_header_size as usize;
                        let stride = if elem_ty.is_value_type() {
                            elem_ty.size.max(0) as usize
                        } else {
                            self.raw.vm_info.pointer_size as usize
                        };
                        if stride > 0 {
                            for idx in 0..alen.min(16) {
                                let off = arr_hdr + idx * stride;
                                if off + stride > slice.len() {
                                    break;
                                }
                                let val_str = format_field_value(
                                    &self.raw,
                                    &self.graph,
                                    elem_t_idx,
                                    slice,
                                    off,
                                );
                                fields_out.push(InspectedField {
                                    name: format!("[{idx}]"),
                                    type_name: elem_ty.name.clone(),
                                    offset: off,
                                    value: val_str,
                                });
                            }
                        }
                    }
                }
            } else {
                for &fid in &ty.instance_field_indices {
                    let f = &self.raw.managed_fields[fid];
                    let off = f.offset.max(0) as usize;
                    let ft = self.raw.managed_types.get(f.type_index);
                    let ft_name = ft.map(|t| t.name.clone()).unwrap_or_default();
                    let val_str =
                        format_field_value(&self.raw, &self.graph, f.type_index, slice, off);
                    fields_out.push(InspectedField {
                        name: f.name.clone(),
                        type_name: ft_name,
                        offset: off,
                        value: val_str,
                    });
                }
            }
        }

        Some(ManagedObjectDetails {
            managed_index,
            node_id,
            postorder_index: self.graph.nodes[node_id].postorder_index,
            address: m.address,
            type_name: ty.name.clone(),
            assembly: ty.assembly.clone(),
            shallow_size: m.size,
            retained_size: self.dominator.retained_sizes[node_id],
            is_leaked_shell: m.is_leaked_shell,
            string_preview: m.string_preview.clone(),
            array_length: m.array_length,
            fields: fields_out,
        })
    }

    pub fn managed_index_for_node(&self, node_id: usize) -> Option<usize> {
        match self.graph.nodes.get(node_id)?.kind {
            NodeKind::ManagedObject { managed_index } => Some(managed_index),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct InspectedField {
    pub name: String,
    pub type_name: String,
    pub offset: usize,
    pub value: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ManagedObjectDetails {
    pub managed_index: usize,
    pub node_id: usize,
    pub postorder_index: Option<usize>,
    pub address: u64,
    pub type_name: String,
    pub assembly: String,
    pub shallow_size: u64,
    pub retained_size: u64,
    pub is_leaked_shell: bool,
    pub string_preview: Option<String>,
    pub array_length: Option<usize>,
    pub fields: Vec<InspectedField>,
}

fn format_field_value(
    raw: &RawSnapshotData,
    graph: &ObjectGraph,
    type_idx: usize,
    obj_slice: &[u8],
    offset: usize,
) -> String {
    let Some(ft) = raw.managed_types.get(type_idx) else {
        return "<unknown>".to_string();
    };
    if offset >= obj_slice.len() {
        return "<out-of-bounds>".to_string();
    }
    let rem = &obj_slice[offset..];
    if ft.is_value_type() {
        match ft.name.as_str() {
            "System.Int32" if rem.len() >= 4 => {
                format!("{}", i32::from_le_bytes(rem[..4].try_into().unwrap()))
            }
            "System.UInt32" if rem.len() >= 4 => {
                format!("{}", u32::from_le_bytes(rem[..4].try_into().unwrap()))
            }
            "System.Int64" if rem.len() >= 8 => {
                format!("{}", i64::from_le_bytes(rem[..8].try_into().unwrap()))
            }
            "System.UInt64" if rem.len() >= 8 => {
                format!("0x{:X}", u64::from_le_bytes(rem[..8].try_into().unwrap()))
            }
            "System.Single" if rem.len() >= 4 => {
                format!("{:.4}", f32::from_le_bytes(rem[..4].try_into().unwrap()))
            }
            "System.Double" if rem.len() >= 8 => {
                format!("{:.6}", f64::from_le_bytes(rem[..8].try_into().unwrap()))
            }
            "System.Boolean" if !rem.is_empty() => format!("{}", rem[0] != 0),
            "System.Byte" if !rem.is_empty() => format!("0x{:02X}", rem[0]),
            "System.IntPtr" | "System.UIntPtr" => {
                let ptr = raw.read_ptr(rem).unwrap_or(0);
                if ptr == 0 {
                    "0x0 (NULL)".to_string()
                } else {
                    format!("0x{ptr:X}")
                }
            }
            _ => {
                let take = (ft.size.max(0) as usize).min(rem.len()).min(16);
                let hex: Vec<String> = rem[..take].iter().map(|b| format!("{b:02X}")).collect();
                format!("struct({}) [{}]", ft.name, hex.join(" "))
            }
        }
    } else {
        let ptr = raw.read_ptr(rem).unwrap_or(0);
        if ptr == 0 {
            "null".to_string()
        } else if let Some(&m_idx) = graph.address_to_managed.get(&ptr) {
            let nid = graph.managed_to_node[m_idx];
            format!(
                "0x{ptr:X} -> #{} {}",
                nid,
                graph.node_display_name(nid, raw)
            )
        } else {
            format!("0x{ptr:X}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::compare_snapshots;
    use crate::export::{export_backtrace_dot, export_dominator_dot, export_treemap_html};
    use unity_snap_format::build_synthetic_unity_snapshot;

    #[test]
    fn full_analysis_pipeline_and_diff() {
        let snap_a = AnalyzedSnapshot::from_bytes("snapA.snap", build_synthetic_unity_snapshot(false))
            .expect("analyze snap A");
        let snap_b = AnalyzedSnapshot::from_bytes("snapB.snap", build_synthetic_unity_snapshot(true))
            .expect("analyze snap B");

        let sum_a = snap_a.summary();
        assert_eq!(sum_a.product_name, "StarArenaRPG");
        assert_eq!(sum_a.leaked_shells_count, 1);

        // Verify Leaked Managed Shell detection & Retained Size (includes 12 KiB m_LootTable + string!)
        let leaks_a = snap_a.leaked_shells();
        assert_eq!(leaks_a.len(), 1);
        assert_eq!(leaks_a[0].managed_type, "Game.EnemyController");
        assert!(leaks_a[0].retained_size > 12_288);
        assert!(leaks_a[0].shortest_retaining_path.contains("m_LeakedEnemy"));

        // Verify Backtrace & Lifelines
        let bt = snap_a
            .backtrace(leaks_a[0].node_id, 8, false)
            .expect("backtrace leaked shell");
        assert!(bt.lifeline_dominators.len() >= 3);
        let dot_bt = export_backtrace_dot(&bt);
        assert!(dot_bt.contains("digraph Backtrace"));

        // Verify ignorebackref isolates/drops the leaked shell from BOTH dominator AND `leaked_shells()` / `advise()`!
        let pre_score = snap_a.advise(None).health_score;
        let mut isolated =
            AnalyzedSnapshot::from_bytes("iso.snap", build_synthetic_unity_snapshot(false)).unwrap();
        isolated.add_ignored_backref(IgnoredBackref::FieldPattern {
            type_contains: "BattleManager".to_string(),
            field_name: "m_LeakedEnemy".to_string(),
        });
        let post_ignore_nid = leaks_a[0].node_id;
        assert!(isolated.dominator.idom[post_ignore_nid].is_none());
        assert!(isolated.leaked_shells().is_empty());
        assert!(isolated.advise(None).health_score > pre_score);

        // Verify `inspect_managed_object` decodes Array elements (`EnemyController[]` at 0x1000_0600)
        let arr_m_idx = *snap_a.graph.address_to_managed.get(&0x1000_0600).unwrap();
        let arr_details = snap_a.inspect_managed_object(arr_m_idx).unwrap();
        assert_eq!(arr_details.array_length, Some(1));
        assert_eq!(arr_details.fields.len(), 1);
        assert_eq!(arr_details.fields[0].name, "[0]");
        assert!(arr_details.fields[0].value.contains("Boss_DragonKnight"));

        // Verify Snapshot B has Potential Duplicate Texture2D ("UI_HeroAtlas")
        let dups_b = snap_b.potential_duplicates();
        assert_eq!(dups_b.len(), 1);
        assert_eq!(dups_b[0].object_name, "UI_HeroAtlas");
        assert_eq!(dups_b[0].wasted_bytes, 4 * 1024 * 1024);

        // Verify Diff A vs B
        let diff = compare_snapshots(&snap_a, &snap_b);
        assert!(diff.same_session);
        assert!(diff.delta_committed > 0);
        assert_eq!(diff.new_native_objects.len(), 1);

        // Verify Dominator DOT & HTML Treemap exports
        let dom_dot = export_dominator_dot(&snap_b, snap_b.graph.virtual_root_id, 4, 0);
        assert!(dom_dot.contains("digraph DominatorTree"));
        let html = export_treemap_html(&snap_b, 4);
        assert!(html.contains("StarArenaRPG"));
    }

    #[test]
    fn object_memory_v3_roundtrip_and_advisor() {
        use crate::object_memory::{
            build_synthetic_object_memory_snapshot, diff_object_memory, export_object_memory_html,
            ObjectMemorySnapshot,
        };

        let bytes_a = build_synthetic_object_memory_snapshot(false);
        let bytes_b = build_synthetic_object_memory_snapshot(true);

        let omem_a = ObjectMemorySnapshot::from_bytes("a.omem", &bytes_a).expect("parse v3 a");
        let reencoded = omem_a.to_bytes().expect("re-encode v3");
        let omem_a2 =
            ObjectMemorySnapshot::from_bytes("a2.omem", &reencoded).expect("roundtrip v3");
        assert_eq!(omem_a.entries.len(), omem_a2.entries.len());

        let rep = omem_a2.analyze();
        assert_eq!(rep.unity_objects_count, 4);
        assert_eq!(rep.duplicate_clusters.len(), 1);
        assert_eq!(rep.duplicate_clusters[0].name, "UI_MainAtlas_2048");
        assert_eq!(rep.duplicate_clusters[0].wasted_bytes, 16 * 1024 * 1024);

        // Verify Referenced-By chain: GCHandle(4) -> HomeForm(3) -> UI_MainAtlas_2048(0)
        let chains = omem_a2.find_retention_paths(0, 5, 3);
        assert_eq!(chains, vec![vec![4, 3, 0]]);
        assert!(!rep.recommendations.is_empty());

        let omem_b = ObjectMemorySnapshot::from_bytes("b.omem", &bytes_b).expect("parse v3 b");
        let diff = diff_object_memory(&omem_a2, &omem_b);
        assert_eq!(diff.delta_unity_objects, 6 * 1024 * 1024);
        assert_eq!(diff.new_objects.len(), 1);
        assert_eq!(diff.new_objects[0].name, "BattleWave_ProceduralMesh");

        let html = export_object_memory_html(&omem_b, Some(&diff));
        assert!(html.contains("UI_MainAtlas_2048"));
        assert!(html.contains("BattleWave_ProceduralMesh"));
    }

    #[test]
    fn pd3u_cpu_profiler_parser_and_bottleneck_advisor() {
        use crate::profiler::{
            build_synthetic_pd3u_stream, export_cpu_profile_html, CpuProfileSession,
        };

        let raw = build_synthetic_pd3u_stream(6);
        let session = CpuProfileSession::from_bytes("test.raw", &raw).expect("parse PD3U stream");
        assert_eq!(session.frames.len(), 6);
        assert_eq!(session.header.platform_name, "IPhonePlayer");
        assert_eq!(session.header.unity_version.as_deref(), Some("6000.4.8f1"));

        let rep = session.analyze(15);
        assert_eq!(rep.frame_count, 6);
        // Spike frame is frame index 100 + 3 = 103 (~28.3 ms vs normal ~16.6 ms)
        assert_eq!(rep.max_frame_index, 103);
        assert!(rep.max_frame_ms > 27.0);
        assert!(rep.p50_frame_ms > 15.0 && rep.p50_frame_ms < 18.0);
        // Main thread busy excludes WaitForTargetFPS!
        assert!(rep.avg_main_thread_busy_ms > 6.0 && rep.avg_main_thread_busy_ms < 12.0);
        assert!(rep.avg_main_thread_wait_ms > 7.0);
        // GC.Alloc attributed directly to `Update.ScriptRunBehaviourUpdate`!
        assert_eq!(rep.total_gc_alloc_bytes, 5 * 4096 + 32_768);
        assert_eq!(
            rep.gc_alloc_hotspots[0].marker_name,
            "Update.ScriptRunBehaviourUpdate"
        );
        assert!(!rep.main_thread_call_tree.is_empty());
        assert!(!rep.recommendations.is_empty());

        let html = export_cpu_profile_html(&session, 15);
        assert!(html.contains("TMP_Text.GenerateTextMesh"));
        assert!(html.contains("Update.ScriptRunBehaviourUpdate"));
    }

    #[test]
    fn object_memory_v3_hybrid_6000_6_and_big_endian_layouts() {
        use crate::object_memory::{
            ObjectEntryKind, ObjectMemorySnapshot, OBJECT_MEMORY_FOOTER_MAGIC,
            OBJECT_MEMORY_VERSION_V3,
        };
        use byteorder::{BigEndian, LittleEndian, WriteBytesExt};

        let push_cstr = |buf: &mut Vec<u8>, s: &str| {
            let b = s.as_bytes();
            let padded = ((b.len() / 4) + 1) * 4;
            buf.extend_from_slice(b);
            buf.resize(buf.len() + (padded - b.len()), 0);
        };

        // 1. Exact Unity `6000.6.5f1` `TakeMemorySnapshot` Hybrid wire layout:
        // Group 1 uses 6-int (64-bit EntityId), while Groups 2..4 use 5-int (`0`, `size_lo`, `size_hi`, `count`, `10`)
        // and put `"System.ExecutableAndDlls"` / `"ManagedHeap.*"` in `class_name` with empty `name`!
        let mut hyb = Vec::new();
        hyb.write_u32::<LittleEndian>(1).unwrap();
        hyb.write_u32::<LittleEndian>(OBJECT_MEMORY_VERSION_V3)
            .unwrap();
        hyb.write_u32::<LittleEndian>(1).unwrap(); // 1 ref edge: GCRoot(#1) -> Texture2D(#0)
        hyb.write_i32::<LittleEndian>(0).unwrap();
        hyb.write_u32::<LittleEndian>(5).unwrap(); // 5 entries total

        // Entry #0: Group 1 UnityObject (`6` ints, 64-bit EntityId = `0x0000_0002_0000_1234`)
        let eid: u64 = 0x0000_0002_0000_1234;
        hyb.write_u32::<LittleEndian>(eid as u32).unwrap();
        hyb.write_u32::<LittleEndian>((eid >> 32) as u32).unwrap();
        hyb.write_u64::<LittleEndian>(8 * 1024 * 1024).unwrap();
        hyb.write_i32::<LittleEndian>(0).unwrap();
        hyb.write_i32::<LittleEndian>(9).unwrap(); // AssetReferenced
        push_cstr(&mut hyb, "HeroTex"); // len 7 -> 8 bytes
        push_cstr(&mut hyb, "Texture2D");

        // Entry #1: Group 2 GC Root (`5` ints!)
        hyb.write_i32::<LittleEndian>(0).unwrap();
        hyb.write_u64::<LittleEndian>(0).unwrap();
        hyb.write_i32::<LittleEndian>(1).unwrap(); // count = 1 -> refs[0] = 0
        hyb.write_i32::<LittleEndian>(10).unwrap();
        push_cstr(&mut hyb, "Static.s_Hero");
        push_cstr(&mut hyb, ""); // len 0 -> 4 bytes

        // Entries #2..#4: Group 4 RuntimeSummary (`5` ints, `name = ""`, `class_name = key`)
        for (key, sz) in [
            ("System.ExecutableAndDlls", 30 * 1024 * 1024u64),
            ("ManagedHeap.UsedSize", 14 * 1024 * 1024u64),
            ("ManagedHeap.ReservedUnusedSize", 6 * 1024 * 1024u64),
        ] {
            hyb.write_i32::<LittleEndian>(0).unwrap();
            hyb.write_u64::<LittleEndian>(sz).unwrap();
            hyb.write_i32::<LittleEndian>(0).unwrap();
            hyb.write_i32::<LittleEndian>(10).unwrap();
            push_cstr(&mut hyb, "");
            push_cstr(&mut hyb, key);
        }
        hyb.write_u32::<LittleEndian>(OBJECT_MEMORY_FOOTER_MAGIC)
            .unwrap();

        let snap_hyb =
            ObjectMemorySnapshot::from_bytes("hybrid6000_6.omem", &hyb).expect("parse hybrid 6000.6");
        assert_eq!(snap_hyb.entries.len(), 5);
        assert_eq!(snap_hyb.entries[0].instance_id, eid as i64);
        assert_eq!(snap_hyb.entries[1].kind, ObjectEntryKind::GcRootReference);
        assert_eq!(snap_hyb.incoming_refs[0], vec![1]);
        let rep = snap_hyb.analyze();
        assert_eq!(rep.executable_and_dlls_bytes, 30 * 1024 * 1024);
        assert_eq!(rep.managed_heap_used_bytes, 14 * 1024 * 1024);
        assert_eq!(rep.managed_heap_reserved_unused_bytes, 6 * 1024 * 1024);

        // 2. Big-Endian (`endian_flag = 0`) Classic 32-bit `5-int` layout with boundary C-string lengths (0, 3, 4, 8)
        let mut be = Vec::new();
        be.write_u32::<BigEndian>(0).unwrap(); // is_little_endian = 0
        be.write_u32::<BigEndian>(OBJECT_MEMORY_VERSION_V3).unwrap();
        be.write_u32::<BigEndian>(0).unwrap(); // 0 refs
        be.write_u32::<BigEndian>(2).unwrap(); // 2 entries
        // Entry 0: 3-char & 4-char strings
        be.write_i32::<BigEndian>(-42).unwrap();
        be.write_i64::<BigEndian>(0x0000_0001_0000_0000).unwrap(); // 4 GiB in BE i64!
        be.write_i32::<BigEndian>(0).unwrap();
        be.write_i32::<BigEndian>(0).unwrap();
        push_cstr(&mut be, "ABC"); // len 3 -> 4B
        push_cstr(&mut be, "Mesh"); // len 4 -> 8B
        // Entry 1: 8-char & 0-char strings
        be.write_i32::<BigEndian>(0).unwrap();
        be.write_i64::<BigEndian>(0).unwrap();
        be.write_i32::<BigEndian>(0).unwrap();
        be.write_i32::<BigEndian>(10).unwrap();
        push_cstr(&mut be, "12345678"); // len 8 -> 12B
        push_cstr(&mut be, ""); // len 0 -> 4B
        be.write_u32::<BigEndian>(OBJECT_MEMORY_FOOTER_MAGIC)
            .unwrap();

        let snap_be = ObjectMemorySnapshot::from_bytes("be.omem", &be).expect("parse BE v3");
        assert!(!snap_be.is_little_endian);
        assert_eq!(snap_be.entries[0].instance_id, -42);
        assert_eq!(snap_be.entries[0].memory_size, 0x0000_0001_0000_0000);
        assert_eq!(snap_be.entries[0].name, "ABC");
        assert_eq!(snap_be.entries[0].class_name, "Mesh");
        assert_eq!(snap_be.entries[1].name, "12345678");
    }

    #[test]
    fn pd3u_opcode_0x2b_end_sample_and_0x2c_gc_alloc_exact() {
        use crate::profiler::{
            CpuProfileSession, PD3U_BLOCK_FOOTER_SIG, PD3U_BLOCK_HEADER_SIG, PD3U_MAGIC_LE,
            PD3U_SESSION_THREAD_ID,
        };
        use byteorder::{LittleEndian, WriteBytesExt};

        let main_tid = 1u64;
        let mut raw = Vec::new();
        raw.write_u32::<LittleEndian>(PD3U_MAGIC_LE).unwrap();
        raw.push(1);
        raw.push(0);
        raw.write_u16::<LittleEndian>(8).unwrap();
        raw.write_u32::<LittleEndian>(0x2026_0108).unwrap();
        raw.write_u64::<LittleEndian>(1000).unwrap();
        raw.write_u64::<LittleEndian>(1).unwrap(); // 1 tick = 1 us = 1000 ns
        raw.write_u64::<LittleEndian>(main_tid).unwrap();
        for v in [6000u32, 6, 5, 1, 0] {
            raw.write_u32::<LittleEndian>(v).unwrap();
        }

        let push_block = |dst: &mut Vec<u8>, tid: u64, payload: &[u8]| {
            dst.write_u32::<LittleEndian>(PD3U_BLOCK_HEADER_SIG).unwrap();
            dst.write_u32::<LittleEndian>(0).unwrap();
            dst.write_u64::<LittleEndian>(tid).unwrap();
            dst.write_u32::<LittleEndian>(payload.len() as u32).unwrap();
            dst.extend_from_slice(payload);
            dst.write_u32::<LittleEndian>(payload.len() as u32).unwrap();
            dst.write_u32::<LittleEndian>(PD3U_BLOCK_FOOTER_SIG).unwrap();
        };
        let push_str = |b: &mut Vec<u8>, s: &str| {
            b.write_u32::<LittleEndian>(s.len() as u32).unwrap();
            b.extend_from_slice(s.as_bytes());
        };

        let mut sess = Vec::new();
        for (mid, mname) in [(1u32, "Update.ScriptRunBehaviourUpdate"), (2u32, "GC.Alloc")] {
            sess.write_u16::<LittleEndian>(0x0001).unwrap();
            sess.write_u32::<LittleEndian>(mid).unwrap();
            sess.write_u16::<LittleEndian>(0).unwrap();
            sess.write_u16::<LittleEndian>(0).unwrap();
            push_str(&mut sess, mname);
            sess.push(0);
        }
        // Frame 50 start & end in session
        sess.write_u16::<LittleEndian>(0x0000).unwrap();
        sess.write_u32::<LittleEndian>(1).unwrap();
        sess.write_u64::<LittleEndian>(1_000).unwrap();
        sess.write_u32::<LittleEndian>(50).unwrap();
        sess.write_u16::<LittleEndian>(0x0000).unwrap();
        sess.write_u32::<LittleEndian>(0).unwrap();
        sess.write_u64::<LittleEndian>(6_000).unwrap();
        sess.write_u32::<LittleEndian>(50).unwrap();
        push_block(&mut raw, PD3U_SESSION_THREAD_ID, &sess);

        let mut mt = Vec::new();
        mt.write_u16::<LittleEndian>(0x0022).unwrap();
        mt.write_u32::<LittleEndian>(50).unwrap();
        mt.write_u64::<LittleEndian>(1_000).unwrap();

        // Begin `Update` via `0x0024` at t=1100
        mt.write_u16::<LittleEndian>(0x0024).unwrap();
        mt.push(0);
        mt.write_u32::<LittleEndian>(1).unwrap();
        mt.write_u64::<LittleEndian>(1_100).unwrap();

        // Point `GC.Alloc` via `0x002C` (`SingleSample` + 1 metadata `u32 = 2048`) at t=1500
        mt.write_u16::<LittleEndian>(0x002C).unwrap();
        mt.push(0);
        mt.write_u32::<LittleEndian>(2).unwrap();
        mt.write_u64::<LittleEndian>(1_500).unwrap();
        mt.push(1);
        mt.push(3); // tag 3 = u32
        mt.write_u32::<LittleEndian>(2048).unwrap();

        // Interval `GC.Alloc` via `0x002A` (`BeginSample` + 1 metadata `u32 = 1024`) + `0x0025`
        mt.write_u16::<LittleEndian>(0x002A).unwrap();
        mt.push(0);
        mt.write_u32::<LittleEndian>(2).unwrap();
        mt.write_u64::<LittleEndian>(2_000).unwrap();
        mt.push(1);
        mt.push(3);
        mt.write_u32::<LittleEndian>(1024).unwrap();
        mt.write_u16::<LittleEndian>(0x0025).unwrap();
        mt.push(0);
        mt.write_u32::<LittleEndian>(2).unwrap();
        mt.write_u64::<LittleEndian>(2_010).unwrap();

        // End `Update` via `0x002B` (`EndSampleWithMetadata` + 1 metadata `tag 13 EntityId = 778899`) at t=5100
        mt.write_u16::<LittleEndian>(0x002B).unwrap();
        mt.push(0);
        mt.write_u32::<LittleEndian>(1).unwrap();
        mt.write_u64::<LittleEndian>(5_100).unwrap();
        mt.push(1);
        mt.push(13); // tag 13 = i64 EntityId
        mt.write_i64::<LittleEndian>(778_899).unwrap();
        push_block(&mut raw, main_tid, &mt);

        let parsed = CpuProfileSession::from_bytes("op2b.raw", &raw).expect("parse 0x2B/0x2C");
        assert_eq!(parsed.frames.len(), 1);
        let tslice = &parsed.frames[0].threads[&main_tid];
        // Completed samples: Point GC.Alloc, Interval GC.Alloc, and popped Update (depth 0, 4.0ms, eid 778899)!
        let upd = tslice.samples.iter().find(|s| s.marker_id == 1).expect("Update closed by 0x2B");
        assert_eq!(upd.depth, 0);
        assert_eq!(upd.duration_ns, 4_000_000);
        assert_eq!(upd.instance_id, Some(778_899));

        let rep = parsed.analyze(10);
        assert_eq!(rep.total_gc_alloc_bytes, 3072);
        assert_eq!(rep.gc_alloc_hotspots.len(), 1);
        assert_eq!(rep.gc_alloc_hotspots[0].total_bytes, 3072);
        assert_eq!(
            rep.gc_alloc_hotspots[0].marker_name,
            "Update.ScriptRunBehaviourUpdate -> GC.Alloc"
        );
    }

    #[test]
    fn snap_v19_none_type_sentinel_preserves_reference_indices() {
        use unity_snap_format::entries::EntryType;
        use unity_snap_format::types::{format_version, CaptureFlags, VirtualMachineInformation};
        use unity_snap_format::writer::SnapshotWriter;

        let mut w = SnapshotWriter::new(65536);
        w.set_single_u32(
            EntryType::Metadata_Version,
            format_version::MANAGED_OBJECTS_AND_REFERENCES,
        );
        w.set_single_u32(
            EntryType::Metadata_CaptureFlags,
            CaptureFlags::MANAGED_OBJECTS.bits(),
        );
        w.set_single_bytes(
            EntryType::Metadata_VirtualMachineInformation,
            VirtualMachineInformation::il2cpp_64().to_le_bytes(),
        );
        w.set_utf8_array(
            EntryType::TypeDescriptions_Name,
            &["Game.RootHolder".to_string(), "Game.LeafPayload".to_string()],
        );
        w.set_utf8_array(
            EntryType::TypeDescriptions_Assembly,
            &["Assembly-CSharp".to_string(), "Assembly-CSharp".to_string()],
        );
        w.set_i32_array(EntryType::TypeDescriptions_Flags, &[0, 0]);
        w.set_i32_array(EntryType::TypeDescriptions_BaseOrElementTypeIndex, &[-1, -1]);
        w.set_u64_array(EntryType::TypeDescriptions_TypeInfoAddress, &[0x100, 0x200]);
        w.set_i32_array(EntryType::TypeDescriptions_Size, &[32, 4096]);
        w.set_dynamic_bytes_array(EntryType::TypeDescriptions_FieldIndices, vec![vec![], vec![]]);
        w.set_dynamic_bytes_array(
            EntryType::TypeDescriptions_StaticFieldBytes,
            vec![vec![], vec![]],
        );

        // Slot #1 has `u16::MAX` (`None`) type sentinel — slot #2 (`0x3000`, `LeafPayload`) MUST remain at index 2!
        w.set_u64_array(EntryType::ManagedObjects_Address, &[0x1000, 0x2000, 0x3000]);
        w.set_u16_array(EntryType::ManagedObjects_TypeIndex, &[0, u16::MAX, 1]);
        w.set_u16_array(EntryType::ManagedReferences_FromObjectIndex, &[0]);
        w.set_u16_array(EntryType::ManagedReferences_ToObjectIndex, &[2]);
        w.set_u16_array(EntryType::ManagedRoots_ObjectIndex, &[0]);
        w.set_u32_array(EntryType::ManagedRoots_RootType, &[1]);
        w.set_u64_array(EntryType::ManagedRoots_Address, &[0x9000]);

        let snap = AnalyzedSnapshot::from_bytes("v19_sentinel.snap", w.finish())
            .expect("parse v19 sentinel snap");
        assert_eq!(snap.graph.managed_objects.len(), 2);
        let root_nid = snap.resolve_node("0x1000").expect("root obj 0x1000");
        let leaf_nid = snap.resolve_node("0x3000").expect("leaf obj 0x3000");
        assert_eq!(snap.dominator.idom[leaf_nid], Some(root_nid));
        assert_eq!(snap.dominator.retained_sizes[root_nid], 32 + 4096);
    }

    #[test]
    fn real_captured_files_end_to_end() {
        use crate::export::export_diagnosis_report_html;
        use crate::object_memory::{export_object_memory_html, ObjectMemorySnapshot};
        use crate::profiler::{export_cpu_profile_html, CpuProfileSession};
        use std::path::PathBuf;

        let captures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../captures");
        if !captures_dir.exists() {
            return;
        }

        let mut tested_snap = 0usize;
        let mut tested_omem = 0usize;
        let mut tested_raw = 0usize;

        for entry in std::fs::read_dir(&captures_dir).expect("read captures/").flatten() {
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            match ext {
                "snap" => {
                    let snap = AnalyzedSnapshot::open(&path)
                        .unwrap_or_else(|e| panic!("Failed to parse real .snap {}: {e}", path.display()));
                    let sum = snap.summary();
                    assert!(!sum.product_name.is_empty());
                    assert!(sum.total_committed > 0);
                    assert!(!snap.raw.native_objects.is_empty() || !snap.graph.managed_objects.is_empty());
                    let uobjs = snap.unity_objects();
                    assert!(!uobjs.is_empty() || snap.raw.native_objects.is_empty());
                    let adv = snap.advise(None);
                    assert!(adv.health_score <= 100);
                    let html = export_diagnosis_report_html(&snap, None, 4);
                    assert!(html.contains(&sum.product_name));
                    tested_snap += 1;
                }
                "omem" => {
                    let omem = ObjectMemorySnapshot::load_file(&path)
                        .unwrap_or_else(|e| panic!("Failed to parse real .omem {}: {e}", path.display()));
                    assert!(!omem.entries.is_empty());
                    assert!(!omem.referenced_indices.is_empty());
                    let rep = omem.analyze();
                    assert!(rep.total_tracked_bytes > 0);
                    assert!(!rep.class_groups.is_empty());
                    let html = export_object_memory_html(&omem, None);
                    assert!(html.contains("ObjectMemory"));
                    tested_omem += 1;
                }
                "raw" => {
                    let prof = CpuProfileSession::load_file(&path)
                        .unwrap_or_else(|e| panic!("Failed to parse real .raw {}: {e}", path.display()));
                    assert!(!prof.frames.is_empty());
                    assert!(!prof.markers.is_empty());
                    assert!(
                        prof.threads.values().any(|t| t.name == "Main Thread"),
                        "Expected Main Thread in real .raw {}",
                        path.display()
                    );
                    let rep = prof.analyze(20);
                    assert!(rep.frame_count > 0);
                    assert!(rep.avg_frame_ms > 0.0);
                    let html = export_cpu_profile_html(&prof, 20);
                    assert!(html.contains(&prof.header.platform_name));
                    tested_raw += 1;
                }
                _ => {}
            }
        }

        assert!(
            tested_snap >= 1 && tested_omem >= 1 && tested_raw >= 1,
            "Expected real captured .snap ({tested_snap}), .omem ({tested_omem}), and .raw ({tested_raw}) files in captures/"
        );
        eprintln!(
            "Verified real captured fixtures in captures/: {} .snap, {} .omem, {} .raw",
            tested_snap, tested_omem, tested_raw
        );
    }

    #[test]
    fn phase1_to_3_deep_compare_and_two_tier_store_on_real_and_synthetic() {
        use crate::cpu_analysis::{
            analyze_cpu_deep, build_sandwich_view, build_timeline_swimlanes, CpuQueryFilter,
        };
        use crate::multi_compare::{
            build_snap_diff_treemap, compare_cpu_sessions, detect_scene_unload_leaks_omem,
            detect_scene_unload_leaks_snap,
        };
        use crate::object_memory::{build_synthetic_object_memory_snapshot, ObjectMemorySnapshot};
        use crate::profiler::{build_synthetic_pd3u_stream, CpuProfileSession};
        use crate::snap_deep::{
            audit_memory_waste, build_object_memory_deep_report, build_virtual_memory_map,
            compute_merged_backtraces, execute_snap_query, inspect_object_memory_entry,
        };
        use crate::store::{
            compute_historical_trends, evaluate_budget_gate, IngestMetaInput, PerformanceBudget,
            SessionFilter, UmpRepository,
        };
        use std::path::PathBuf;
        use unity_snap_format::build_synthetic_unity_snapshot;

        // 1. Test against real iPhone captures if `captures/` is present
        let captures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../captures");
        if captures_dir.join("iphone_live.raw").exists() {
            let prof = CpuProfileSession::load_file(captures_dir.join("iphone_live.raw")).unwrap();
            let mut flt = CpuQueryFilter::default();
            flt.frame_start = Some(5);
            flt.frame_end = Some(45);
            let deep = analyze_cpu_deep(&prof, &flt);
            assert!(deep.distribution.q1_ms <= deep.distribution.median_ms);
            assert!(deep.distribution.median_ms <= deep.distribution.q3_ms);
            assert!(deep.distribution.low_1pct_fps <= deep.distribution.avg_fps + 0.1);
            let hist_sum: usize = deep.distribution.histogram.iter().map(|b| b.count).sum();
            assert_eq!(hist_sum, deep.distribution.frame_count);
            assert!(!deep.inverted_hierarchy.is_empty());

            let sw = build_sandwich_view(&prof, &CpuQueryFilter::default(), "Canvas.RenderOverlays");
            assert!(sw.calls > 0);
            let lanes = build_timeline_swimlanes(&prof, None, None, 6);
            assert!(!lanes.lanes.is_empty());

            // Same-file frame-range compare
            let mut fb = CpuQueryFilter::default();
            fb.frame_start = Some(46);
            fb.frame_end = Some(85);
            let cmp = compare_cpu_sessions(&prof, &flt, &prof, &fb, false);
            assert_eq!(cmp.overlaid_histogram.len(), 14);
        }

        if captures_dir.join("iphone_live.omem").exists() {
            let omem = ObjectMemorySnapshot::load_file(captures_dir.join("iphone_live.omem")).unwrap();
            let deep = build_object_memory_deep_report(&omem, 20);
            assert_eq!(deep.canonical_roots.len(), 5);
            assert!(deep.orphan_native_assets_count > 0);
            assert!(deep.serialized_files_count > 0);
            let insp = inspect_object_memory_entry(&omem, "SimHei").unwrap();
            assert!(!insp.root_retention_chains.is_empty());
        }

        if captures_dir.join("iphone_live.snap").exists() {
            let snap = AnalyzedSnapshot::open(captures_dir.join("iphone_live.snap")).unwrap();
            let qrep = execute_snap_query(&snap, "type:Texture2D size:>1MB limit:50");
            assert!(qrep.total_matched > 0);
            let merged = compute_merged_backtraces(&snap, "Texture2D", 6);
            assert!(merged.matched_targets > 0);
            let waste = audit_memory_waste(&snap, 15);
            assert!(waste.total_wasted_bytes > 0);
            let mm = build_virtual_memory_map(&snap);
            assert!(mm.total_reserved_bytes > 0);
            assert!(!mm.blocks.is_empty());

            if captures_dir.join("chentang_guard.snap").exists() {
                let base = AnalyzedSnapshot::open(captures_dir.join("chentang_guard.snap")).unwrap();
                let dtm = build_snap_diff_treemap(&base, &snap, false);
                assert!(!dtm.children.is_empty());
                assert_eq!(dtm.name, "chentang_guard.snap -> iphone_live.snap");
                let mut seen_names = std::collections::HashSet::new();
                for ch in &dtm.children {
                    assert!(
                        seen_names.insert(ch.name.clone()),
                        "duplicate DiffTreemapNode child name: {}",
                        ch.name
                    );
                }

                // Self-compare must serialize `"children": []` cleanly without omitting the array
                let self_dtm = build_snap_diff_treemap(&base, &base, false);
                assert!(self_dtm.children.is_empty());
                let self_json = serde_json::to_value(&self_dtm).unwrap();
                assert!(self_json.get("children").and_then(|v| v.as_array()).is_some());
            }
        }

        // 2. Test A -> B -> A' 3-point leak check + Two-Tier Store + Prune + Trends + Budget Gate
        let bytes_a = build_synthetic_unity_snapshot(false);
        let bytes_b = build_synthetic_unity_snapshot(true);
        let sa = AnalyzedSnapshot::from_bytes("Lobby_A.snap", bytes_a.clone()).unwrap();
        let sb = AnalyzedSnapshot::from_bytes("Battle_B.snap", bytes_b.clone()).unwrap();
        let sap = AnalyzedSnapshot::from_bytes("Lobby_Return_Ap.snap", bytes_b.clone()).unwrap();
        let leak_snap = detect_scene_unload_leaks_snap(&sa, &sb, &sap, 20);
        assert!(leak_snap.persistent_leaked_objects_count > 0 || !leak_snap.residual_type_groups.is_empty());

        let oa_bytes = build_synthetic_object_memory_snapshot(false);
        let ob_bytes = build_synthetic_object_memory_snapshot(true);
        let oa = ObjectMemorySnapshot::from_bytes("A.omem", &oa_bytes).unwrap();
        let ob = ObjectMemorySnapshot::from_bytes("B.omem", &ob_bytes).unwrap();
        let oap = ObjectMemorySnapshot::from_bytes("Ap.omem", &ob_bytes).unwrap();
        let leak_omem = detect_scene_unload_leaks_omem(&oa, &ob, &oap, 20);
        assert!(leak_omem.persistent_leaked_objects_count > 0);

        let raw_bytes = build_synthetic_pd3u_stream(30);
        let tmp_repo_dir = std::env::temp_dir().join(format!("ump_repo_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_repo_dir);
        let repo = UmpRepository::open_or_init(&tmp_repo_dir).unwrap();

        // Ingest Baseline v1.0 (pinned) + Regressed v1.1 (unpinned, then pruned!)
        let (s1, sum1) = repo
            .ingest_bytes(
                "v1.snap",
                &bytes_a,
                &IngestMetaInput {
                    session_id: Some("build_01".to_string()),
                    project: Some("StarArena".to_string()),
                    app_version: Some("1.0.0".to_string()),
                    git_commit: Some("1111111".to_string()),
                    pinned_baseline: true,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let _ = repo
            .ingest_bytes(
                "v1.raw",
                &raw_bytes,
                &IngestMetaInput {
                    session_id: Some("build_01".to_string()),
                    ..Default::default()
                },
                None,
            )
            .unwrap();

        let (s2, sum2) = repo
            .ingest_bytes(
                "v2.snap",
                &bytes_b,
                &IngestMetaInput {
                    session_id: Some("build_02".to_string()),
                    project: Some("StarArena".to_string()),
                    app_version: Some("1.1.0".to_string()),
                    git_commit: Some("2222222".to_string()),
                    pinned_baseline: false,
                    ..Default::default()
                },
                None,
            )
            .unwrap();

        assert_eq!(s1.session_id, "build_01");
        assert_eq!(s2.session_id, "build_02");

        // Prune with keep_days = 0 -> unpinned `build_02` raw blob is pruned, while `build_01` (pinned) stays,
        // AND Tier-1 historical trends STILL work across both builds!
        let pr = repo.prune_old_blobs(0, false).unwrap();
        assert_eq!(pr.pruned_blobs_count, 1);

        let trends = compute_historical_trends(&repo, &SessionFilter::default(), 10).unwrap();
        assert_eq!(trends.points.len(), 2);

        let (_, other) = repo.ingest_bytes("same.snap", &bytes_a, &IngestMetaInput {
            session_id: Some("another_build".into()),
            project: Some("Other".into()),
            ..Default::default()
        }, None).unwrap();
        assert_ne!(sum1.artifact_id, other.artifact_id);
        assert_eq!(repo.load_summary(&sum1.artifact_id).unwrap().project, "StarArena");
        assert_eq!(repo.load_summary(&other.artifact_id).unwrap().project, "Other");

        let mut strict_budget = PerformanceBudget::default_recommended();
        strict_budget.max_leaked_shells = Some(0);
        assert!(!evaluate_budget_gate(&[], &[], &strict_budget, "empty", None).passed);
        let gate_fail = evaluate_budget_gate(&[sum2], &[sum1], &strict_budget, "build_02", Some("build_01"));
        assert!(!gate_fail.passed);
        assert!(gate_fail.to_markdown().contains("FAILED"));

        let _ = std::fs::remove_dir_all(&tmp_repo_dir);
    }
}
