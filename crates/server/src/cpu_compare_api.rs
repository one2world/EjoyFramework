use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use unity_analysis::cpu_analysis::{
    compare_marker_series, compute_frame_distribution, detail_threads, exact_compare_tree,
};
use crate::SharedAppState;

pub(crate) fn scope(state: &SharedAppState, q: &HashMap<String, String>) -> Result<Value> {
    let id = q.get("id").ok_or_else(|| anyhow!("Missing id"))?;
    let s = state.load_raw(id)?;
    let mut filter = super::build_cpu_filter_from_query(q)?;
    filter.exclude_wait_and_overhead = false;
    let frames = s.frames.iter().filter(|f| {
        filter.frame_start.is_none_or(|n| f.frame_index >= n)
            && filter.frame_end.is_none_or(|n| f.frame_index <= n)
    }).collect::<Vec<_>>();
    if q.get("timeline").is_some_and(|x| x == "1") {
        return Ok(json!({
            "timeline": compute_frame_distribution(&s, &frames).timeline,
            "threads": detail_threads(&s),
        }));
    }
    let tid = q.get("tid").map(|v| v.parse::<u64>()).transpose()?;
    if let Some(tid) = tid {
        if !detail_threads(&s).iter().any(|t| t.id == tid.to_string() && (t.role == "main" || t.role == "render")) {
            bail!("Comparison only accepts an observed main or render thread");
        }
        if let (Some(name), Some(category)) = (q.get("marker_name"), q.get("category_name")) {
            return Ok(json!({ "points": compare_marker_series(&s, &filter, tid, name, category) }));
        }
    }
    let distribution = compute_frame_distribution(&s, &frames);
    let observed = tid.map_or(0, |tid| frames.iter().filter(|f| f.threads.contains_key(&tid)).count());
    let tree = tid.filter(|_| observed > 0).map(|tid| {
        exact_compare_tree(&s, &filter, tid, q.get("inverted").is_some_and(|v| v == "1"))
    });
    Ok(json!({
        "frames": frames.len(),
        "thread_frames": observed,
        "tree": tree,
        "stats": {
            "median_ms": distribution.median_ms, "p95_ms": distribution.p95_ms,
            "mean_ms": distribution.mean_ms, "fps": distribution.avg_fps,
            "low_fps": distribution.low_1pct_fps, "jank": distribution.jank_count, "big_jank": distribution.big_jank_count,
            "gc_per_frame": if frames.is_empty() { None } else {
                Some(frames.iter().map(|f|u128::from(f.gc_alloc_bytes)).sum::<u128>() as f64 / frames.len() as f64)
            }
        }
    }))
}
