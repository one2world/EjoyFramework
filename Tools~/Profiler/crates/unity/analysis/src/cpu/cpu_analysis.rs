use crate::profiler::{
    builtin_category_name, is_marker_wait, CompletedSample, CpuProfileSession, ProfilerFrame,
};
use anyhow::{bail, Result};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[path = "cpu_detail.rs"]
mod detail;
pub use detail::*;

/// Multi-dimensional query & slicing filter matching Unity `Profile Analyzer` + `pprof`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CpuQueryFilter {
    /// Inclusive starting `frame_index` (`None` = from first frame)
    pub frame_start: Option<u32>,
    /// Inclusive ending `frame_index` (`None` = to last frame)
    pub frame_end: Option<u32>,
    /// Case-insensitive substring filter on thread name or group (`"Main"`, `"Render"`, `"Worker"`)
    pub thread_filter: Option<String>,
    /// Case-insensitive substring filter on category name (`"Scripts"`, `"Render"`, `"UI"`)
    pub category_filter: Option<String>,
    /// Scope analysis only to descendants beneath this ancestor marker (`"PlayerLoop"`, `"BehaviourUpdate"`)
    pub parent_marker: Option<String>,
    /// Case-insensitive substring filter on marker name
    pub include_marker: Option<String>,
    /// Exclude markers matching any of these case-insensitive substrings
    pub exclude_markers: Vec<String>,
    /// Strip idle/sync wait markers (`WaitForTargetFPS`, `Semaphore.WaitForSignal`) and `Profiler.*` overhead
    pub exclude_wait_and_overhead: bool,
    /// Optional stack depth cap
    pub max_depth: Option<usize>,
    /// Maximum rows returned in ranked tables
    pub top_n: usize,
}

impl Default for CpuQueryFilter {
    fn default() -> Self {
        Self {
            frame_start: None,
            frame_end: None,
            thread_filter: None,
            category_filter: None,
            parent_marker: None,
            include_marker: None,
            exclude_markers: Vec::new(),
            exclude_wait_and_overhead: true,
            max_depth: None,
            top_n: 120,
        }
    }
}

