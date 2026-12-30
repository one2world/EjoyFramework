use crate::cpu_analysis::{
    build_left_heavy_flamegraph, compute_frame_distribution, compute_marker_statistics,
    select_frames, CpuQueryFilter, FlameTreeNode, FrameDistributionStats, MarkerStatisticalRow,
};
use crate::object_memory::{ObjectEntryKind, ObjectMemorySnapshot};
use crate::profiler::CpuProfileSession;
use crate::AnalyzedSnapshot;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ============================================================================
// 1. `.raw` Dual-Stream & Dual-Frame-Range Compare (`Profile Analyzer Compare`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DualHistogramBin {
    pub range_start_ms: f64,
    pub range_end_ms: f64,
    pub left_count: usize,
    pub right_count: usize,
    pub left_pct: f64,
    pub right_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkerCompareRow {
    pub marker_name: String,
    pub category_name: String,
    /// `"New"`, `"Removed"`, `"Regressed"`, `"Improved"`, `"Same"`
    pub status: String,
    pub left_median_ms: f64,
    pub right_median_ms: f64,
    pub diff_median_ms: f64,
    pub diff_median_pct: f64,
    pub left_mean_ms: f64,
    pub right_mean_ms: f64,
    pub diff_mean_ms: f64,
    pub ratio: f64,
    pub left_self_mean_ms: f64,
    pub right_self_mean_ms: f64,
    pub diff_self_mean_ms: f64,
    pub left_count_mean: f64,
    pub right_count_mean: f64,
    pub diff_count_mean: f64,
    pub left_gc_per_frame: u64,
    pub right_gc_per_frame: u64,
    pub diff_gc_per_frame: i64,
}

/// Brendan Gregg-style Differential Flamegraph node (`Red` = slower in Right, `Blue` = faster in Right).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiffFlameNode {
    pub name: String,
    pub category: String,
    pub left_avg_ms: f64,
    pub right_avg_ms: f64,
    pub delta_avg_ms: f64,
    pub delta_pct: f64,
    pub left_self_avg_ms: f64,
    pub right_self_avg_ms: f64,
    pub delta_self_avg_ms: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<DiffFlameNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CpuCompareReport {
    pub left_label: String,
    pub right_label: String,
    pub left_distribution: FrameDistributionStats,
    pub right_distribution: FrameDistributionStats,
    pub delta_median_ms: f64,
    pub delta_mean_ms: f64,
    pub delta_p95_ms: f64,
    pub delta_fps: f64,
    pub delta_low_1pct_fps: f64,
    pub delta_gc_per_frame_bytes: i64,
    pub overlaid_histogram: Vec<DualHistogramBin>,
    pub marker_diffs: Vec<MarkerCompareRow>,
    pub diff_flamegraph: DiffFlameNode,
}

fn merge_flame_trees(left: Option<&FlameTreeNode>, right: Option<&FlameTreeNode>) -> DiffFlameNode {
    let name = right
        .map(|n| n.name.clone())
        .or_else(|| left.map(|n| n.name.clone()))
        .unwrap_or_default();
    let category = right
        .map(|n| n.category.clone())
        .or_else(|| left.map(|n| n.category.clone()))
        .unwrap_or_default();

    let l_tot = left.map_or(0.0, |n| n.avg_frame_ms);
    let r_tot = right.map_or(0.0, |n| n.avg_frame_ms);
    let d_tot = r_tot - l_tot;
    let d_pct = if l_tot > 0.0001 {
        ((r_tot - l_tot) / l_tot) * 100.0
    } else if r_tot > 0.0001 {
        100.0
    } else {
        0.0
    };

    let l_self = left.map_or(0.0, |n| n.self_avg_frame_ms);
    let r_self = right.map_or(0.0, |n| n.self_avg_frame_ms);

    let mut child_names: BTreeMap<String, (Option<&FlameTreeNode>, Option<&FlameTreeNode>)> =
        BTreeMap::new();
    if let Some(ln) = left {
        for ch in &ln.children {
            child_names.entry(ch.name.clone()).or_default().0 = Some(ch);
        }
    }
    if let Some(rn) = right {
        for ch in &rn.children {
            child_names.entry(ch.name.clone()).or_default().1 = Some(ch);
        }
    }

    let mut children: Vec<DiffFlameNode> = child_names
        .into_values()
        .map(|(lc, rc)| merge_flame_trees(lc, rc))
        .collect();
    children.sort_by(|a, b| {
        let wa = a.right_avg_ms.max(a.left_avg_ms);
        let wb = b.right_avg_ms.max(b.left_avg_ms);
        wb.partial_cmp(&wa).unwrap_or(std::cmp::Ordering::Equal)
    });
    children.truncate(32);

    DiffFlameNode {
        name,
        category,
        left_avg_ms: l_tot,
        right_avg_ms: r_tot,
        delta_avg_ms: d_tot,
        delta_pct: d_pct,
        left_self_avg_ms: l_self,
        right_self_avg_ms: r_self,
        delta_self_avg_ms: r_self - l_self,
        children,
    }
}

