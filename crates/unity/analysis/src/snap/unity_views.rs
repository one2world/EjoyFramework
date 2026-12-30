use crate::backtrace::{path_from_parents, root_parents};
use crate::crawler::{EdgeKind, NodeKind, ObjectGraph};
use crate::dominator::{DominatorTree, IgnoredBackref};
use crate::snapshot::{MemorySectionKind, RawSnapshotData};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use unity_snap_format::{CaptureFlags, SystemMemoryType};

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum IssueSeverity {
    Info,
    Warning,
    High,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotIssue {
    pub severity: IssueSeverity,
    pub title: String,
    pub details: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryCategoryRow {
    pub category: String,
    pub committed_bytes: u64,
    pub resident_bytes: u64,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SummaryReport {
    pub product_name: String,
    pub unity_version: String,
    pub platform: String,
    pub scripting_backend: String,
    pub format_version: u32,
    pub description: String,
    pub total_committed: u64,
    pub total_resident: u64,
    pub categories: Vec<MemoryCategoryRow>,
    pub managed_heap_used: u64,
    pub managed_heap_reserved: u64,
    pub managed_objects_count: usize,
    pub native_objects_count: usize,
    pub leaked_shells_count: usize,
    pub leaked_shells_retained_bytes: u64,
    pub duplicate_groups_count: usize,
    pub duplicate_wasted_bytes: u64,
    pub issues: Vec<SnapshotIssue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnityObjectItem {
    pub name: String,
    pub instance_id: i64,
    pub native_type: String,
    pub managed_type: Option<String>,
    pub native_size: u64,
    pub managed_size: u64,
    pub total_size: u64,
    pub address: u64,
    pub metadata_summary: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnityObjectTypeGroup {
    pub type_name: String,
    pub count: usize,
    pub native_size: u64,
    pub managed_size: u64,
    pub total_size: u64,
    pub items: Vec<UnityObjectItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LeakedShellEntry {
    pub managed_index: usize,
    pub node_id: usize,
    pub address: u64,
    pub managed_type: String,
    pub shallow_size: u64,
    pub retained_size: u64,
    pub shortest_retaining_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PotentialDuplicateGroup {
    pub native_type: String,
    pub object_name: String,
    pub each_size: u64,
    pub count: usize,
    pub wasted_bytes: u64,
    pub instance_ids: Vec<i64>,
}

/// Loaded assets whose ONLY effective referrer is the AssetBundle they were loaded from
/// (no Material / Font / Sprite / script / scene object references them at capture time).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BundleOnlyAssetGroup {
    pub bundle_node_id: usize,
    pub bundle_name: String,
    pub asset_count: usize,
    pub total_bytes: u64,
    pub readable_count: usize,
    /// `(native_type, object_name, count, total_bytes)` sorted by bytes desc
    pub name_histogram: Vec<(String, String, usize, u64)>,
    pub sample_node_ids: Vec<usize>,
    pub instance_ids: Vec<i64>,
}

/// Effective incoming referrers of a graph node: ignores synthetic `<root>` attachments and
/// managed wrapper shells that nothing else references (a bare `m_CachedPtr` shell is not a user).
pub fn effective_referrers(graph: &ObjectGraph, nid: usize) -> FxHashSet<usize> {
    let mut out = FxHashSet::default();
    let Some(node) = graph.nodes.get(nid) else {
        return out;
    };
    for re in &node.incoming {
        if re.source == nid {
            continue;
        }
        match re.kind {
            EdgeKind::Root => {}
            EdgeKind::ManagedToNativeShell => {
                let w = re.source;
                let wrapper_used = graph.nodes[w].incoming.iter().any(|e| {
                    e.source != nid && !matches!(e.kind, EdgeKind::NativeToManagedShell)
                });
                if wrapper_used {
                    out.insert(w);
                }
            }
            _ => {
                out.insert(re.source);
            }
        }
    }
    out
}

fn native_type_of_node<'a>(raw: &'a RawSnapshotData, graph: &ObjectGraph, nid: usize) -> Option<&'a str> {
    match graph.nodes.get(nid)?.kind {
        NodeKind::NativeObject { native_index } => raw
            .native_objects
            .get(native_index)
            .and_then(|n| raw.native_types.get(n.native_type_index))
            .map(|t| t.name.as_str()),
        _ => None,
    }
}

/// Engine-generated per-owner objects that legitimately share one generic name (each legacy
/// dynamic `Font` owns its own `"Font Texture"`), so equal name+size never implies duplication.
fn is_per_owner_generic_name(native_type: &str, name: &str) -> bool {
    native_type == "Texture2D" && name == "Font Texture"
}

/// Graph-aware duplicate detection. Returns `(confirmed_duplicates, excluded_same_name_groups)`.
/// A same-name/same-size group is NOT a duplicate load when every member is held only by the
/// same single AssetBundle: one bundle never contains the same asset twice, so these are distinct
/// sub-assets that merely share a name (e.g. TMP multi-atlas pages `Atlas 1..N`).
pub fn find_potential_duplicates_in_graph(
    raw: &RawSnapshotData,
    graph: &ObjectGraph,
) -> (Vec<PotentialDuplicateGroup>, Vec<PotentialDuplicateGroup>) {
    let mut iid_to_native: FxHashMap<i64, usize> = FxHashMap::default();
    for n in &raw.native_objects {
        iid_to_native.insert(n.instance_id, n.index);
    }
    let mut confirmed = Vec::new();
    let mut excluded = Vec::new();
    for g in find_potential_duplicates(raw) {
        if is_per_owner_generic_name(&g.native_type, &g.object_name) {
            excluded.push(g);
            continue;
        }
        let mut holder: Option<usize> = None;
        let mut same_single_bundle = true;
        for iid in &g.instance_ids {
            let Some(&ni) = iid_to_native.get(iid) else {
                same_single_bundle = false;
                break;
            };
            let refs = effective_referrers(graph, graph.native_to_node[ni]);
            if refs.len() != 1 {
                same_single_bundle = false;
                break;
            }
            let r = *refs.iter().next().unwrap();
            if native_type_of_node(raw, graph, r) != Some("AssetBundle") {
                same_single_bundle = false;
                break;
            }
            match holder {
                None => holder = Some(r),
                Some(h) if h != r => {
                    same_single_bundle = false;
                    break;
                }
                _ => {}
            }
        }
        if same_single_bundle {
            excluded.push(g);
        } else {
            confirmed.push(g);
        }
    }
    confirmed.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    excluded.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    (confirmed, excluded)
}

/// Finds loaded assets (>= 16 KiB) whose only effective referrer is their AssetBundle, grouped by bundle.
pub fn find_bundle_only_assets(raw: &RawSnapshotData, graph: &ObjectGraph) -> Vec<BundleOnlyAssetGroup> {
    struct Acc {
        count: usize,
        bytes: u64,
        readable: usize,
        hist: FxHashMap<(String, String), (usize, u64)>,
        samples: Vec<(u64, usize)>,
        iids: Vec<i64>,
    }
    let mut by_bundle: FxHashMap<usize, Acc> = FxHashMap::default();
    for nobj in &raw.native_objects {
        if nobj.size < 16 * 1024 {
            continue;
        }
        let tname = raw
            .native_types
            .get(nobj.native_type_index)
            .map(|t| t.name.as_str())
            .unwrap_or("");
        if matches!(tname, "AssetBundle" | "PreloadData" | "AssetBundleManifest") {
            continue;
        }
        let nid = graph.native_to_node[nobj.index];
        let refs = effective_referrers(graph, nid);
        if refs.len() != 1 {
            continue;
        }
        let b = *refs.iter().next().unwrap();
        if native_type_of_node(raw, graph, b) != Some("AssetBundle") {
            continue;
        }
        let readable = matches!(
            &nobj.metadata,
            Some(unity_snap_format::NativeObjectMeta::Texture2D { is_readable: true, .. })
                | Some(unity_snap_format::NativeObjectMeta::Texture { is_readable: true, .. })
                | Some(unity_snap_format::NativeObjectMeta::Mesh { is_readable: true, .. })
        );
        let acc = by_bundle.entry(b).or_insert_with(|| Acc {
            count: 0,
            bytes: 0,
            readable: 0,
            hist: FxHashMap::default(),
            samples: Vec::new(),
            iids: Vec::new(),
        });
        acc.count += 1;
        acc.bytes += nobj.size;
        if readable {
            acc.readable += 1;
        }
        let h = acc.hist.entry((tname.to_string(), nobj.name.clone())).or_insert((0, 0));
        h.0 += 1;
        h.1 += nobj.size;
        acc.samples.push((nobj.size, nid));
        acc.iids.push(nobj.instance_id);
    }
    let mut out: Vec<BundleOnlyAssetGroup> = by_bundle
        .into_iter()
        .map(|(bnid, mut acc)| {
            let bundle_name = match graph.nodes[bnid].kind {
                NodeKind::NativeObject { native_index } => raw
                    .native_objects
                    .get(native_index)
                    .map(|n| n.name.clone())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let mut name_histogram: Vec<(String, String, usize, u64)> = acc
                .hist
                .into_iter()
                .map(|((t, n), (c, by))| (t, n, c, by))
                .collect();
            name_histogram.sort_by(|a, b| b.3.cmp(&a.3));
            acc.samples.sort_by(|a, b| b.0.cmp(&a.0));
            BundleOnlyAssetGroup {
                bundle_node_id: bnid,
                bundle_name,
                asset_count: acc.count,
                total_bytes: acc.bytes,
                readable_count: acc.readable,
                name_histogram,
                sample_node_ids: acc.samples.iter().take(12).map(|s| s.1).collect(),
                instance_ids: acc.iids,
            }
        })
        .collect();
    out.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));
    out
}

pub fn build_summary_report(
    raw: &RawSnapshotData,
    graph: &ObjectGraph,
    dom: &DominatorTree,
    ignored: &[IgnoredBackref],
) -> SummaryReport {
    let product_name = raw
        .target_info
        .as_ref()
        .map(|t| t.product_name.clone())
        .unwrap_or_else(|| "Unknown Project".to_string());
    let unity_version = raw
        .target_info
        .as_ref()
        .map(|t| t.unity_version.clone())
        .unwrap_or_else(|| "Unknown".to_string());
    let platform = raw
        .target_info
        .as_ref()
        .map(|t| t.platform_name().to_string())
        .or_else(|| raw.user_metadata.legacy_platform.clone())
        .unwrap_or_else(|| "UnknownPlatform".to_string());
    let scripting_backend = raw
        .target_info
        .as_ref()
        .map(|t| t.scripting_backend_name().to_string())
        .unwrap_or_else(|| "Unknown".to_string());

    let managed_objects_bytes: u64 = graph.managed_objects.iter().map(|m| m.size).sum();
    let managed_sections_bytes: u64 = raw
        .heap_sections
        .iter()
        .filter(|s| s.kind == MemorySectionKind::GarbageCollector)
        .map(|s| s.size())
        .sum();
    let vm_sections_bytes: u64 = raw
        .heap_sections
        .iter()
        .filter(|s| s.kind == MemorySectionKind::VirtualMachine)
        .map(|s| s.size())
        .sum();

    let native_objs_bytes: u64 = raw.native_objects.iter().map(|n| n.size).sum();
    let native_allocs_bytes: u64 = raw.native_allocations.iter().map(|a| a.full_size()).sum();
    let gfx_res_bytes: u64 = raw.gfx_resources.iter().map(|g| g.size).sum();

    // Compute category breakdown matching Unity 1.1.12 `AllMemorySummaryModelBuilder` + `EntriesMemoryMapCache`
    let mut cat_native = (0u64, 0u64);
    let mut cat_managed = (0u64, 0u64);
    let mut cat_mapped = (0u64, 0u64);
    let mut cat_gfx = (0u64, 0u64);
    let mut cat_untracked = (0u64, 0u64);
    let mut cat_android = (0u64, 0u64);
    let mut use_device_for_gfx = false;

    if !raw.system_regions.is_empty() {
        #[derive(Copy, Clone, PartialEq, Eq)]
        enum Cat {
            Native,
            Managed,
            Mapped,
            Gfx,
            Untracked,
            AndroidRuntime,
        }

        // Build merged disjoint address intervals for Managed, GPU/Device, and Native memory
        // (matching `EntriesMemoryMapCache.AddPoints`).
        let mut raw_managed_iv: Vec<(u64, u64)> = Vec::new();
        for s in &raw.heap_sections {
            if matches!(
                s.kind,
                MemorySectionKind::GarbageCollector | MemorySectionKind::VirtualMachine
            ) && s.size() > 0
                && s.start_address > 0
            {
                raw_managed_iv.push((s.start_address, s.end_address()));
            }
        }
        for m in &graph.managed_objects {
            if m.size > 0 && m.address > 0 {
                raw_managed_iv.push((m.address, m.address.saturating_add(m.size)));
            }
        }
        let managed_iv = merge_intervals(raw_managed_iv);

        let gpu_region_indices: rustc_hash::FxHashSet<usize> = raw
            .native_regions
            .iter()
            .filter(|r| r.name.starts_with("ALLOC_GPU"))
            .map(|r| r.index)
            .collect();
        use_device_for_gfx = !gpu_region_indices.is_empty();

        let mut raw_device_iv: Vec<(u64, u64)> = Vec::new();
        let mut raw_native_iv: Vec<(u64, u64)> = Vec::new();
        for r in &raw.native_regions {
            if r.address_size == 0 || r.address_base == 0 || r.name.contains("Virtual Memory") {
                continue;
            }
            let end = r.address_base.saturating_add(r.address_size);
            let is_gpu = use_device_for_gfx
                && (gpu_region_indices.contains(&r.index)
                    || r.parent_index
                        .map(|p| gpu_region_indices.contains(&p))
                        .unwrap_or(false));
            if is_gpu {
                raw_device_iv.push((r.address_base, end));
            } else {
                raw_native_iv.push((r.address_base, end));
            }
        }
        for a in &raw.native_allocations {
            if a.size > 0 && a.address > 0 {
                let end = a.address.saturating_add(a.size);
                let is_gpu = use_device_for_gfx && {
                    let r_idx = a.memory_region_index.max(0) as usize;
                    let root_idx = raw
                        .native_regions
                        .get(r_idx)
                        .and_then(|r| r.parent_index)
                        .filter(|&p| p != 0)
                        .unwrap_or(r_idx);
                    gpu_region_indices.contains(&root_idx)
                };
                if is_gpu {
                    raw_device_iv.push((a.address, end));
                } else {
                    raw_native_iv.push((a.address, end));
                }
            }
        }
        for n in &raw.native_objects {
            if n.size > 0 && n.address > 0 {
                raw_native_iv.push((n.address, n.address.saturating_add(n.size)));
            }
        }
        let device_iv = merge_intervals(raw_device_iv);
        let native_iv = merge_intervals(raw_native_iv);

        let is_android = raw.target_info.as_ref().is_some_and(|t| t.is_android());

        for reg in &raw.system_regions {
            if reg.size == 0 {
                continue;
            }
            // Exact `EntriesMemoryMapCache.GetPointType` (`com.unity.memoryprofiler@1.1.12` lines 302-336):
            let base_cat = if is_android
                && (reg.name.starts_with("[anon:dalvik-")
                    || reg.name.starts_with("/dev/ashmem/dalvik-"))
            {
                Cat::AndroidRuntime
            } else if is_android && reg.name.starts_with("/dev/") {
                Cat::Gfx
            } else {
                match reg.memory_type {
                    SystemMemoryType::Device => Cat::Gfx,
                    SystemMemoryType::Mapped => Cat::Mapped,
                    _ => Cat::Untracked,
                }
            };

            let reg_start = reg.address;
            let reg_end = reg.address.saturating_add(reg.size);

            if matches!(base_cat, Cat::Mapped | Cat::Gfx | Cat::AndroidRuntime) || reg_start == 0 {
                let res = raw
                    .resident_pages
                    .as_ref()
                    .and_then(|rp| rp.subrange_resident_bytes(reg.index, reg_start, reg.size))
                    .unwrap_or(reg.resident);
                match base_cat {
                    Cat::Mapped => {
                        cat_mapped.0 += reg.size;
                        cat_mapped.1 += res;
                    }
                    Cat::Gfx => {
                        cat_gfx.0 += reg.size;
                        cat_gfx.1 += res;
                    }
                    Cat::AndroidRuntime => {
                        cat_android.0 += reg.size;
                        cat_android.1 += res;
                    }
                    _ => {
                        cat_untracked.0 += reg.size;
                        cat_untracked.1 += res;
                    }
                }
                continue;
            }

            // Split `[reg_start, reg_end)` by Managed > Device > Native > base_cat
            let mut boundaries = vec![reg_start, reg_end];
            collect_overlap_points(&managed_iv, reg_start, reg_end, &mut boundaries);
            collect_overlap_points(&device_iv, reg_start, reg_end, &mut boundaries);
            collect_overlap_points(&native_iv, reg_start, reg_end, &mut boundaries);
            boundaries.sort_unstable();
            boundaries.dedup();

            for win in boundaries.windows(2) {
                let (s, e) = (win[0], win[1]);
                let len = e.saturating_sub(s);
                if len == 0 {
                    continue;
                }
                let mid = s + len / 2;
                let sub_cat = if contains_point(&managed_iv, mid) {
                    Cat::Managed
                } else if contains_point(&device_iv, mid) {
                    Cat::Gfx
                } else if contains_point(&native_iv, mid) {
                    Cat::Native
                } else {
                    base_cat
                };
                let sub_res = raw
                    .resident_pages
                    .as_ref()
                    .and_then(|rp| rp.subrange_resident_bytes(reg.index, s, len))
                    .unwrap_or_else(|| {
                        ((reg.resident as u128 * len as u128) / (reg.size as u128)) as u64
                    });
                match sub_cat {
                    Cat::Native => {
                        cat_native.0 += len;
                        cat_native.1 += sub_res;
                    }
                    Cat::Managed => {
                        cat_managed.0 += len;
                        cat_managed.1 += sub_res;
                    }
                    Cat::Mapped => {
                        cat_mapped.0 += len;
                        cat_mapped.1 += sub_res;
                    }
                    Cat::Gfx => {
                        cat_gfx.0 += len;
                        cat_gfx.1 += sub_res;
                    }
                    Cat::Untracked => {
                        cat_untracked.0 += len;
                        cat_untracked.1 += sub_res;
                    }
                    Cat::AndroidRuntime => {
                        cat_android.0 += len;
                        cat_android.1 += sub_res;
                    }
                }
            }
        }

        // When `NativeMemoryRegions` had no per-region base addresses (Player capture without `NATIVE_ALLOCATIONS`),
        // use `NativeAllocators` non-GPU allocator summary totals so `Native` reflects tracked Unity allocators.
        if native_iv.is_empty() && !raw.native_allocators.is_empty() {
            let cpu_allocator_bytes: u64 = raw
                .native_allocators
                .iter()
                .filter(|a| !a.name.starts_with("ALLOC_GPU"))
                .map(|a| a.reserved_size.max(a.used_size))
                .sum();
            let min_expected_native = cpu_allocator_bytes.max(native_allocs_bytes);
            if cat_native.0 < min_expected_native && cat_untracked.0 > 0 {
                let need = min_expected_native - cat_native.0;
                reassign_category(&mut cat_native, &mut cat_untracked, need);
            }
        }
    } else {
        cat_native.0 = native_allocs_bytes.max(native_objs_bytes);
        cat_managed.0 = managed_sections_bytes + vm_sections_bytes;
        cat_gfx.0 = raw
            .memory_stats
            .as_ref()
            .map(|s| s.graphics_used_memory.max(gfx_res_bytes))
            .unwrap_or(gfx_res_bytes);
        let known = cat_native.0 + cat_managed.0 + cat_gfx.0;
        let total_vm = raw
            .memory_stats
            .as_ref()
            .map(|s| s.total_virtual_memory)
            .unwrap_or(known);
        cat_untracked.0 = total_vm.saturating_sub(known);
    }

    // Exact `AllMemorySummaryModelBuilder.BuildSummary` (`lines 101-121`)
    if let Some(stats) = &raw.memory_stats {
        if cat_gfx.0 < stats.graphics_used_memory {
            let delta = stats.graphics_used_memory - cat_gfx.0;
            reassign_category(&mut cat_gfx, &mut cat_untracked, delta);
        } else if !raw.system_regions.is_empty()
            && !use_device_for_gfx
            && stats.graphics_used_memory > 0
        {
            let untracked_gfx = cat_gfx.0 - stats.graphics_used_memory;
            reassign_category(&mut cat_untracked, &mut cat_gfx, untracked_gfx);
        }
    }

    // Reassign Mono/IL2CPP VM root native allocations from `Native` to `Managed`
    // (`AllMemorySummaryModelBuilder.cs` lines 125-136: `k_VMRootNames`).
    if let Some(vm_root) = raw.native_roots.iter().find(|r| {
        matches!(
            r.object_name.as_str(),
            "Mono VM" | "IL2CPP VM" | "IL2CPPMemoryAllocator"
        )
    }) {
        if vm_root.accumulated_size > 0 {
            reassign_category(&mut cat_managed, &mut cat_native, vm_root.accumulated_size);
        }
    }

    let mut categories = vec![
        MemoryCategoryRow {
            category: "Native".to_string(),
            committed_bytes: cat_native.0,
            resident_bytes: cat_native.1,
            description: "C++ engine subsystems, NativeObjects, and allocator regions".to_string(),
        },
        MemoryCategoryRow {
            category: "Managed".to_string(),
            committed_bytes: cat_managed.0,
            resident_bytes: cat_managed.1,
            description: "GC Heap sections, Managed Objects, and IL2CPP/Mono VM metadata".to_string(),
        },
        MemoryCategoryRow {
            category: "Graphics & Drivers".to_string(),
            committed_bytes: cat_gfx.0,
            resident_bytes: cat_gfx.1,
            description: "GPU textures, meshes, render targets, and graphics driver memory".to_string(),
        },
        MemoryCategoryRow {
            category: "Executables & Mapped".to_string(),
            committed_bytes: cat_mapped.0,
            resident_bytes: cat_mapped.1,
            description: "Shared libraries (.so/.dll), executable code, and memory-mapped files".to_string(),
        },
        MemoryCategoryRow {
            category: "Untracked / Other".to_string(),
            committed_bytes: cat_untracked.0,
            resident_bytes: cat_untracked.1,
            description: "OS/third-party plugin memory not directly tracked by Unity allocators".to_string(),
        },
    ];
    if cat_android.0 > 0 {
        categories.push(MemoryCategoryRow {
            category: "Android Runtime".to_string(),
            committed_bytes: cat_android.0,
            resident_bytes: cat_android.1,
            description: "Android ART / Dalvik JVM heap and ashmem regions".to_string(),
        });
    }

    let total_committed: u64 = categories.iter().map(|c| c.committed_bytes).sum();
    let total_resident: u64 = categories.iter().map(|c| c.resident_bytes).sum();

    let leaked_shells = find_leaked_managed_shells(raw, graph, dom, ignored);
    let leaked_shells_retained_bytes: u64 = leaked_shells.iter().map(|l| l.retained_size).sum();

    let (duplicates, excluded_same_name) = find_potential_duplicates_in_graph(raw, graph);
    let duplicate_wasted_bytes: u64 = duplicates.iter().map(|d| d.wasted_bytes).sum();
    let bundle_only = find_bundle_only_assets(raw, graph);

    let issues = collect_snapshot_issues(
        raw,
        leaked_shells.len(),
        leaked_shells_retained_bytes,
        &duplicates,
        duplicate_wasted_bytes,
        &excluded_same_name,
        &bundle_only,
    );

    let managed_heap_used = raw
        .memory_stats
        .as_ref()
        .map(|s| s.gc_heap_used_memory)
        .filter(|&v| v > 0)
        .unwrap_or(managed_objects_bytes);
    let managed_heap_reserved = raw
        .memory_stats
        .as_ref()
        .map(|s| s.gc_heap_reserved_memory)
        .filter(|&v| v > 0)
        .unwrap_or(managed_sections_bytes);

    SummaryReport {
        product_name,
        unity_version,
        platform,
        scripting_backend,
        format_version: raw.format_version,
        description: raw.user_metadata.description.clone(),
        total_committed,
        total_resident,
        categories,
        managed_heap_used,
        managed_heap_reserved,
        managed_objects_count: graph.managed_objects.len(),
        native_objects_count: raw.native_objects.len(),
        leaked_shells_count: leaked_shells.len(),
        leaked_shells_retained_bytes,
        duplicate_groups_count: duplicates.len(),
        duplicate_wasted_bytes,
        issues,
    }
}

pub fn build_unity_objects_breakdown(
    raw: &RawSnapshotData,
    graph: &ObjectGraph,
) -> Vec<UnityObjectTypeGroup> {
    let mut groups: FxHashMap<String, UnityObjectTypeGroup> = FxHashMap::default();

    for nobj in &raw.native_objects {
        let native_type = raw
            .native_types
            .get(nobj.native_type_index)
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "UnknownNativeType".to_string());

        let (managed_type, managed_size) = if let Some(m_idx) = nobj.managed_object_index {
            let m = &graph.managed_objects[m_idx];
            (
                Some(raw.managed_types[m.type_index].name.clone()),
                m.size,
            )
        } else {
            (None, 0)
        };

        // Disambiguate MonoBehaviour / ScriptableObject by Managed C# class name, matching Unity 1.1.12!
        let group_key = match (native_type.as_str(), managed_type.as_deref()) {
            ("MonoBehaviour" | "ScriptableObject" | "EditorScriptableObject", Some(mt)) => {
                format!("{native_type} ({mt})")
            }
            _ => native_type.clone(),
        };

        let metadata_summary = nobj.metadata.as_ref().map(|m| match m {
            unity_snap_format::NativeObjectMeta::Texture2D {
                width,
                height,
                mipmap_count,
                is_readable,
                ..
            } => format!("{width}x{height}, mips={mipmap_count}, readable={is_readable}"),
            unity_snap_format::NativeObjectMeta::Texture {
                width,
                height,
                mipmap_count,
                is_readable,
                ..
            } => format!("{width}x{height}, mips={mipmap_count}, readable={is_readable}"),
            unity_snap_format::NativeObjectMeta::Mesh {
                vertex_count,
                index_count,
                submesh_count,
                is_readable,
                ..
            } => format!(
                "verts={vertex_count}, indices={index_count}, submeshes={submesh_count}, readable={is_readable}"
            ),
            unity_snap_format::NativeObjectMeta::RenderTexture {
                width,
                height,
                anti_aliasing,
                ..
            } => format!("{width}x{height}, AA={anti_aliasing}x"),
            unity_snap_format::NativeObjectMeta::AudioClip {
                length_secs,
                frequency,
                channels,
                ..
            } => format!("{length_secs:.2}s, {frequency}Hz, {channels}ch"),
            unity_snap_format::NativeObjectMeta::Shader { num_variants } => {
                format!("variants={num_variants}")
            }
            unity_snap_format::NativeObjectMeta::Raw { byte_len } => format!("{byte_len}B meta"),
        });

        let total_size = nobj.size + managed_size;
        let entry = groups
            .entry(group_key.clone())
            .or_insert_with(|| UnityObjectTypeGroup {
                type_name: group_key,
                count: 0,
                native_size: 0,
                managed_size: 0,
                total_size: 0,
                items: Vec::new(),
            });
        entry.count += 1;
        entry.native_size += nobj.size;
        entry.managed_size += managed_size;
        entry.total_size += total_size;
        entry.items.push(UnityObjectItem {
            name: nobj.name.clone(),
            instance_id: nobj.instance_id,
            native_type,
            managed_type,
            native_size: nobj.size,
            managed_size,
            total_size,
            address: nobj.address,
            metadata_summary,
        });
    }

    let mut out: Vec<UnityObjectTypeGroup> = groups.into_values().collect();
    for g in &mut out {
        g.items.sort_by(|a, b| b.total_size.cmp(&a.total_size));
    }
    out.sort_by(|a, b| b.total_size.cmp(&a.total_size));
    out
}

pub fn find_leaked_managed_shells(
    raw: &RawSnapshotData,
    graph: &ObjectGraph,
    dom: &DominatorTree,
    ignored: &[IgnoredBackref],
) -> Vec<LeakedShellEntry> {
    let mut parents = None;
    let mut list = Vec::new();
    for m in &graph.managed_objects {
        if !m.is_leaked_shell {
            continue;
        }
        let nid = graph.managed_to_node[m.index];
        // Exclude shells that became unreachable from roots (e.g. after `ignorebackref` severed their retainer)!
        if dom.idom[nid].is_none() {
            continue;
        }
        let tree = parents.get_or_insert_with(|| root_parents(graph, raw, ignored, None));
        let path_steps = path_from_parents(nid, graph, dom, raw, tree);
        if path_steps.is_empty() {
            continue;
        }
        let mut parts = Vec::new();
        for step in path_steps.iter().skip(1) {
            if let Some(edge) = &step.edge_to_next {
                parts.push(format!("{} --[{}]-->", step.node_name, edge));
            } else {
                parts.push(step.node_name.clone());
            }
        }
        let path_str = parts.join(" ");
        list.push(LeakedShellEntry {
            managed_index: m.index,
            node_id: nid,
            address: m.address,
            managed_type: raw.managed_types[m.type_index].name.clone(),
            shallow_size: m.size,
            retained_size: dom.retained_sizes[nid],
            shortest_retaining_path: path_str,
        });
    }
    list.sort_by(|a, b| b.retained_size.cmp(&a.retained_size));
    list
}

pub fn find_potential_duplicates(raw: &RawSnapshotData) -> Vec<PotentialDuplicateGroup> {
    let mut map: FxHashMap<(usize, String, u64), Vec<i64>> = FxHashMap::default();
    let mut font_map: FxHashMap<(usize, String), Vec<(i64, u64)>> = FxHashMap::default();

    for nobj in &raw.native_objects {
        if nobj.name.is_empty() || nobj.size < 1024 {
            continue;
        }
        let native_type = raw
            .native_types
            .get(nobj.native_type_index)
            .map(|t| t.name.as_str())
            .unwrap_or("");
        if native_type == "Font" && nobj.size >= 64 * 1024 {
            font_map
                .entry((nobj.native_type_index, nobj.name.clone()))
                .or_default()
                .push((nobj.instance_id, nobj.size));
        } else {
            map.entry((nobj.native_type_index, nobj.name.clone(), nobj.size))
                .or_default()
                .push(nobj.instance_id);
        }
    }

    let mut groups = Vec::new();
    for ((type_idx, name, each_size), ids) in map {
        if ids.len() > 1 {
            let native_type = raw
                .native_types
                .get(type_idx)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| "NativeObject".to_string());
            groups.push(PotentialDuplicateGroup {
                native_type,
                object_name: name,
                each_size,
                count: ids.len(),
                wasted_bytes: each_size * ((ids.len() - 1) as u64),
                instance_ids: ids,
            });
        }
    }
    for ((type_idx, name), mut items) in font_map {
        if items.len() > 1 {
            items.sort_by(|a, b| b.1.cmp(&a.1));
            let max_sz = items[0].1;
            let min_sz = items.last().unwrap().1;
            // Same font name loaded from both Resources/Built-in and AssetBundle (slight dynamic glyph cache delta)
            if min_sz * 10 >= max_sz * 8 {
                let wasted_bytes: u64 = items.iter().skip(1).map(|x| x.1).sum();
                let ids: Vec<i64> = items.iter().map(|x| x.0).collect();
                let native_type = raw
                    .native_types
                    .get(type_idx)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "Font".to_string());
                groups.push(PotentialDuplicateGroup {
                    native_type,
                    object_name: name,
                    each_size: min_sz,
                    count: ids.len(),
                    wasted_bytes,
                    instance_ids: ids,
                });
            }
        }
    }
    groups.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    groups
}