impl CpuQueryFilter {
    /// Parses a frame range token such as `"30..60"`, `"30-60"`, `"30..=60"`, or single frame `"42"`.
    pub fn parse_frame_range(spec: &str) -> Result<(u32, u32)> {
        let s = spec.trim();
        if let Some((a, b)) = s
            .split_once("..=")
            .or_else(|| s.split_once(".."))
            .or_else(|| s.split_once('-'))
            .or_else(|| s.split_once(':'))
        {
            let start: u32 = a.trim().parse()?;
            let end: u32 = b.trim().parse()?;
            if end < start {
                bail!("Invalid frame range '{s}': end ({end}) < start ({start})");
            }
            Ok((start, end))
        } else {
            let single: u32 = s.parse()?;
            Ok((single, single))
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistogramBucket {
    pub range_start_ms: f64,
    pub range_end_ms: f64,
    pub count: usize,
    pub percentage: f64,
    pub sample_frames: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameTimelinePoint {
    pub frame_index: u32,
    pub frame_ms: f64,
    pub main_busy_ms: f64,
    pub main_wait_ms: f64,
    pub render_busy_ms: f64,
    pub worker_busy_ms: f64,
    pub gc_alloc_bytes: u64,
    pub is_jank: bool,
    pub is_big_jank: bool,
    pub has_gc_collect: bool,
}

/// Complete multi-frame statistical & smoothness metrics (`Profile Analyzer` Box-Plot + `PerfDog` Jank/1% Low).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameDistributionStats {
    pub frame_count: usize,
    pub frame_start_index: u32,
    pub frame_end_index: u32,
    pub total_duration_ms: f64,
    pub target_interval_ms: f64,
    pub min_ms: f64,
    pub q1_ms: f64,
    pub median_ms: f64,
    pub mean_ms: f64,
    pub q3_ms: f64,
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub max_frame_index: u32,
    pub iqr_ms: f64,
    pub std_dev_ms: f64,
    pub avg_fps: f64,
    pub low_1pct_fps: f64,
    pub low_0_1pct_fps: f64,
    pub jank_count: usize,
    pub big_jank_count: usize,
    pub jank_per_10min: f64,
    pub stutter_time_pct: f64,
    pub jank_frames: Vec<u32>,
    pub big_jank_frames: Vec<u32>,
    pub gc_spike_frames: Vec<u32>,
    pub histogram: Vec<HistogramBucket>,
    pub timeline: Vec<FrameTimelinePoint>,
}

/// Unity `Profile Analyzer` per-marker statistical distribution across the selected frame range.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkerStatisticalRow {
    pub marker_id: u32,
    pub marker_name: String,
    pub category_name: String,
    pub is_wait: bool,
    pub is_overhead: bool,
    pub active_frames: usize,
    pub count_total: usize,
    pub count_mean: f64,
    pub total_ms: f64,
    pub mean_ms: f64,
    pub median_ms: f64,
    pub min_ms: f64,
    pub q1_ms: f64,
    pub q3_ms: f64,
    pub max_ms: f64,
    pub iqr_ms: f64,
    pub at_median_frame_ms: f64,
    pub max_frame_index: u32,
    pub self_total_ms: f64,
    pub self_mean_ms: f64,
    pub self_median_ms: f64,
    pub self_max_ms: f64,
    pub gc_alloc_bytes: u64,
}

/// Hierarchical Flamegraph node (used for both `Left-Heavy` Top-Down and `Inverted` Bottom-Up trees).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlameTreeNode {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<u32>,
    pub category: String,
    pub total_ms: f64,
    pub self_ms: f64,
    pub avg_frame_ms: f64,
    pub self_avg_frame_ms: f64,
    pub calls: usize,
    pub gc_alloc_bytes: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<FlameTreeNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandwichPeerRow {
    pub marker_name: String,
    pub category_name: String,
    pub calls: usize,
    pub total_ms: f64,
    pub self_ms: f64,
    pub share_pct: f64,
    pub gc_alloc_bytes: u64,
}

/// Speedscope / Firefox Profiler `Sandwich View` (Callers above + Focus Marker + Callees below).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandwichReport {
    pub focus_query: String,
    pub matched_markers: Vec<String>,
    pub frame_count: usize,
    pub total_ms: f64,
    pub self_ms: f64,
    pub avg_total_ms_per_frame: f64,
    pub avg_self_ms_per_frame: f64,
    pub calls: usize,
    pub gc_alloc_bytes: u64,
    pub callers: Vec<SandwichPeerRow>,
    pub callees: Vec<SandwichPeerRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelineSpan {
    pub frame_index: u32,
    pub sample_index: usize,
    pub marker_id: u32,
    pub start_ms: f64,
    pub duration_ms: f64,
    pub self_ms: f64,
    pub depth: u16,
    pub marker_name: String,
    pub category: String,
    pub is_wait: bool,
    pub gc_alloc_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_object: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelineThreadLane {
    pub thread_id: u64,
    /// Decimal identifier avoids precision loss in JavaScript for 64-bit thread IDs.
    pub thread_key: String,
    pub thread_name: String,
    pub group_name: String,
    pub max_depth: u16,
    pub busy_ms: f64,
    pub wait_ms: f64,
    pub spans: Vec<TimelineSpan>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameBoundaryTick {
    pub frame_index: u32,
    pub start_ms: f64,
    pub duration_ms: f64,
}

/// Multi-thread chronological `Time-Order` swimlanes for Canvas flame-chart rendering.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelineSwimlaneReport {
    pub frame_start: u32,
    pub frame_end: u32,
    pub total_duration_ms: f64,
    pub frame_boundaries: Vec<FrameBoundaryTick>,
    pub lanes: Vec<TimelineThreadLane>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CounterTimeSeries {
    pub marker_id: u32,
    pub name: String,
    pub category: String,
    pub min_value: f64,
    pub max_value: f64,
    pub avg_value: f64,
    pub points: Vec<(u32, f64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeepCpuAnalysisReport {
    pub source_name: String,
    pub unity_version: Option<String>,
    pub platform: String,
    pub filter: CpuQueryFilter,
    pub distribution: FrameDistributionStats,
    pub markers_by_self: Vec<MarkerStatisticalRow>,
    pub markers_by_total: Vec<MarkerStatisticalRow>,
    pub left_heavy_flamegraph: FlameTreeNode,
    pub inverted_hierarchy: Vec<FlameTreeNode>,
    pub counters: Vec<CounterTimeSeries>,
}

#[inline]
pub(crate) fn quantile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

pub(crate) fn marker_meta<'a>(
    session: &'a CpuProfileSession,
    marker_id: u32,
) -> (&'a str, String, bool, bool) {
    if let Some(m) = session.markers.get(&marker_id) {
        let cat = session
            .categories
            .get(&m.category_id)
            .map(|c| c.name.clone())
            .or_else(|| builtin_category_name(m.category_id).map(|s| s.to_string()))
            .unwrap_or_else(|| format!("Cat#{}", m.category_id));
        let wait = is_marker_wait(Some(m), &session.categories);
        let overhead = cat == "Overhead" || m.name.starts_with("Profiler.");
        (m.name.as_str(), cat, wait, overhead)
    } else {
        ("UnknownMarker", "Unknown".to_string(), false, false)
    }
}

pub(crate) fn select_frames_by_bounds<'a>(
    session: &'a CpuProfileSession,
    frame_start: Option<u32>,
    frame_end: Option<u32>,
) -> Vec<&'a ProfilerFrame> {
    if session.frames.is_empty() {
        return Vec::new();
    }
    let direct: Vec<&'a ProfilerFrame> = session
        .frames
        .iter()
        .filter(|f| {
            frame_start.map_or(true, |s| f.frame_index >= s)
                && frame_end.map_or(true, |e| f.frame_index <= e)
        })
        .collect();
    if !direct.is_empty() {
        return direct;
    }

    // Fallback: when Unity's `Time.frameCount` (`frame_index`) is e.g. `100..124` or `4320560..4320648`
    // and the user passed relative 0/1-based ordinals like `1..40`, slice by ordinal position!
    let first_fidx = session.frames[0].frame_index;
    if frame_end.unwrap_or(0) < first_fidx {
        let len = session.frames.len();
        let lo = frame_start.unwrap_or(0).saturating_sub(1) as usize;
        let hi = frame_end
            .map(|e| (e as usize).min(len).saturating_sub(1))
            .unwrap_or(len - 1);
        if lo < len && lo <= hi {
            return session.frames[lo..=hi].iter().collect();
        }
    }
    direct
}

pub(crate) fn select_frames<'a>(
    session: &'a CpuProfileSession,
    filter: &CpuQueryFilter,
) -> Vec<&'a ProfilerFrame> {
    select_frames_by_bounds(session, filter.frame_start, filter.frame_end)
}

pub(crate) fn thread_matches(
    session: &CpuProfileSession,
    tid: u64,
    thread_filter: Option<&str>,
) -> bool {
    let Some(tf) = thread_filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let tf_low = tf.to_lowercase();
    let label = if let Some(t) = session.threads.get(&tid) {
        t.full_name().to_lowercase()
    } else if tid == session.header.main_thread_id {
        "main thread".to_string()
    } else {
        format!("thread 0x{tid:x}")
    };
    label.contains(&tf_low)
}

pub fn compute_frame_distribution(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
) -> FrameDistributionStats {
    if frames.is_empty() {
        return FrameDistributionStats {
            frame_count: 0,
            frame_start_index: 0,
            frame_end_index: 0,
            total_duration_ms: 0.0,
            target_interval_ms: 16.67,
            min_ms: 0.0,
            q1_ms: 0.0,
            median_ms: 0.0,
            mean_ms: 0.0,
            q3_ms: 0.0,
            p90_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            max_ms: 0.0,
            max_frame_index: 0,
            iqr_ms: 0.0,
            std_dev_ms: 0.0,
            avg_fps: 0.0,
            low_1pct_fps: 0.0,
            low_0_1pct_fps: 0.0,
            jank_count: 0,
            big_jank_count: 0,
            jank_per_10min: 0.0,
            stutter_time_pct: 0.0,
            jank_frames: Vec::new(),
            big_jank_frames: Vec::new(),
            gc_spike_frames: Vec::new(),
            histogram: Vec::new(),
            timeline: Vec::new(),
        };
    }

    let n = frames.len();
    let frame_start_index = frames.first().unwrap().frame_index;
    let frame_end_index = frames.last().unwrap().frame_index;

    let mut sorted_ms: Vec<f64> = frames.iter().map(|f| f.frame_ms()).collect();
    let total_duration_ms: f64 = sorted_ms.iter().sum();
    let mean_ms = total_duration_ms / n as f64;
    sorted_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let min_ms = sorted_ms[0];
    let q1_ms = quantile_sorted(&sorted_ms, 0.25);
    let median_ms = quantile_sorted(&sorted_ms, 0.50);
    let q3_ms = quantile_sorted(&sorted_ms, 0.75);
    let p90_ms = quantile_sorted(&sorted_ms, 0.90);
    let p95_ms = quantile_sorted(&sorted_ms, 0.95);
    let p99_ms = quantile_sorted(&sorted_ms, 0.99);
    let max_ms = *sorted_ms.last().unwrap();
    let iqr_ms = (q3_ms - q1_ms).max(0.0);

    let variance = sorted_ms
        .iter()
        .map(|&x| {
            let d = x - mean_ms;
            d * d
        })
        .sum::<f64>()
        / n as f64;
    let std_dev_ms = variance.sqrt();

    let (max_frame_index, _) = frames
        .iter()
        .max_by_key(|f| f.duration_ns)
        .map(|f| (f.frame_index, f.frame_ms()))
        .unwrap_or((0, 0.0));

    let avg_fps = if mean_ms > 0.001 { 1000.0 / mean_ms } else { 0.0 };

    // 1% Low FPS & 0.1% Low FPS: average FPS of the slowest 1% / 0.1% frames
    let k_1pct = ((n as f64 * 0.01).ceil() as usize).clamp(1, n);
    let avg_slow_1pct = sorted_ms[n - k_1pct..].iter().sum::<f64>() / k_1pct as f64;
    let low_1pct_fps = if avg_slow_1pct > 0.001 {
        1000.0 / avg_slow_1pct
    } else {
        0.0
    };

    let k_0_1pct = ((n as f64 * 0.001).ceil() as usize).clamp(1, n);
    let avg_slow_0_1pct = sorted_ms[n - k_0_1pct..].iter().sum::<f64>() / k_0_1pct as f64;
    let low_0_1pct_fps = if avg_slow_0_1pct > 0.001 {
        1000.0 / avg_slow_0_1pct
    } else {
        0.0
    };

    // Infer target VSync interval (120Hz = 8.33ms, 60Hz = 16.67ms, 30Hz = 33.33ms)
    let target_interval_ms = if median_ms <= 10.5 {
        8.333
    } else if median_ms <= 22.0 {
        16.667
    } else if median_ms <= 42.0 {
        33.333
    } else {
        median_ms
    };

    // Detect GC.Collect markers
    let gc_collect_ids: rustc_hash::FxHashSet<u32> = session
        .markers
        .values()
        .filter(|m| m.name.contains("GC.Collect") || m.name == "GarbageCollector.CollectIncremental")
        .map(|m| m.id)
        .collect();

    // PerfDog-aligned Jank & BigJank detection across consecutive frames
    let mut jank_frames = Vec::new();
    let mut big_jank_frames = Vec::new();
    let mut gc_spike_frames = Vec::new();
    let mut stutter_duration_ms = 0.0;
    let mut timeline = Vec::with_capacity(n);

    for (i, f) in frames.iter().enumerate() {
        let fms = f.frame_ms();
        let prev3_avg = if i >= 3 {
            (frames[i - 1].frame_ms() + frames[i - 2].frame_ms() + frames[i - 3].frame_ms()) / 3.0
        } else if i > 0 {
            frames[..i].iter().map(|pf| pf.frame_ms()).sum::<f64>() / i as f64
        } else {
            median_ms
        };

        let is_jank = fms > prev3_avg * 2.0 && fms > (target_interval_ms * 2.0).max(33.34);
        let is_big_jank = is_jank && fms > 125.0;
        if is_jank {
            jank_frames.push(f.frame_index);
            stutter_duration_ms += fms;
        }
        if is_big_jank {
            big_jank_frames.push(f.frame_index);
        }

        let has_gc_collect = f.threads.values().any(|ts| {
            ts.samples
                .iter()
                .any(|s| gc_collect_ids.contains(&s.marker_id))
        });
        if has_gc_collect || f.gc_alloc_bytes >= 8192 {
            gc_spike_frames.push(f.frame_index);
        }

        timeline.push(FrameTimelinePoint {
            frame_index: f.frame_index,
            frame_ms: fms,
            main_busy_ms: f.main_thread_busy_ns as f64 / 1_000_000.0,
            main_wait_ms: f.main_thread_wait_ns as f64 / 1_000_000.0,
            render_busy_ms: f.render_thread_busy_ns as f64 / 1_000_000.0,
            worker_busy_ms: f.worker_threads_busy_ns as f64 / 1_000_000.0,
            gc_alloc_bytes: f.gc_alloc_bytes,
            is_jank,
            is_big_jank,
            has_gc_collect,
        });
    }

    let jank_count = jank_frames.len();
    let big_jank_count = big_jank_frames.len();
    let jank_per_10min = if total_duration_ms > 0.0 {
        (jank_count as f64) * 600_000.0 / total_duration_ms
    } else {
        0.0
    };
    let stutter_time_pct = if total_duration_ms > 0.0 {
        (stutter_duration_ms / total_duration_ms) * 100.0
    } else {
        0.0
    };

    // Build 12-bucket adaptive histogram
    let bucket_count = 12usize;
    let lo = (min_ms * 0.98).max(0.0);
    let hi = if (max_ms - lo).abs() < 0.05 {
        lo + 1.0
    } else {
        max_ms * 1.001
    };
    let step = (hi - lo) / bucket_count as f64;
    let mut buckets: Vec<HistogramBucket> = (0..bucket_count)
        .map(|bi| HistogramBucket {
            range_start_ms: lo + bi as f64 * step,
            range_end_ms: lo + (bi + 1) as f64 * step,
            count: 0,
            percentage: 0.0,
            sample_frames: Vec::new(),
        })
        .collect();

    for f in frames {
        let fms = f.frame_ms();
        let bi = (((fms - lo) / step).floor() as isize).clamp(0, (bucket_count - 1) as isize) as usize;
        buckets[bi].count += 1;
        if buckets[bi].sample_frames.len() < 8 {
            buckets[bi].sample_frames.push(f.frame_index);
        }
    }
    for b in &mut buckets {
        b.percentage = (b.count as f64 / n as f64) * 100.0;
    }

    FrameDistributionStats {
        frame_count: n,
        frame_start_index,
        frame_end_index,
        total_duration_ms,
        target_interval_ms,
        min_ms,
        q1_ms,
        median_ms,
        mean_ms,
        q3_ms,
        p90_ms,
        p95_ms,
        p99_ms,
        max_ms,
        max_frame_index,
        iqr_ms,
        std_dev_ms,
        avg_fps,
        low_1pct_fps,
        low_0_1pct_fps,
        jank_count,
        big_jank_count,
        jank_per_10min,
        stutter_time_pct,
        jank_frames,
        big_jank_frames,
        gc_spike_frames,
        histogram: buckets,
        timeline,
    }
}

/// Visits every sample in pre-order (`parent` before `children`) with its active call-path stack!
fn for_each_filtered_sample<'a, F>(
    session: &'a CpuProfileSession,
    frames: &[&'a ProfilerFrame],
    filter: &CpuQueryFilter,
    mut visitor: F,
) where
    F: FnMut(usize, u32, u64, &[u32], &'a CompletedSample),
{
    let parent_q = filter
        .parent_marker
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let inc_q = filter
        .include_marker
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let cat_q = filter
        .category_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let exc_qs: Vec<String> = filter
        .exclude_markers
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    for (frame_pos, f) in frames.iter().enumerate() {
        for (&tid, ts) in &f.threads {
            if !thread_matches(session, tid, filter.thread_filter.as_deref()) {
                continue;
            }
            let mut stack_ids: Vec<u32> = Vec::with_capacity(24);
            for s in ts.samples.iter().rev() {
                let d = s.depth as usize;
                if let Some(md) = filter.max_depth {
                    if d > md {
                        continue;
                    }
                }
                if d <= stack_ids.len() {
                    stack_ids.truncate(d);
                }
                stack_ids.push(s.marker_id);

                let (mname, cname, is_wait, is_overhead) = marker_meta(session, s.marker_id);
                if filter.exclude_wait_and_overhead && (is_wait || is_overhead) {
                    continue;
                }
                if let Some(ref pq) = parent_q {
                    let has_anc = stack_ids[..stack_ids.len().saturating_sub(1)]
                        .iter()
                        .any(|&anc_id| {
                            session
                                .markers
                                .get(&anc_id)
                                .map_or(false, |m| m.name.to_lowercase().contains(pq))
                        });
                    if !has_anc {
                        continue;
                    }
                }
                if let Some(ref cq) = cat_q {
                    if !cname.to_lowercase().contains(cq) {
                        continue;
                    }
                }
                let mname_low = mname.to_lowercase();
                if let Some(ref iq) = inc_q {
                    if !mname_low.contains(iq) {
                        continue;
                    }
                }
                if exc_qs.iter().any(|eq| mname_low.contains(eq)) {
                    continue;
                }

                visitor(frame_pos, f.frame_index, tid, &stack_ids, s);
            }
        }
    }
}

#[derive(Default)]
struct PerMarkerFrameAcc {
    /// Map `frame_pos -> (total_ns, self_ns, calls, gc_bytes)`
    by_frame: FxHashMap<usize, (u64, u64, usize, u64)>,
}

/// Computes `Profile Analyzer`-grade per-marker statistics across `frames`.
pub fn compute_marker_statistics(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
    filter: &CpuQueryFilter,
) -> Vec<MarkerStatisticalRow> {
    let n_frames = frames.len();
    if n_frames == 0 {
        return Vec::new();
    }

    // Identify the median frame position so we can populate `at_median_frame_ms`
    let mut idx_by_dur: Vec<(usize, u64)> = frames
        .iter()
        .enumerate()
        .map(|(i, f)| (i, f.duration_ns))
        .collect();
    idx_by_dur.sort_by_key(|&(_, d)| d);
    let median_frame_pos = idx_by_dur[n_frames / 2].0;

    let mut acc: FxHashMap<u32, PerMarkerFrameAcc> = FxHashMap::default();
    for_each_filtered_sample(session, frames, filter, |fpos, _fidx, _tid, stack, s| {
        let entry = acc
            .entry(s.marker_id)
            .or_default()
            .by_frame
            .entry(fpos)
            .or_insert((0, 0, 0, 0));
        // Avoid double-counting recursive marker_id in `total_ns`: only add `duration_ns` if `s.marker_id` is not already in ancestors!
        let is_recursive = stack[..stack.len().saturating_sub(1)].contains(&s.marker_id);
        if !is_recursive {
            entry.0 = entry.0.saturating_add(s.duration_ns);
        }
        entry.1 = entry.1.saturating_add(s.self_ns());
        entry.2 += 1;
        entry.3 = entry.3.saturating_add(s.gc_alloc_bytes);
    });

    let mut rows = Vec::with_capacity(acc.len());
    let mut tot_series = vec![0.0f64; n_frames];
    let mut self_series = vec![0.0f64; n_frames];

    for (mid, macc) in acc {
        let (mname, cname, is_wait, is_overhead) = marker_meta(session, mid);
        tot_series.fill(0.0);
        self_series.fill(0.0);

        let mut active_frames = 0usize;
        let mut count_total = 0usize;
        let mut total_ns_sum = 0u64;
        let mut self_ns_sum = 0u64;
        let mut gc_alloc_bytes = 0u64;
        let mut max_ns = 0u64;
        let mut max_frame_index = frames[0].frame_index;

        for (&fpos, &(tns, sns, calls, gcb)) in &macc.by_frame {
            active_frames += 1;
            count_total += calls;
            total_ns_sum = total_ns_sum.saturating_add(tns);
            self_ns_sum = self_ns_sum.saturating_add(sns);
            gc_alloc_bytes = gc_alloc_bytes.saturating_add(gcb);
            tot_series[fpos] = tns as f64 / 1_000_000.0;
            self_series[fpos] = sns as f64 / 1_000_000.0;
            if tns >= max_ns {
                max_ns = tns;
                max_frame_index = frames[fpos].frame_index;
            }
        }

        let at_median_frame_ms = tot_series[median_frame_pos];
        tot_series.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        self_series.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

        let total_ms = total_ns_sum as f64 / 1_000_000.0;
        let self_total_ms = self_ns_sum as f64 / 1_000_000.0;
        let q1_ms = quantile_sorted(&tot_series, 0.25);
        let q3_ms = quantile_sorted(&tot_series, 0.75);

        rows.push(MarkerStatisticalRow {
            marker_id: mid,
            marker_name: mname.to_string(),
            category_name: cname,
            is_wait,
            is_overhead,
            active_frames,
            count_total,
            count_mean: count_total as f64 / n_frames as f64,
            total_ms,
            mean_ms: total_ms / n_frames as f64,
            median_ms: quantile_sorted(&tot_series, 0.50),
            min_ms: tot_series[0],
            q1_ms,
            q3_ms,
            max_ms: *tot_series.last().unwrap(),
            iqr_ms: (q3_ms - q1_ms).max(0.0),
            at_median_frame_ms,
            max_frame_index,
            self_total_ms,
            self_mean_ms: self_total_ms / n_frames as f64,
            self_median_ms: quantile_sorted(&self_series, 0.50),
            self_max_ms: *self_series.last().unwrap(),
            gc_alloc_bytes,
        });
    }

    rows
}

#[derive(Default)]
struct RawTrieNode {
    marker_id: u32,
    total_ns: u64,
    self_ns: u64,
    calls: usize,
    gc_bytes: u64,
    children: FxHashMap<u32, RawTrieNode>,
}

fn trie_to_flame(
    session: &CpuProfileSession,
    node: RawTrieNode,
    n_frames: usize,
    max_children: usize,
    recompute_from_kept_work: bool,
) -> FlameTreeNode {
    let (mname, cname, _, _) = marker_meta(session, node.marker_id);
    let mut children: Vec<FlameTreeNode> = node
        .children
        .into_values()
        .map(|ch| trie_to_flame(session, ch, n_frames, max_children, recompute_from_kept_work))
        .collect();
    children.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let full_children_sum_ms: f64 = children.iter().map(|c| c.total_ms).sum();
    if children.len() > max_children {
        children.truncate(max_children);
    }
    let self_ms = node.self_ns as f64 / 1_000_000.0;
    let total_ms = if recompute_from_kept_work {
        self_ms + full_children_sum_ms
    } else {
        (node.total_ns as f64 / 1_000_000.0).max(full_children_sum_ms)
    };
    let nf = n_frames.max(1) as f64;
    FlameTreeNode {
        name: mname.to_string(),
        marker_id: Some(node.marker_id),
        path: Vec::new(),
        category: cname,
        total_ms,
        self_ms,
        avg_frame_ms: total_ms / nf,
        self_avg_frame_ms: self_ms / nf,
        calls: node.calls,
        gc_alloc_bytes: node.gc_bytes,
        children,
    }
}

/// Builds a `Left-Heavy` Top-Down aggregated Flamegraph tree over `frames`.
pub fn build_left_heavy_flamegraph(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
    filter: &CpuQueryFilter,
    max_depth: usize,
) -> FlameTreeNode {
    let mut roots_by_thread: FxHashMap<u64, FxHashMap<u32, RawTrieNode>> = FxHashMap::default();
    let mut root_gc = 0u64;
    let recompute_from_kept_work = filter.exclude_wait_and_overhead
        || filter
            .category_filter
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());

    // For Left-Heavy flamegraph, respect thread/frame/parent filters and optionally strip wait/overhead leaves
    for f in frames {
        for (&tid, ts) in &f.threads {
            if !thread_matches(session, tid, filter.thread_filter.as_deref()) {
                continue;
            }
            let thread_roots = roots_by_thread.entry(tid).or_default();
            let mut stack_ids: Vec<u32> = Vec::with_capacity(24);
            for s in ts.samples.iter().rev() {
                let d = s.depth as usize;
                if d <= stack_ids.len() {
                    stack_ids.truncate(d);
                }
                stack_ids.push(s.marker_id);
                if max_depth == 0 || (d >= max_depth && !recompute_from_kept_work) {
                    continue;
                }

                let (_, cat_name, is_wait, is_overhead) = marker_meta(session, s.marker_id);
                if filter.exclude_wait_and_overhead && (is_wait || is_overhead) {
                    continue;
                }
                if let Some(ref cq) = filter.category_filter.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                    if !cat_name.to_lowercase().contains(&cq.to_lowercase()) {
                        continue;
                    }
                }
                if let Some(ref pq) = filter.parent_marker.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    let pq_low = pq.to_lowercase();
                    let ok = stack_ids.iter().any(|&id| {
                        session
                            .markers
                            .get(&id)
                            .map_or(false, |m| m.name.to_lowercase().contains(&pq_low))
                    });
                    if !ok {
                        continue;
                    }
                }

                // Walk `stack_ids` down into `thread_roots` (creating intermediate ancestors if needed so path stays connected)
                let mut cur_map = &mut *thread_roots;
                let visible = &stack_ids[..stack_ids.len().min(max_depth)];
                let last_idx = visible.len() - 1;
                for (lvl, &mid) in visible.iter().enumerate() {
                    let node = cur_map.entry(mid).or_insert_with(|| RawTrieNode {
                        marker_id: mid,
                        ..Default::default()
                    });
                    if lvl == last_idx {
                        // Fold hidden work into the last visible frame without inventing calls.
                        if d < max_depth {
                            node.total_ns = node.total_ns.saturating_add(s.duration_ns);
                            node.calls += 1;
                        }
                        node.self_ns = node.self_ns.saturating_add(s.self_ns());
                        node.gc_bytes = node.gc_bytes.saturating_add(s.gc_alloc_bytes);
                        root_gc = root_gc.saturating_add(s.gc_alloc_bytes);
                    }
                    cur_map = &mut node.children;
                }
            }
        }
    }

    let n_frames = frames.len().max(1);
    let nf = n_frames as f64;
    let non_empty_threads: Vec<(u64, FxHashMap<u32, RawTrieNode>)> = roots_by_thread
        .into_iter()
        .filter(|(_, m)| !m.is_empty())
        .collect();

    let mut children: Vec<FlameTreeNode> = if non_empty_threads.len() <= 1 {
        non_empty_threads
            .into_iter()
            .flat_map(|(_, m)| m.into_values())
            .map(|r| trie_to_flame(session, r, n_frames, 32, recompute_from_kept_work))
            .collect()
    } else {
        // Multiple active threads: group Level-1 bars by `[Thread Name]` so parallel thread CPU work
        // is clearly separated instead of masquerading as a 2x single-thread wall-clock frame bar!
        non_empty_threads
            .into_iter()
            .filter_map(|(tid, m)| {
                let mut t_kids: Vec<FlameTreeNode> = m
                    .into_values()
                    .map(|r| trie_to_flame(session, r, n_frames, 32, recompute_from_kept_work))
                    .filter(|c| c.total_ms > 0.0)
                    .collect();
                if t_kids.is_empty() {
                    return None;
                }
                t_kids.sort_by(|a, b| {
                    b.total_ms
                        .partial_cmp(&a.total_ms)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let t_tot: f64 = t_kids.iter().map(|c| c.total_ms).sum();
                let t_gc: u64 = t_kids.iter().map(|c| c.gc_alloc_bytes).sum();
                let t_name = session
                    .threads
                    .get(&tid)
                    .map(|t| format!("[{}]", t.name))
                    .unwrap_or_else(|| {
                        if tid == session.header.main_thread_id {
                            "[Main Thread]".to_string()
                        } else {
                            format!("[Thread 0x{tid:X}]")
                        }
                    });
                Some(FlameTreeNode {
                    name: t_name,
                    marker_id: None,
                    path: Vec::new(),
                    category: "PlayerLoop".to_string(),
                    total_ms: t_tot,
                    self_ms: 0.0,
                    avg_frame_ms: t_tot / nf,
                    self_avg_frame_ms: 0.0,
                    calls: frames.len(),
                    gc_alloc_bytes: t_gc,
                    children: t_kids,
                })
            })
            .collect()
    };

    children.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let total_ms: f64 = children.iter().map(|c| c.total_ms).sum();

    FlameTreeNode {
        name: "All Active Threads (CPU Work)".to_string(),
        marker_id: None,
        path: Vec::new(),
        category: "Root".to_string(),
        total_ms,
        self_ms: 0.0,
        avg_frame_ms: total_ms / nf,
        self_avg_frame_ms: 0.0,
        calls: frames.len(),
        gc_alloc_bytes: root_gc,
        children,
    }
}

/// Builds Unity Profiler's `Inverted Hierarchy` (Bottom-Up tree: Leaf/Self hotspots at top -> Callers expanding below).
pub fn build_inverted_hierarchy(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
    filter: &CpuQueryFilter,
    max_roots: usize,
    max_caller_depth: usize,
) -> Vec<FlameTreeNode> {
    let mut roots: FxHashMap<u32, RawTrieNode> = FxHashMap::default();

    for_each_filtered_sample(session, frames, filter, |_fpos, _fidx, _tid, stack_ids, s| {
        let sns = s.self_ns();
        if sns == 0 && s.gc_alloc_bytes == 0 {
            return;
        }
        // Reverse `stack_ids`: `[leaf_marker, parent_caller, grandparent_caller, ...]`
        let mut cur_map = &mut roots;
        for (up_lvl, &mid) in stack_ids.iter().rev().take(max_caller_depth).enumerate() {
            let node = cur_map.entry(mid).or_insert_with(|| RawTrieNode {
                marker_id: mid,
                ..Default::default()
            });
            node.total_ns = node.total_ns.saturating_add(sns);
            if up_lvl == 0 {
                node.self_ns = node.self_ns.saturating_add(sns);
            }
            node.calls += 1;
            node.gc_bytes = node.gc_bytes.saturating_add(s.gc_alloc_bytes);
            cur_map = &mut node.children;
        }
    });

    let n_frames = frames.len().max(1);
    let mut out: Vec<FlameTreeNode> = roots
        .into_values()
        .map(|r| trie_to_flame(session, r, n_frames, 16, false))
        .collect();
    out.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(max_roots);
    out
}

/// Computes `Speedscope` / `pprof peek` **Sandwich View** (Callers + Focus Marker + Callees).
pub fn build_sandwich_view(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    focus_query: &str,
) -> SandwichReport {
    build_sandwich_view_scoped(session, filter, focus_query, None, None)
}

/// Exact runtime marker and thread scopes; the legacy text query keeps its prior behavior.
pub fn build_sandwich_view_scoped(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    focus_query: &str,
    thread: Option<u64>,
    marker: Option<u32>,
) -> SandwichReport {
    let frames = select_frames(session, filter);
    let cleaned_focus = focus_query
        .trim()
        .strip_suffix("-> GC.Alloc")
        .unwrap_or(focus_query)
        .trim();
    let q_low = cleaned_focus.to_lowercase();

    // Prefer exact case-insensitive marker match if one exists, otherwise substring match
    let exact_ids: rustc_hash::FxHashSet<u32> = session
        .markers
        .values()
        .filter(|m| m.name.to_lowercase() == q_low)
        .map(|m| m.id)
        .collect();
    let target_ids: rustc_hash::FxHashSet<u32> = if let Some(id) = marker {
        session.markers.contains_key(&id).then_some(id).into_iter().collect()
    } else if !exact_ids.is_empty() {
        exact_ids
    } else {
        session
            .markers
            .values()
            .filter(|m| m.name.to_lowercase().contains(&q_low))
            .map(|m| m.id)
            .collect()
    };

    let mut matched_names: Vec<String> = target_ids
        .iter()
        .filter_map(|id| session.markers.get(id).map(|m| m.name.clone()))
        .collect();
    matched_names.sort();

    let mut focus_total_ns = 0u64;
    let mut focus_self_ns = 0u64;
    let mut focus_calls = 0usize;
    let mut focus_gc = 0u64;

    // Immediate caller -> (calls, total_ns_contributed, self_ns_contributed, gc_bytes)
    let mut caller_acc: FxHashMap<u32, (usize, u64, u64, u64)> = FxHashMap::default();
    // Root-depth entries (no parent marker on thread stack): thread_id -> (calls, total_ns, self_ns, gc_bytes)
    let mut root_caller_acc: FxHashMap<u64, (usize, u64, u64, u64)> = FxHashMap::default();
    // Immediate callee -> (calls, total_ns_inside_focus, self_ns_inside_focus, gc_bytes)
    let mut callee_acc: FxHashMap<u32, (usize, u64, u64, u64)> = FxHashMap::default();

    for f in &frames {
        for (&tid, ts) in &f.threads {
            if thread.is_some_and(|exact| exact != tid)
                || !thread_matches(session, tid, filter.thread_filter.as_deref()) {
                continue;
            }
            let mut stack_ids: Vec<u32> = Vec::with_capacity(24);
            for s in ts.samples.iter().rev() {
                let d = s.depth as usize;
                if d <= stack_ids.len() {
                    stack_ids.truncate(d);
                }
                stack_ids.push(s.marker_id);

                if target_ids.contains(&s.marker_id) {
                    let is_rec = stack_ids[..stack_ids.len() - 1]
                        .iter()
                        .any(|id| target_ids.contains(id));
                    if !is_rec {
                        focus_total_ns = focus_total_ns.saturating_add(s.duration_ns);
                        if stack_ids.len() >= 2 {
                            let caller_id = stack_ids[stack_ids.len() - 2];
                            let c = caller_acc.entry(caller_id).or_insert((0, 0, 0, 0));
                            c.0 += 1;
                            c.1 = c.1.saturating_add(s.duration_ns);
                            c.2 = c.2.saturating_add(s.self_ns());
                            c.3 = c.3.saturating_add(s.gc_alloc_bytes);
                        } else {
                            let rc = root_caller_acc.entry(tid).or_insert((0, 0, 0, 0));
                            rc.0 += 1;
                            rc.1 = rc.1.saturating_add(s.duration_ns);
                            rc.2 = rc.2.saturating_add(s.self_ns());
                            rc.3 = rc.3.saturating_add(s.gc_alloc_bytes);
                        }
                    }
                    focus_self_ns = focus_self_ns.saturating_add(s.self_ns());
                    focus_calls += 1;
                    focus_gc = focus_gc.saturating_add(s.gc_alloc_bytes);
                }

                // Check if immediate parent is in `target_ids` -> then `s` is an immediate callee!
                if stack_ids.len() >= 2 && target_ids.contains(&stack_ids[stack_ids.len() - 2]) {
                    let ce = callee_acc.entry(s.marker_id).or_insert((0, 0, 0, 0));
                    ce.0 += 1;
                    ce.1 = ce.1.saturating_add(s.duration_ns);
                    ce.2 = ce.2.saturating_add(s.self_ns());
                    ce.3 = ce.3.saturating_add(s.gc_alloc_bytes);
                }
            }
        }
    }

    let total_ms = focus_total_ns as f64 / 1_000_000.0;
    let self_ms = focus_self_ns as f64 / 1_000_000.0;
    let denom = total_ms.max(0.000_001);

    let mut callers: Vec<SandwichPeerRow> = caller_acc
        .into_iter()
        .map(|(mid, (calls, tns, sns, gcb))| {
            let (mname, cname, _, _) = marker_meta(session, mid);
            let tms = tns as f64 / 1_000_000.0;
            SandwichPeerRow {
                marker_name: mname.to_string(),
                category_name: cname,
                calls,
                total_ms: tms,
                self_ms: sns as f64 / 1_000_000.0,
                share_pct: ((tms / denom) * 100.0).min(100.0),
                gc_alloc_bytes: gcb,
            }
        })
        .collect();
    for (tid, (calls, tns, sns, gcb)) in root_caller_acc {
        let tname = session
            .threads
            .get(&tid)
            .map(|t| t.name.clone())
            .unwrap_or_else(|| {
                if tid == session.header.main_thread_id {
                    "Main Thread".to_string()
                } else {
                    format!("Thread 0x{tid:X}")
                }
            });
        let tms = tns as f64 / 1_000_000.0;
        callers.push(SandwichPeerRow {
            marker_name: format!("<Root: {tname}>"),
            category_name: "ThreadRoot".to_string(),
            calls,
            total_ms: tms,
            self_ms: sns as f64 / 1_000_000.0,
            share_pct: ((tms / denom) * 100.0).min(100.0),
            gc_alloc_bytes: gcb,
        });
    }
    callers.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    callers.truncate(filter.top_n.max(15));

    let mut callees: Vec<SandwichPeerRow> = callee_acc
        .into_iter()
        .map(|(mid, (calls, tns, sns, gcb))| {
            let (mname, cname, _, _) = marker_meta(session, mid);
            let tms = tns as f64 / 1_000_000.0;
            SandwichPeerRow {
                marker_name: mname.to_string(),
                category_name: cname,
                calls,
                total_ms: tms,
                self_ms: sns as f64 / 1_000_000.0,
                share_pct: ((tms / denom) * 100.0).min(100.0),
                gc_alloc_bytes: gcb,
            }
        })
        .collect();
    callees.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    callees.truncate(filter.top_n.max(15));

    let fcnt = frames.len().max(1);
    SandwichReport {
        focus_query: cleaned_focus.to_string(),
        matched_markers: matched_names,
        frame_count: frames.len(),
        total_ms,
        self_ms,
        avg_total_ms_per_frame: total_ms / fcnt as f64,
        avg_self_ms_per_frame: self_ms / fcnt as f64,
        calls: focus_calls,
        gc_alloc_bytes: focus_gc,
        callers,
        callees,
    }
}

/// Builds chronological multi-thread `Time-Order` swimlanes over a selected frame window (capped at `max_frames` to keep JSON compact).
pub fn build_timeline_swimlanes(
    session: &CpuProfileSession,
    frame_start: Option<u32>,
    frame_end: Option<u32>,
    max_frames: usize,
) -> TimelineSwimlaneReport {
    if session.frames.is_empty() {
        return TimelineSwimlaneReport {
            frame_start: 0,
            frame_end: 0,
            total_duration_ms: 0.0,
            frame_boundaries: Vec::new(),
            lanes: Vec::new(),
        };
    }

    // Default to centered around the worst spike frame if no explicit range was passed
    let selected: Vec<&ProfilerFrame> = if frame_start.is_some() || frame_end.is_some() {
        select_frames_by_bounds(session, frame_start, frame_end)
            .into_iter()
            .take(max_frames.max(1))
            .collect()
    } else {
        let worst_pos = session
            .frames
            .iter()
            .enumerate()
            .max_by_key(|(_, f)| f.duration_ns)
            .map(|(i, _)| i)
            .unwrap_or(0);
        let half = max_frames / 2;
        let lo = worst_pos.saturating_sub(half);
        let hi = (lo + max_frames).min(session.frames.len());
        session.frames[lo..hi].iter().collect()
    };

    if selected.is_empty() {
        return TimelineSwimlaneReport {
            frame_start: 0,
            frame_end: 0,
            total_duration_ms: 0.0,
            frame_boundaries: Vec::new(),
            lanes: Vec::new(),
        };
    }

    // Determine global origin_ns across selected frames
    let origin_ns = selected
        .iter()
        .filter_map(|f| {
            f.session_start_ns.or_else(|| {
                f.threads
                    .values()
                    .filter_map(|ts| ts.start_ns)
                    .min()
            })
        })
        .min();

    let mut boundaries = Vec::with_capacity(selected.len());
    let mut running_offset_ms = 0.0;
    for f in &selected {
        let start_ms = f
            .session_start_ns.zip(origin_ns)
            .map(|(ns, origin)| ns.saturating_sub(origin) as f64 / 1_000_000.0)
            .unwrap_or(running_offset_ms);
        let dur_ms = f.frame_ms();
        boundaries.push(FrameBoundaryTick {
            frame_index: f.frame_index,
            start_ms,
            duration_ms: dur_ms,
        });
        running_offset_ms = start_ms + dur_ms;
    }

    let mut lane_map: BTreeMap<u64, TimelineThreadLane> = BTreeMap::new();
    for (fi, f) in selected.iter().enumerate() {
        let fallback_f_start_ms = boundaries[fi].start_ms;
        for (&tid, ts) in &f.threads {
            if ts.samples.is_empty() {
                continue;
            }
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

            let lane = lane_map.entry(tid).or_insert_with(|| TimelineThreadLane {
                thread_id: tid,
                thread_key: tid.to_string(),
                thread_name: tname,
                group_name: gname,
                max_depth: 0,
                busy_ms: 0.0,
                wait_ms: 0.0,
                spans: Vec::new(),
            });
            lane.busy_ms += ts.active_root_ns as f64 / 1_000_000.0;
            lane.wait_ms += ts.wait_ns as f64 / 1_000_000.0;

            for (sample_index, s) in ts.samples.iter().enumerate().rev() {
                // Skip microscopic sub-2us deep noise when span count is already huge
                if lane.spans.len() > 12_000 && s.duration_ns < 2_000 && s.depth > 3 {
                    continue;
                }
                let start_ms = if let Some(origin_ns) = origin_ns.filter(|origin| s.start_ns >= *origin) {
                    (s.start_ns - origin_ns) as f64 / 1_000_000.0
                } else {
                    fallback_f_start_ms
                };
                let duration_ms = s.duration_ns as f64 / 1_000_000.0;
                let (mname, cname, is_wait, _) = marker_meta(session, s.marker_id);
                let related_object = s
                    .instance_id
                    .and_then(|iid| session.unity_objects.get(&iid).cloned());
                lane.max_depth = lane.max_depth.max(s.depth);
                lane.spans.push(TimelineSpan {
                    frame_index: f.frame_index,
                    sample_index,
                    marker_id: s.marker_id,
                    start_ms,
                    duration_ms,
                    self_ms: s.self_ns() as f64 / 1_000_000.0,
                    depth: s.depth,
                    marker_name: mname.to_string(),
                    category: cname,
                    is_wait,
                    gc_alloc_bytes: s.gc_alloc_bytes,
                    related_object,
                });
            }
        }
    }

    let main_tid = session.header.main_thread_id;
    let mut lanes: Vec<TimelineThreadLane> = lane_map.into_values().collect();
    lanes.sort_by(|a, b| {
        let rank = |l: &TimelineThreadLane| -> u8 {
            if l.thread_id == main_tid || l.thread_name == "Main Thread" {
                0
            } else if l.thread_name.contains("Render") || l.thread_name.contains("GfxDevice") {
                1
            } else {
                2
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| {
            b.busy_ms
                .partial_cmp(&a.busy_ms)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });

    let total_duration_ms = boundaries
        .last()
        .map(|b| b.start_ms + b.duration_ms)
        .unwrap_or(0.0);

    TimelineSwimlaneReport {
        frame_start: selected.first().unwrap().frame_index,
        frame_end: selected.last().unwrap().frame_index,
        total_duration_ms,
        frame_boundaries: boundaries,
        lanes,
    }
}

/// Extracts all numeric Profiler Counter tracks across `frames`.
pub fn extract_counter_series(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
) -> Vec<CounterTimeSeries> {
    let mut by_id: FxHashMap<u32, Vec<(u32, f64)>> = FxHashMap::default();
    for f in frames {
        for (&cid, &val) in &f.counters {
            if val.is_finite() {
                by_id.entry(cid).or_default().push((f.frame_index, val));
            }
        }
    }

    let mut out: Vec<CounterTimeSeries> = by_id
        .into_iter()
        .filter(|(_, pts)| !pts.is_empty())
        .map(|(cid, pts)| {
            let (mname, cname, _, _) = marker_meta(session, cid);
            let mut min_v = f64::INFINITY;
            let mut max_v = f64::NEG_INFINITY;
            let mut sum_v = 0.0;
            for &(_, v) in &pts {
                min_v = min_v.min(v);
                max_v = max_v.max(v);
                sum_v += v;
            }
            let avg_v = sum_v / pts.len() as f64;
            CounterTimeSeries {
                marker_id: cid,
                name: mname.to_string(),
                category: cname,
                min_value: min_v,
                max_value: max_v,
                avg_value: avg_v,
                points: pts,
            }
        })
        .collect();
    out.sort_by(|a, b| a.category.cmp(&b.category).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Runs the complete single-capture deep CPU analysis pipeline with multi-dimensional filtering.
pub fn analyze_cpu_deep(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
) -> DeepCpuAnalysisReport {
    let frames = select_frames(session, filter);
    let distribution = compute_frame_distribution(session, &frames);
    let all_rows = compute_marker_statistics(session, &frames, filter);

    let mut markers_by_self = all_rows.clone();
    markers_by_self.sort_by(|a, b| {
        b.self_total_ms
            .partial_cmp(&a.self_total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    markers_by_self.truncate(filter.top_n.max(15));

    let mut markers_by_total = all_rows;
    markers_by_total.sort_by(|a, b| {
        b.total_ms
            .partial_cmp(&a.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    markers_by_total.truncate(filter.top_n.max(15));

    let left_heavy_flamegraph =
        build_left_heavy_flamegraph(session, &frames, filter, filter.max_depth.unwrap_or(20));
    let inverted_hierarchy =
        build_inverted_hierarchy(session, &frames, filter, filter.top_n.max(20), 8);
    let counters = extract_counter_series(session, &frames);

    DeepCpuAnalysisReport {
        source_name: session.source_name.clone(),
        unity_version: session.header.unity_version.clone(),
        platform: session.header.platform_name.clone(),
        filter: filter.clone(),
        distribution,
        markers_by_self,
        markers_by_total,
        left_heavy_flamegraph,
        inverted_hierarchy,
        counters,
    }
}

#[test]
fn truncating_filtered_flamegraph_preserves_work() {
    use crate::profiler::build_synthetic_pd3u_stream;
    let session = CpuProfileSession::from_bytes("depth", &build_synthetic_pd3u_stream(5)).unwrap();
    let filter = CpuQueryFilter { exclude_wait_and_overhead: true, ..Default::default() };
    let frames = select_frames(&session, &filter);
    let full = build_left_heavy_flamegraph(&session, &frames, &filter, 20);
    let folded = build_left_heavy_flamegraph(&session, &frames, &filter, 1);
    assert!(full.total_ms > 0.0);
    assert!((full.total_ms - folded.total_ms).abs() < 1e-6);
}