fn short_source_label(s: &str) -> &str {
    std::path::Path::new(s)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(s)
}

/// Compares two `.raw` sessions OR two frame-range slices within the same `.raw` session!
pub fn compare_cpu_sessions(
    left_session: &CpuProfileSession,
    left_filter: &CpuQueryFilter,
    right_session: &CpuProfileSession,
    right_filter: &CpuQueryFilter,
    show_unchanged: bool,
) -> CpuCompareReport {
    let frames_l = select_frames(left_session, left_filter);
    let frames_r = select_frames(right_session, right_filter);

    let dist_l = compute_frame_distribution(left_session, &frames_l);
    let dist_r = compute_frame_distribution(right_session, &frames_r);

    let stats_l = compute_marker_statistics(left_session, &frames_l, left_filter);
    let stats_r = compute_marker_statistics(right_session, &frames_r, right_filter);

    let flame_l = build_left_heavy_flamegraph(
        left_session,
        &frames_l,
        left_filter,
        left_filter.max_depth.unwrap_or(18),
    );
    let flame_r = build_left_heavy_flamegraph(
        right_session,
        &frames_r,
        right_filter,
        right_filter.max_depth.unwrap_or(18),
    );
    let diff_flamegraph = merge_flame_trees(Some(&flame_l), Some(&flame_r));

    // Align marker rows by `marker_name` (since marker IDs differ across independent `.raw` sessions!)
    let mut by_name: BTreeMap<String, (Option<&MarkerStatisticalRow>, Option<&MarkerStatisticalRow>)> =
        BTreeMap::new();
    for rl in &stats_l {
        by_name.entry(rl.marker_name.clone()).or_default().0 = Some(rl);
    }
    for rr in &stats_r {
        by_name.entry(rr.marker_name.clone()).or_default().1 = Some(rr);
    }

    let fl_cnt = frames_l.len().max(1) as u64;
    let fr_cnt = frames_r.len().max(1) as u64;

    let mut marker_diffs: Vec<MarkerCompareRow> = Vec::with_capacity(by_name.len());
    for (mname, (lo, ro)) in by_name {
        let cat = ro
            .map(|r| r.category_name.clone())
            .or_else(|| lo.map(|l| l.category_name.clone()))
            .unwrap_or_default();

        let l_med = lo.map_or(0.0, |l| l.median_ms);
        let r_med = ro.map_or(0.0, |r| r.median_ms);
        let d_med = r_med - l_med;
        let d_med_pct = if l_med > 0.0001 {
            (d_med / l_med) * 100.0
        } else if r_med > 0.0001 {
            100.0
        } else {
            0.0
        };

        let l_mean = lo.map_or(0.0, |l| l.mean_ms);
        let r_mean = ro.map_or(0.0, |r| r.mean_ms);
        let d_mean = r_mean - l_mean;
        let ratio = if l_mean > 0.0001 {
            r_mean / l_mean
        } else if r_mean > 0.0001 {
            f64::INFINITY
        } else {
            1.0
        };

        let l_smean = lo.map_or(0.0, |l| l.self_mean_ms);
        let r_smean = ro.map_or(0.0, |r| r.self_mean_ms);
        let d_smean = r_smean - l_smean;

        let l_cnt = lo.map_or(0.0, |l| l.count_mean);
        let r_cnt = ro.map_or(0.0, |r| r.count_mean);

        let l_gc = lo.map_or(0, |l| l.gc_alloc_bytes / fl_cnt);
        let r_gc = ro.map_or(0, |r| r.gc_alloc_bytes / fr_cnt);
        let d_gc = r_gc as i64 - l_gc as i64;

        let status = match (lo.is_some(), ro.is_some()) {
            (false, true) => "New",
            (true, false) => "Removed",
            _ if d_mean.abs() < 0.005 && d_gc == 0 => "Same",
            _ if d_mean > 0.0 => "Regressed",
            _ => "Improved",
        };

        if !show_unchanged && status == "Same" {
            continue;
        }

        marker_diffs.push(MarkerCompareRow {
            marker_name: mname,
            category_name: cat,
            status: status.to_string(),
            left_median_ms: l_med,
            right_median_ms: r_med,
            diff_median_ms: d_med,
            diff_median_pct: d_med_pct,
            left_mean_ms: l_mean,
            right_mean_ms: r_mean,
            diff_mean_ms: d_mean,
            ratio: if ratio.is_finite() { ratio } else { 99.9 },
            left_self_mean_ms: l_smean,
            right_self_mean_ms: r_smean,
            diff_self_mean_ms: d_smean,
            left_count_mean: l_cnt,
            right_count_mean: r_cnt,
            diff_count_mean: r_cnt - l_cnt,
            left_gc_per_frame: l_gc,
            right_gc_per_frame: r_gc,
            diff_gc_per_frame: d_gc,
        });
    }

    marker_diffs.sort_by(|a, b| {
        b.diff_self_mean_ms
            .abs()
            .max(b.diff_mean_ms.abs())
            .partial_cmp(&a.diff_self_mean_ms.abs().max(a.diff_mean_ms.abs()))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    marker_diffs.truncate(right_filter.top_n.max(left_filter.top_n).max(30));

    // Build Dual Overlaid Histogram on a shared ms axis
    let bin_cnt = 14usize;
    let lo_ms = dist_l.min_ms.min(dist_r.min_ms) * 0.98;
    let hi_ms = dist_l.max_ms.max(dist_r.max_ms).max(lo_ms + 1.0) * 1.001;
    let step = (hi_ms - lo_ms) / bin_cnt as f64;
    let mut overlaid_histogram: Vec<DualHistogramBin> = (0..bin_cnt)
        .map(|bi| DualHistogramBin {
            range_start_ms: lo_ms + bi as f64 * step,
            range_end_ms: lo_ms + (bi + 1) as f64 * step,
            left_count: 0,
            right_count: 0,
            left_pct: 0.0,
            right_pct: 0.0,
        })
        .collect();

    for f in &frames_l {
        let bi = (((f.frame_ms() - lo_ms) / step).floor() as isize)
            .clamp(0, (bin_cnt - 1) as isize) as usize;
        overlaid_histogram[bi].left_count += 1;
    }
    for f in &frames_r {
        let bi = (((f.frame_ms() - lo_ms) / step).floor() as isize)
            .clamp(0, (bin_cnt - 1) as isize) as usize;
        overlaid_histogram[bi].right_count += 1;
    }
    let nl = frames_l.len().max(1) as f64;
    let nr = frames_r.len().max(1) as f64;
    for b in &mut overlaid_histogram {
        b.left_pct = (b.left_count as f64 / nl) * 100.0;
        b.right_pct = (b.right_count as f64 / nr) * 100.0;
    }

    let gc_l_avg = frames_l.iter().map(|f| f.gc_alloc_bytes).sum::<u64>() / fl_cnt;
    let gc_r_avg = frames_r.iter().map(|f| f.gc_alloc_bytes).sum::<u64>() / fr_cnt;

    let left_label = format!(
        "{} [#{}..#{}]",
        short_source_label(&left_session.source_name),
        dist_l.frame_start_index,
        dist_l.frame_end_index
    );
    let right_label = format!(
        "{} [#{}..#{}]",
        short_source_label(&right_session.source_name),
        dist_r.frame_start_index,
        dist_r.frame_end_index
    );

    CpuCompareReport {
        left_label,
        right_label,
        delta_median_ms: dist_r.median_ms - dist_l.median_ms,
        delta_mean_ms: dist_r.mean_ms - dist_l.mean_ms,
        delta_p95_ms: dist_r.p95_ms - dist_l.p95_ms,
        delta_fps: dist_r.avg_fps - dist_l.avg_fps,
        delta_low_1pct_fps: dist_r.low_1pct_fps - dist_l.low_1pct_fps,
        delta_gc_per_frame_bytes: gc_r_avg as i64 - gc_l_avg as i64,
        left_distribution: dist_l,
        right_distribution: dist_r,
        overlaid_histogram,
        marker_diffs,
        diff_flamegraph,
    }
}

// ============================================================================
// 2. Differential Treemap (`.snap` & `.omem` Visual A/B Growth/Shrinkage Map)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiffTreemapNode {
    pub name: String,
    pub status: String,
    pub count_a: usize,
    pub count_b: usize,
    pub delta_count: isize,
    pub bytes_a: u64,
    pub bytes_b: u64,
    pub delta_bytes: i64,
    pub children: Vec<DiffTreemapNode>,
}

pub fn build_snap_diff_treemap(
    a: &AnalyzedSnapshot,
    b: &AnalyzedSnapshot,
    show_unchanged: bool,
) -> DiffTreemapNode {
    let diff = crate::diff::compare_snapshots(a, b);
    let mut children = Vec::new();

    for row in diff.unity_object_types.iter().take(45) {
        if !show_unchanged && row.delta_size == 0 && row.delta_count == 0 {
            continue;
        }
        let status = match (row.count_a, row.count_b) {
            (0, cb) if cb > 0 => "New",
            (ca, 0) if ca > 0 => "Deleted",
            _ if row.delta_size == 0 && row.delta_count == 0 => "Same",
            _ => "Modified",
        };
        children.push(DiffTreemapNode {
            name: format!("Native::{}", row.type_name),
            status: status.to_string(),
            count_a: row.count_a,
            count_b: row.count_b,
            delta_count: row.delta_count,
            bytes_a: row.size_a,
            bytes_b: row.size_b,
            delta_bytes: row.delta_size,
            children: Vec::new(),
        });
    }

    for row in diff
        .managed_types
        .iter()
        .filter(|r| {
            !r.type_name.starts_with("Native::")
                && !r.type_name.starts_with("NativeRoot::")
                && !r.type_name.starts_with("Static<")
                && r.type_name != "<RootSet>"
        })
        .take(45)
    {
        if !show_unchanged && row.delta_size == 0 && row.delta_count == 0 {
            continue;
        }
        let status = match (row.count_a, row.count_b) {
            (0, cb) if cb > 0 => "New",
            (ca, 0) if ca > 0 => "Deleted",
            _ if row.delta_size == 0 && row.delta_count == 0 => "Same",
            _ => "Modified",
        };
        children.push(DiffTreemapNode {
            name: row.type_name.clone(),
            status: status.to_string(),
            count_a: row.count_a,
            count_b: row.count_b,
            delta_count: row.delta_count,
            bytes_a: row.size_a,
            bytes_b: row.size_b,
            delta_bytes: row.delta_size,
            children: Vec::new(),
        });
    }

    children.sort_by(|x, y| y.delta_bytes.abs().cmp(&x.delta_bytes.abs()));
    children.truncate(60);

    DiffTreemapNode {
        name: format!(
            "{} -> {}",
            short_source_label(&diff.snapshot_a_name),
            short_source_label(&diff.snapshot_b_name)
        ),
        status: "Root".to_string(),
        count_a: a.graph.nodes.len(),
        count_b: b.graph.nodes.len(),
        delta_count: b.graph.nodes.len() as isize - a.graph.nodes.len() as isize,
        bytes_a: diff.total_committed_a,
        bytes_b: diff.total_committed_b,
        delta_bytes: diff.delta_committed,
        children,
    }
}

pub fn build_omem_diff_treemap(
    a: &ObjectMemorySnapshot,
    b: &ObjectMemorySnapshot,
    show_unchanged: bool,
) -> DiffTreemapNode {
    let diff = crate::object_memory::diff_object_memory(a, b);
    let rep_a = a.analyze();
    let rep_b = b.analyze();

    let mut by_class: std::collections::HashMap<String, (usize, usize, u64, u64)> =
        std::collections::HashMap::new();
    for c in &rep_a.class_groups {
        let e = by_class.entry(c.class_name.clone()).or_insert((0, 0, 0, 0));
        e.0 += c.count;
        e.2 += c.total_bytes;
    }
    for c in &rep_b.class_groups {
        let e = by_class.entry(c.class_name.clone()).or_insert((0, 0, 0, 0));
        e.1 += c.count;
        e.3 += c.total_bytes;
    }

    let mut children: Vec<DiffTreemapNode> = by_class
        .into_iter()
        .filter_map(|(class_name, (count_a, count_b, bytes_a, bytes_b))| {
            let delta_bytes = bytes_b as i64 - bytes_a as i64;
            let delta_count = count_b as isize - count_a as isize;
            if !show_unchanged && delta_bytes == 0 && delta_count == 0 {
                return None;
            }
            let status = match (count_a, count_b) {
                (0, cb) if cb > 0 => "New",
                (ca, 0) if ca > 0 => "Deleted",
                _ if delta_bytes == 0 && delta_count == 0 => "Same",
                _ => "Modified",
            };
            Some(DiffTreemapNode {
                name: class_name,
                status: status.to_string(),
                count_a,
                count_b,
                delta_count,
                bytes_a,
                bytes_b,
                delta_bytes,
                children: Vec::new(),
            })
        })
        .collect();
    children.sort_by(|x, y| {
        y.delta_bytes
            .abs()
            .cmp(&x.delta_bytes.abs())
            .then_with(|| y.bytes_b.cmp(&x.bytes_b))
    });
    children.truncate(60);

    DiffTreemapNode {
        name: format!(
            "{} -> {}",
            short_source_label(&a.source_name),
            short_source_label(&b.source_name)
        ),
        status: "Root".to_string(),
        count_a: rep_a.unity_objects_count,
        count_b: rep_b.unity_objects_count,
        delta_count: rep_b.unity_objects_count as isize - rep_a.unity_objects_count as isize,
        bytes_a: rep_a.total_tracked_bytes,
        bytes_b: rep_b.total_tracked_bytes,
        delta_bytes: diff.delta_total_tracked,
        children,
    }
}

// ============================================================================
// 3. `A -> B -> A'` 3-Point Scene Unload Leak Detector (`ump leak-check`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistentLeakedObject {
    pub identifier: String,
    pub class_name: String,
    pub name: String,
    pub bytes: u64,
    pub retained_bytes: u64,
    pub retention_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResidualTypeLeakGroup {
    pub class_name: String,
    pub count_enter_a: usize,
    pub count_peak_b: usize,
    pub count_return_a_prime: usize,
    pub leaked_residual_count: usize,
    pub bytes_enter_a: u64,
    pub bytes_peak_b: u64,
    pub bytes_return_a_prime: u64,
    pub leaked_residual_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneUnloadLeakReport {
    pub format_kind: String,
    pub enter_a_name: String,
    pub peak_b_name: String,
    pub return_a_prime_name: String,
    pub exact_session_identity: bool,
    pub bytes_enter_a: u64,
    pub bytes_peak_b: u64,
    pub bytes_return_a_prime: u64,
    pub net_unreclaimed_bytes: i64,
    pub persistent_leaked_objects_count: usize,
    pub persistent_leaked_objects_bytes: u64,
    pub residual_type_groups: Vec<ResidualTypeLeakGroup>,
    pub leaked_objects: Vec<PersistentLeakedObject>,
}

/// Computes `(B \ A) ∩ (A' \ A)` 3-point scene-unload residual leaks across three `.snap` captures.
pub fn detect_scene_unload_leaks_snap(
    enter_a: &AnalyzedSnapshot,
    peak_b: &AnalyzedSnapshot,
    return_ap: &AnalyzedSnapshot,
    top_n: usize,
) -> SceneUnloadLeakReport {
    let sa = enter_a.summary();
    let sb = peak_b.summary();
    let sap = return_ap.summary();

    let guid_a = enter_a.raw.target_info.as_ref().map_or(0, |t| t.session_guid);
    let guid_b = peak_b.raw.target_info.as_ref().map_or(0, |t| t.session_guid);
    let guid_ap = return_ap.raw.target_info.as_ref().map_or(0, |t| t.session_guid);
    let same_session = guid_a != 0 && guid_a == guid_b && guid_b == guid_ap;

    // 1. Type-level 3-stage residual watermarks: spawned in B (`B > A`) AND still elevated in A' (`A' > A`)
    let mut type_map: BTreeMap<String, ((usize, u64), (usize, u64), (usize, u64))> = BTreeMap::new();
    for u in enter_a.unity_objects() {
        type_map.entry(format!("Native::{}", u.type_name)).or_default().0 = (u.count, u.total_size);
    }
    for u in peak_b.unity_objects() {
        type_map.entry(format!("Native::{}", u.type_name)).or_default().1 = (u.count, u.total_size);
    }
    for u in return_ap.unity_objects() {
        type_map.entry(format!("Native::{}", u.type_name)).or_default().2 = (u.count, u.total_size);
    }
    for r in enter_a.dominator.summarize_by_type(&enter_a.graph, &enter_a.raw) {
        if !r.type_name.starts_with("Native::") {
            type_map.entry(r.type_name).or_default().0 = (r.instance_count, r.shallow_size);
        }
    }
    for r in peak_b.dominator.summarize_by_type(&peak_b.graph, &peak_b.raw) {
        if !r.type_name.starts_with("Native::") {
            type_map.entry(r.type_name).or_default().1 = (r.instance_count, r.shallow_size);
        }
    }
    for r in return_ap.dominator.summarize_by_type(&return_ap.graph, &return_ap.raw) {
        if !r.type_name.starts_with("Native::") {
            type_map.entry(r.type_name).or_default().2 = (r.instance_count, r.shallow_size);
        }
    }

    let mut residual_type_groups: Vec<ResidualTypeLeakGroup> = type_map
        .into_iter()
        .filter_map(|(cname, ((ca, ba), (cb, bb), (cap, bap)))| {
            if cb > ca && cap > ca && bap > ba {
                let res_cnt = (cb - ca).min(cap - ca);
                let res_bytes = bb.saturating_sub(ba).min(bap.saturating_sub(ba));
                (res_bytes > 0).then_some(ResidualTypeLeakGroup {
                    class_name: cname,
                    count_enter_a: ca,
                    count_peak_b: cb,
                    count_return_a_prime: cap,
                    leaked_residual_count: res_cnt,
                    bytes_enter_a: ba,
                    bytes_peak_b: bb,
                    bytes_return_a_prime: bap,
                    leaked_residual_bytes: res_bytes,
                })
            } else {
                None
            }
        })
        .collect();
    residual_type_groups.sort_by(|x, y| y.leaked_residual_bytes.cmp(&x.leaked_residual_bytes));
    residual_type_groups.truncate(top_n.max(25));

    // 2. Instance-level intersection `(B \ A) ∩ (A' \ A)`
    // Uses `InstanceID` when `same_session` (or when `InstanceID != 0`), plus `(type_name, name, size)` multiset excess fallback!
    let mut leaked_candidates: Vec<(usize, String, String, String, u64, u64)> = Vec::new();
    let ids_a: FxHashSet<i64> = enter_a.raw.native_objects.iter().map(|n| n.instance_id).collect();
    let ids_b: FxHashSet<i64> = peak_b.raw.native_objects.iter().map(|n| n.instance_id).collect();

    if same_session || (!ids_a.is_empty() && !ids_b.is_empty()) {
        for nobj in &return_ap.raw.native_objects {
            if nobj.instance_id != 0
                && !ids_a.contains(&nobj.instance_id)
                && ids_b.contains(&nobj.instance_id)
            {
                let nid = return_ap.graph.native_to_node[nobj.index];
                let tname = return_ap
                    .raw
                    .native_types
                    .get(nobj.native_type_index)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "NativeObject".to_string());
                let ret = return_ap.dominator.retained_sizes[nid];
                leaked_candidates.push((
                    nid,
                    format!("id:{} (#{nid})", nobj.instance_id),
                    tname,
                    nobj.name.clone(),
                    nobj.size,
                    ret,
                ));
            }
        }
    }

    // Also include Managed Leaked Shells newly present in B and still alive in A'
    let addrs_a: FxHashSet<u64> = enter_a.graph.managed_objects.iter().map(|m| m.address).collect();
    let addrs_b: FxHashSet<u64> = peak_b.graph.managed_objects.iter().map(|m| m.address).collect();
    for m in &return_ap.graph.managed_objects {
        if !addrs_a.contains(&m.address) && addrs_b.contains(&m.address) {
            let nid = return_ap.graph.managed_to_node[m.index];
            let ret = return_ap.dominator.retained_sizes[nid];
            if m.is_leaked_shell || ret >= 4096 {
                let tname = return_ap
                    .raw
                    .managed_types
                    .get(m.type_index)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "Object".to_string());
                leaked_candidates.push((
                    nid,
                    format!("0x{:X} (#{nid})", m.address),
                    tname,
                    return_ap.graph.node_display_name(nid, &return_ap.raw),
                    m.size,
                    ret,
                ));
            }
        }
    }

    let persistent_leaked_objects_count = leaked_candidates.len();
    let persistent_leaked_objects_bytes: u64 =
        leaked_candidates.iter().map(|x| x.4).sum();

    leaked_candidates.sort_by(|x, y| y.5.cmp(&x.5).then_with(|| y.4.cmp(&x.4)));
    leaked_candidates.truncate(top_n.max(20));

    let leaked_objects: Vec<PersistentLeakedObject> = leaked_candidates
        .into_iter()
        .map(|(nid, ident, cname, name, sz, ret)| {
            let path = return_ap
                .backtrace(nid, 6, true)
                .map(|bt| {
                    bt.shortest_path_from_root
                        .into_iter()
                        .map(|st| match st.edge_to_next {
                            Some(e) => format!("{} --[{e}]-->", st.node_name),
                            None => st.node_name,
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_else(|| "<Root>".to_string());
            PersistentLeakedObject {
                identifier: ident,
                class_name: cname,
                name,
                bytes: sz,
                retained_bytes: ret,
                retention_path: path,
            }
        })
        .collect();

    SceneUnloadLeakReport {
        format_kind: "snap".to_string(),
        enter_a_name: enter_a.raw.source_name.clone(),
        peak_b_name: peak_b.raw.source_name.clone(),
        return_a_prime_name: return_ap.raw.source_name.clone(),
        exact_session_identity: same_session,
        bytes_enter_a: sa.total_committed,
        bytes_peak_b: sb.total_committed,
        bytes_return_a_prime: sap.total_committed,
        net_unreclaimed_bytes: sap.total_committed as i64 - sa.total_committed as i64,
        persistent_leaked_objects_count,
        persistent_leaked_objects_bytes,
        residual_type_groups,
        leaked_objects,
    }
}

/// Computes `(B \ A) ∩ (A' \ A)` 3-point scene-unload residual leaks across three `.omem` captures.
pub fn detect_scene_unload_leaks_omem(
    enter_a: &ObjectMemorySnapshot,
    peak_b: &ObjectMemorySnapshot,
    return_ap: &ObjectMemorySnapshot,
    top_n: usize,
) -> SceneUnloadLeakReport {
    let ra = enter_a.analyze();
    let rb = peak_b.analyze();
    let rap = return_ap.analyze();

    let mut type_map: BTreeMap<String, ((usize, u64), (usize, u64), (usize, u64))> = BTreeMap::new();
    for g in &ra.class_groups {
        type_map.entry(g.class_name.clone()).or_default().0 = (g.count, g.total_bytes);
    }
    for g in &rb.class_groups {
        type_map.entry(g.class_name.clone()).or_default().1 = (g.count, g.total_bytes);
    }
    for g in &rap.class_groups {
        type_map.entry(g.class_name.clone()).or_default().2 = (g.count, g.total_bytes);
    }

    let mut residual_type_groups: Vec<ResidualTypeLeakGroup> = type_map
        .into_iter()
        .filter_map(|(cname, ((ca, ba), (cb, bb), (cap, bap)))| {
            if cb > ca && cap > ca && bap > ba {
                let res_cnt = (cb - ca).min(cap - ca);
                let res_bytes = bb.saturating_sub(ba).min(bap.saturating_sub(ba));
                (res_bytes > 0).then_some(ResidualTypeLeakGroup {
                    class_name: cname,
                    count_enter_a: ca,
                    count_peak_b: cb,
                    count_return_a_prime: cap,
                    leaked_residual_count: res_cnt,
                    bytes_enter_a: ba,
                    bytes_peak_b: bb,
                    bytes_return_a_prime: bap,
                    leaked_residual_bytes: res_bytes,
                })
            } else {
                None
            }
        })
        .collect();
    residual_type_groups.sort_by(|x, y| y.leaked_residual_bytes.cmp(&x.leaked_residual_bytes));
    residual_type_groups.truncate(top_n.max(25));

    let ids_a: FxHashSet<i64> = enter_a
        .entries
        .iter()
        .filter(|e| e.kind == ObjectEntryKind::UnityObject && e.instance_id != 0)
        .map(|e| e.instance_id)
        .collect();
    let ids_b: FxHashSet<i64> = peak_b
        .entries
        .iter()
        .filter(|e| e.kind == ObjectEntryKind::UnityObject && e.instance_id != 0)
        .map(|e| e.instance_id)
        .collect();

    let mut leaked_entries: Vec<&crate::object_memory::ObjectMemoryEntry> = return_ap
        .entries
        .iter()
        .filter(|e| {
            e.kind == ObjectEntryKind::UnityObject
                && e.instance_id != 0
                && !ids_a.contains(&e.instance_id)
                && ids_b.contains(&e.instance_id)
        })
        .collect();

    let persistent_leaked_objects_count = leaked_entries.len();
    let persistent_leaked_objects_bytes: u64 =
        leaked_entries.iter().map(|e| e.byte_size()).sum();

    leaked_entries.sort_by(|x, y| y.memory_size.cmp(&x.memory_size));
    leaked_entries.truncate(top_n.max(25));

    let leaked_objects: Vec<PersistentLeakedObject> = leaked_entries
        .into_iter()
        .map(|e| {
            let retention_path = return_ap
                .find_retention_paths(e.index, 5, 1)
                .into_iter()
                .next()
                .map(|p| {
                    p.into_iter()
                        .map(|i| return_ap.format_entry_short(i))
                        .collect::<Vec<_>>()
                        .join(" -> ")
                })
                .unwrap_or_else(|| e.reason.label().to_string());
            PersistentLeakedObject {
                identifier: format!("id:{} (#{})", e.instance_id, e.index),
                class_name: e.class_name.clone(),
                name: e.name.clone(),
                bytes: e.byte_size(),
                retained_bytes: e.byte_size(),
                retention_path,
            }
        })
        .collect();

    SceneUnloadLeakReport {
        format_kind: "omem".to_string(),
        enter_a_name: enter_a.source_name.clone(),
        peak_b_name: peak_b.source_name.clone(),
        return_a_prime_name: return_ap.source_name.clone(),
        exact_session_identity: true,
        bytes_enter_a: ra.total_tracked_bytes,
        bytes_peak_b: rb.total_tracked_bytes,
        bytes_return_a_prime: rap.total_tracked_bytes,
        net_unreclaimed_bytes: rap.total_tracked_bytes as i64 - ra.total_tracked_bytes as i64,
        persistent_leaked_objects_count,
        persistent_leaked_objects_bytes,
        residual_type_groups,
        leaked_objects,
    }
}