fn collect_snapshot_issues(
    raw: &RawSnapshotData,
    leaked_count: usize,
    leaked_retained: u64,
    duplicates: &[PotentialDuplicateGroup],
    dup_wasted: u64,
    excluded_same_name: &[PotentialDuplicateGroup],
    bundle_only: &[BundleOnlyAssetGroup],
) -> Vec<SnapshotIssue> {
    let dup_count = duplicates.len();
    let mut redundant_dup_ids: rustc_hash::FxHashSet<i64> = rustc_hash::FxHashSet::default();
    for d in duplicates {
        for &iid in d.instance_ids.iter().skip(1) {
            redundant_dup_ids.insert(iid);
        }
    }
    for g in bundle_only {
        for &iid in &g.instance_ids {
            redundant_dup_ids.insert(iid);
        }
    }
    let mut issues = Vec::new();

    if let Some(info) = &raw.target_info {
        if info.is_editor_capture() {
            issues.push(SnapshotIssue {
                severity: IssueSeverity::Warning,
                title: "Editor capture detected".to_string(),
                details: "Memory usage in the Unity Editor mixes Edit Mode & Play Mode assets. Profile a Development Player build for accurate target metrics.".to_string(),
            });
        }
    } else {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Warning,
            title: "Legacy snapshot format (< v11)".to_string(),
            details: "Snapshot lacks ProfileTargetInfo and MemoryStats chapters.".to_string(),
        });
    }

    // Exact `NativeMemoryRegionEntriesCache.UsesSystemAllocator` (`com.unity.memoryprofiler@1.1.12` lines 36 & 68-82):
    // `UsesDynamicHeapAllocator` is true iff at least one non-empty region starts with `"ALLOC_DEFAULT_MAIN"`.
    let uses_dynamic_heap = raw
        .native_regions
        .iter()
        .any(|r| r.address_size > 0 && r.name.starts_with("ALLOC_DEFAULT_MAIN"));
    if !raw.native_regions.is_empty() && !uses_dynamic_heap {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Warning,
            title: "System Allocator is active".to_string(),
            details: "Dynamic Heap Allocator is generally more efficient and tracks Native Object regions accurately.".to_string(),
        });
    }

    let required = CaptureFlags::MANAGED_OBJECTS
        | CaptureFlags::NATIVE_OBJECTS
        | CaptureFlags::NATIVE_ALLOCATIONS;
    let missing = required.difference(raw.capture_flags);
    if !missing.is_empty() {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Info,
            title: format!("Partial CaptureFlags (missing: {missing:?})"),
            details: "Pass CaptureFlags::all() when calling MemoryProfiler.TakeSnapshot for complete Native + Managed cross-referencing.".to_string(),
        });
    }

    if leaked_count > 0 {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::High,
            title: format!(
                "{leaked_count} Leaked Managed Shell(s) retaining {} bytes",
                format_bytes(leaked_retained)
            ),
            details: "Destroyed UnityEngine.Object C# wrappers (`m_CachedPtr == 0`) are still referenced on the managed heap, preventing GC of their managed subgraphs!".to_string(),
        });
    }

    if dup_count > 0 {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Warning,
            title: format!(
                "{dup_count} Potential Duplicate Asset Group(s) wasting {}",
                format_bytes(dup_wasted)
            ),
            details: "Multiple NativeObjects share identical type, name, and byte size (commonly caused by AssetBundle + Resources duplication).".to_string(),
        });
    }

    let bundle_only_bytes: u64 = bundle_only.iter().map(|g| g.total_bytes).sum();
    let bundle_only_count: usize = bundle_only.iter().map(|g| g.asset_count).sum();
    if bundle_only_bytes >= 1024 * 1024 {
        let top = &bundle_only[0];
        issues.push(SnapshotIssue {
            severity: if bundle_only_bytes >= 32 * 1024 * 1024 {
                IssueSeverity::High
            } else {
                IssueSeverity::Warning
            },
            title: format!(
                "{bundle_only_count} loaded asset(s) ({}) are referenced only by their AssetBundle",
                format_bytes(bundle_only_bytes)
            ),
            details: format!(
                "No Material, Font, Sprite, script or scene object references them at capture time. Largest holder: AssetBundle \"{}\" ({} asset(s), {}).",
                top.bundle_name,
                top.asset_count,
                format_bytes(top.total_bytes)
            ),
        });
    }
    if !excluded_same_name.is_empty() {
        let objs: usize = excluded_same_name.iter().map(|g| g.count).sum();
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Info,
            title: format!(
                "{} same-name group(s) ({objs} objects) not counted as duplicates",
                excluded_same_name.len()
            ),
            details: "Every copy is held by the same single AssetBundle (distinct sub-assets sharing a name, e.g. TMP atlas pages), or is an engine per-owner texture (\"Font Texture\").".to_string(),
        });
    }

    // Check Read/Write enabled textures/meshes (separating non-duplicate CPU copy savings from already-counted duplicates!)
    let mut rw_bytes = 0u64;
    let mut rw_count = 0usize;
    let mut nondup_rw_count = 0usize;
    let mut nondup_rw_cpu_waste = 0u64;
    let mut profiler_screenshot_count = 0usize;
    let mut profiler_screenshot_bytes = 0u64;
    for nobj in &raw.native_objects {
        if nobj.name.starts_with("ProfilerScreenshot") {
            profiler_screenshot_count += 1;
            profiler_screenshot_bytes = profiler_screenshot_bytes.saturating_add(nobj.size);
        }
        let readable = match &nobj.metadata {
            Some(unity_snap_format::NativeObjectMeta::Texture2D { is_readable, .. }) => *is_readable,
            Some(unity_snap_format::NativeObjectMeta::Texture { is_readable, .. }) => *is_readable,
            Some(unity_snap_format::NativeObjectMeta::Mesh { is_readable, .. }) => *is_readable,
            _ => false,
        };
        if readable {
            rw_count += 1;
            rw_bytes += nobj.size;
            if !redundant_dup_ids.contains(&nobj.instance_id) {
                nondup_rw_count += 1;
                nondup_rw_cpu_waste += nobj.size / 2;
            }
        }
    }
    if rw_count > 0 {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Info,
            title: format!(
                "{nondup_rw_count} unique Texture/Mesh asset(s) have Read/Write Enabled (saves ~{} CPU copy; {rw_count} total / {})",
                format_bytes(nondup_rw_cpu_waste),
                format_bytes(rw_bytes)
            ),
            details: "CPU-readable textures and meshes keep an extra copy in CPU RAM alongside GPU VRAM (duplicate copies excluded to avoid double-counting).".to_string(),
        });
    }
    if profiler_screenshot_count > 0 {
        issues.push(SnapshotIssue {
            severity: IssueSeverity::Info,
            title: format!(
                "{profiler_screenshot_count} Unity Profiler capture-screenshot RenderTexture(s) ({})",
                format_bytes(profiler_screenshot_bytes)
            ),
            details: "ProfilerScreenshot* RenderTextures are created by Unity MemoryProfiler during snapshot capture and are not gameplay memory leaks.".to_string(),
        });
    }

    issues.sort_by(|a, b| b.severity.cmp(&a.severity));
    issues
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GiB", b / GB)
    } else if b >= MB {
        format!("{:.2} MiB", b / MB)
    } else if b >= KB {
        format!("{:.2} KiB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_signed_bytes(delta: i64) -> String {
    if delta == 0 {
        "0 B".to_string()
    } else if delta > 0 {
        format!("+{}", format_bytes(delta as u64))
    } else {
        format!("-{}", format_bytes(delta.unsigned_abs()))
    }
}

fn merge_intervals(mut iv: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    iv.retain(|&(s, e)| e > s);
    if iv.is_empty() {
        return iv;
    }
    iv.sort_unstable_by_key(|&(s, _)| s);
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(iv.len());
    for (s, e) in iv {
        if let Some(last) = out.last_mut() {
            if s <= last.1 {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        out.push((s, e));
    }
    out
}

fn collect_overlap_points(iv: &[(u64, u64)], start: u64, end: u64, out: &mut Vec<u64>) {
    let idx = iv.partition_point(|&(_, e)| e <= start);
    for &(s, e) in &iv[idx..] {
        if s >= end {
            break;
        }
        let os = s.max(start);
        let oe = e.min(end);
        if oe > os {
            out.push(os);
            out.push(oe);
        }
    }
}

fn contains_point(iv: &[(u64, u64)], pt: u64) -> bool {
    let idx = iv.partition_point(|&(_, e)| e <= pt);
    iv.get(idx).map(|&(s, e)| pt >= s && pt < e).unwrap_or(false)
}

fn reassign_category(target: &mut (u64, u64), source: &mut (u64, u64), size: u64) {
    let committed_delta = source.0.min(size);
    if committed_delta == 0 {
        return;
    }
    let resident_delta =
        ((source.1 as u128 * committed_delta as u128) / (source.0 as u128)) as u64;
    source.0 = source.0.saturating_sub(committed_delta);
    source.1 = source.1.saturating_sub(resident_delta);
    target.0 += committed_delta;
    target.1 += resident_delta;
}
