//! Exact thread/scope analysis and the addressable selections used by the web workbench.

use super::{marker_meta, CpuQueryFilter, FlameTreeNode, RawTrieNode};
use crate::profiler::{
    is_render_thread_info, CompletedSample, CpuProfileSession, SampleMetadataPhase,
    SampleMetadataValue,
};
use rustc_hash::FxHashMap;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Debug, Serialize)]
pub struct DetailThread {
    pub id: String,
    pub name: String,
    pub role: &'static str,
}

fn thread_name(session: &CpuProfileSession, tid: u64) -> String {
    session.threads.get(&tid).map_or_else(
        || {
            if tid == session.header.main_thread_id {
                "Main Thread".to_owned()
            } else {
                format!("Thread 0x{tid:X}")
            }
        },
        |info| info.full_name(),
    )
}

pub fn detail_threads(session: &CpuProfileSession) -> Vec<DetailThread> {
    let mut ids = BTreeSet::new();
    for frame in &session.frames {
        ids.extend(
            frame
                .threads
                .iter()
                .filter_map(|(&tid, slice)| (!slice.samples.is_empty()).then_some(tid)),
        );
    }
    let mut out: Vec<_> = ids
        .into_iter()
        .map(|tid| {
            let role = if tid == session.header.main_thread_id {
                "main"
            } else if is_render_thread_info(session.threads.get(&tid)) {
                "render"
            } else {
                "other"
            };
            DetailThread {
                id: tid.to_string(),
                name: thread_name(session, tid),
                role,
            }
        })
        .collect();
    out.sort_by_key(|t| match t.role {
        "main" => 0,
        "render" => 1,
        _ => 2,
    });
    out
}

fn allowed_sample(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    marker_id: u32,
) -> bool {
    let (_, _, wait, overhead) = marker_meta(session, marker_id);
    !filter.exclude_wait_and_overhead || !(wait || overhead)
}

fn exact_frames<'a>(
    session: &'a CpuProfileSession,
    filter: &CpuQueryFilter,
) -> impl Iterator<Item = &'a crate::profiler::ProfilerFrame> {
    let range = filter.frame_start.unwrap_or(0)..=filter.frame_end.unwrap_or(u32::MAX);
    session.frames.iter().filter(move |f| range.contains(&f.frame_index))
}

/// Samples are emitted on completion; reversing them reconstructs parents before children.
/// Truncate before advancing even for a hidden sample, so filtering never changes its descendants'
/// actual path. For partial starts with an unavailable parent, only use the ancestry observed.
fn with_thread_paths(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    tid: u64,
    mut visit: impl FnMut(u32, usize, &[u32], &CompletedSample),
) {
    for frame in exact_frames(session, filter) {
        let Some(thread) = frame.threads.get(&tid) else {
            continue;
        };
        let mut path = Vec::new();
        let mut observed_depths: Vec<u16> = Vec::new();
        for (index, sample) in thread.samples.iter().enumerate().rev() {
            while observed_depths.last().is_some_and(|&d| d >= sample.depth) {
                observed_depths.pop();
                path.pop();
            }
            if let Some(&expected) = sample.parent_marker_id.as_ref() {
                if path.last().is_some_and(|&id| id != expected) {
                    path.clear();
                    observed_depths.clear();
                }
            } else if sample.depth == 0 {
                path.clear();
                observed_depths.clear();
            }
            observed_depths.push(sample.depth);
            path.push(sample.marker_id);
            if allowed_sample(session, filter, sample.marker_id) {
                visit(frame.frame_index, index, &path, sample);
            }
        }
    }
}

fn flame_nodes(
    session: &CpuProfileSession,
    roots: FxHashMap<u32, RawTrieNode>,
    ancestor: &[u32],
    frames: f64,
    inverted: bool,
) -> Vec<FlameTreeNode> {
    let mut nodes: Vec<_> = roots
        .into_values()
        .map(|raw| {
            let mut path = ancestor.to_vec();
            path.push(raw.marker_id);
            let children = flame_nodes(session, raw.children, &path, frames, inverted);
            let (name, category, _, _) = marker_meta(session, raw.marker_id);
            let self_ms = raw.self_ns as f64 / 1_000_000.0;
            let total_ms = if inverted {
                raw.total_ns as f64 / 1_000_000.0
            } else {
                self_ms + raw.total_ns as f64 / 1_000_000.0 + children.iter().map(|n| n.total_ms).sum::<f64>()
            };
            FlameTreeNode {
                name: name.to_owned(),
                // A reverse node is an attribution breadcrumb, not a fresh sample of its caller.
                marker_id: Some(if inverted { path[0] } else { raw.marker_id }),
                path,
                category,
                total_ms,
                self_ms,
                avg_frame_ms: total_ms / frames,
                self_avg_frame_ms: self_ms / frames,
                calls: raw.calls,
                gc_alloc_bytes: raw.gc_bytes,
                children,
            }
        })
        .collect();
    nodes.sort_by(|a, b| {
        b.total_ms
            .total_cmp(&a.total_ms)
            .then_with(|| a.path.cmp(&b.path))
    });
    nodes
}

/// Aggregate only one exact thread. Inverted contributions start from each sample's self time;
/// parent residual self time is a root of its own, and recursive marker IDs are not deduplicated.
pub fn detail_flame(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    tid: u64,
    inverted: bool,
) -> FlameTreeNode {
    let frame_count = exact_frames(session, filter).count();
    let frames = frame_count.max(1) as f64;
    // Cap the returned tree's depth, not the underlying costs or trace identity. Contributions
    // deeper than the forward cap accrue to the last visible ancestor's inclusive width.
    let cap = filter.max_depth.unwrap_or(48).clamp(1, 128);
    let mut roots = FxHashMap::default();
    let mut gc_bytes = 0u64;
    with_thread_paths(session, filter, tid, |_, _, path, sample| {
        let self_ns = sample.self_ns();
        let mut cursor = &mut roots;
        let depth = path.len().min(cap);
        if inverted && self_ns == 0 && sample.gc_alloc_bytes == 0 {
            return;
        }
        gc_bytes = gc_bytes.saturating_add(sample.gc_alloc_bytes);
        for level in 0..depth {
            let marker_id = if inverted {
                path[path.len() - level - 1]
            } else {
                path[level]
            };
            let node = cursor.entry(marker_id).or_insert_with(|| RawTrieNode {
                marker_id,
                ..Default::default()
            });
            if inverted {
                node.total_ns = node.total_ns.saturating_add(self_ns);
                if level == 0 {
                    node.self_ns = node.self_ns.saturating_add(self_ns);
                }
                node.calls += 1;
                node.gc_bytes = node.gc_bytes.saturating_add(sample.gc_alloc_bytes);
            } else if level + 1 == depth {
                if path.len() <= cap {
                    node.self_ns = node.self_ns.saturating_add(self_ns);
                    node.calls += 1;
                    node.gc_bytes = node.gc_bytes.saturating_add(sample.gc_alloc_bytes);
                } else {
                    // Keep hidden descendant time as an inclusive contribution of the cap node,
                    // not as work performed by that node itself.
                    node.total_ns = node.total_ns.saturating_add(self_ns);
                }
            }
            cursor = &mut node.children;
        }
    });
    let children = flame_nodes(session, roots, &[], frames, inverted);
    let total_ms: f64 = children.iter().map(|n| n.total_ms).sum();
    FlameTreeNode {
        name: thread_name(session, tid),
        marker_id: None,
        path: Vec::new(),
        category: "Root".to_owned(),
        total_ms,
        self_ms: 0.0,
        avg_frame_ms: total_ms / frames,
        self_avg_frame_ms: 0.0,
        calls: frame_count,
        gc_alloc_bytes: gc_bytes,
        children,
    }
}

#[derive(Debug, Serialize)]
pub struct MarkerFramePoint {
    pub frame_index: u32,
    pub self_ms: Option<f64>,
    pub total_ms: Option<f64>,
    pub calls: Option<usize>,
}

/// Sum all observed instances of a marker (including recursive invocations in inclusive time).
/// A missing thread slice is unknown, not a zero-duration sample.
pub fn detail_marker_series(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    tid: u64,
    marker_id: u32,
) -> Vec<MarkerFramePoint> {
    exact_frames(session, filter)
        .map(|frame| {
            let slice = frame.threads.get(&tid);
            let mut point = MarkerFramePoint {
                frame_index: frame.frame_index,
                self_ms: None,
                total_ms: None,
                calls: None,
            };
            if let Some(slice) = slice {
                let mut self_ns = 0u64;
                let mut total_ns = 0u64;
                let mut calls = 0;
                for s in slice.samples.iter().filter(|s| s.marker_id == marker_id) {
                    self_ns = self_ns.saturating_add(s.self_ns());
                    total_ns = total_ns.saturating_add(s.duration_ns);
                    calls += 1;
                }
                if calls > 0 || (slice.start_ns.is_some() && slice.end_ns.is_some()) {
                    point.self_ms = Some(self_ns as f64 / 1_000_000.0);
                    point.total_ms = Some(total_ns as f64 / 1_000_000.0);
                    point.calls = Some(calls);
                }
            }
            point
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct SampleField {
    pub slot: usize,
    pub phase: Option<SampleMetadataPhase>,
    pub name: Option<String>,
    pub data_type: Option<u8>,
    pub unit: Option<u8>,
    pub wire_tag: Option<u8>,
    /// Textual representation avoids precision loss for integers and keeps binary values copyable.
    pub value: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SampleDetail {
    pub frame_index: u32,
    pub sample_index: usize,
    pub thread_key: String,
    pub marker_id: u32,
    pub marker_name: String,
    pub start_ns: String,
    pub total_ms: f64,
    pub self_ms: f64,
    pub instance_id: Option<String>,
    pub related_object: Option<String>,
    pub fields: Vec<SampleField>,
}

fn metadata_value(value: &SampleMetadataValue) -> String {
    match value {
        SampleMetadataValue::Int64(v) => v.to_string(),
        SampleMetadataValue::UInt64(v) => v.to_string(),
        SampleMetadataValue::Float64(v) => v.to_string(),
        SampleMetadataValue::Text(v) => v.to_owned(),
        SampleMetadataValue::Bytes(v) => {
            let mut hex = String::from("0x");
            for b in v {
                let _ = write!(&mut hex, "{b:02x}");
            }
            hex
        }
    }
}

fn sample_detail(
    session: &CpuProfileSession,
    frame_index: u32,
    tid: u64,
    sample_index: usize,
    sample: &CompletedSample,
) -> SampleDetail {
    let decl = session.markers.get(&sample.marker_id);
    let descriptors = decl.map_or(&[][..], |m| m.metadata_descs.as_slice());
    let mut fields: Vec<_> = sample
        .metadata
        .iter()
        .map(|e| {
            let d = descriptors.get(e.slot);
            SampleField {
                slot: e.slot,
                phase: Some(e.phase),
                name: d.map(|x| x.name.clone()),
                data_type: d.map(|x| x.data_type),
                unit: d.map(|x| x.unit),
                wire_tag: Some(e.tag),
                value: Some(metadata_value(&e.value)),
            }
        })
        .collect();
    for (slot, d) in descriptors.iter().enumerate() {
        if !sample.metadata.iter().any(|e| e.slot == slot) {
            fields.push(SampleField {
                slot,
                phase: None,
                name: Some(d.name.clone()),
                data_type: Some(d.data_type),
                unit: Some(d.unit),
                wire_tag: None,
                value: None,
            });
        }
    }
    SampleDetail {
        frame_index,
        sample_index,
        thread_key: tid.to_string(),
        marker_id: sample.marker_id,
        marker_name: marker_meta(session, sample.marker_id).0.to_owned(),
        start_ns: sample.start_ns.to_string(),
        total_ms: sample.duration_ns as f64 / 1_000_000.0,
        self_ms: sample.self_ns() as f64 / 1_000_000.0,
        instance_id: sample.instance_id.map(|id| id.to_string()),
        related_object: sample
            .instance_id
            .and_then(|id| session.unity_objects.get(&id).cloned()),
        fields,
    }
}

pub fn detail_sample_metadata(
    session: &CpuProfileSession,
    frame_index: u32,
    tid: u64,
    sample_index: usize,
) -> Option<SampleDetail> {
    let frame = session
        .frames
        .binary_search_by_key(&frame_index, |f| f.frame_index)
        .ok()?;
    let sample = session.frames[frame]
        .threads
        .get(&tid)?
        .samples
        .get(sample_index)?;
    Some(sample_detail(session, frame_index, tid, sample_index, sample))
}

#[derive(Debug, Serialize)]
pub struct MetadataValueCount {
    pub value: String,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub struct MetadataFieldSummary {
    pub slot: usize,
    pub phase: SampleMetadataPhase,
    pub name: Option<String>,
    pub data_type: Option<u8>,
    pub unit: Option<u8>,
    pub wire_tag: u8,
    pub present: usize,
    pub unique: usize,
    pub top: Vec<MetadataValueCount>,
}

#[derive(Debug, Serialize)]
pub struct PathMetadataReport {
    pub matched_calls: usize,
    pub offset: usize,
    pub fields: Vec<MetadataFieldSummary>,
    pub records: Vec<SampleDetail>,
}

/// Context exact: top-down matches the current block's complete root-to-marker path; bottom-up
/// matches only self-contributing instances with the selected reversed caller prefix.
pub fn detail_path_metadata(
    session: &CpuProfileSession,
    filter: &CpuQueryFilter,
    tid: u64,
    path: &[u32],
    inverted: bool,
    offset: usize,
    limit: usize,
) -> PathMetadataReport {
    let mut matched_calls = 0usize;
    let mut records = Vec::new();
    let mut frequencies = BTreeMap::<(usize, u8, u8), BTreeMap<String, usize>>::new();
    if !path.is_empty() {
        let limit = limit.min(500);
        with_thread_paths(session, filter, tid, |frame, index, trace, sample| {
            let matched = if inverted {
                (sample.self_ns() > 0 || sample.gc_alloc_bytes > 0)
                    && trace.len() >= path.len()
                    && trace.iter().rev().take(path.len()).eq(path.iter())
            } else {
                trace == path
            };
            if !matched {
                return;
            }
            if matched_calls >= offset && records.len() < limit {
                records.push(sample_detail(session, frame, tid, index, sample));
            }
            matched_calls += 1;
            for field in &sample.metadata {
                let phase = match field.phase {
                    SampleMetadataPhase::Begin => 0,
                    SampleMetadataPhase::End => 1,
                    SampleMetadataPhase::Point => 2,
                };
                *frequencies
                    .entry((field.slot, phase, field.tag))
                    .or_default()
                    .entry(metadata_value(&field.value))
                    .or_insert(0) += 1;
            }
        });
    }

    let focus = if inverted { path.first() } else { path.last() };
    let decl = focus.and_then(|id| session.markers.get(id));
    let fields = frequencies
        .into_iter()
        .map(|((slot, phase, wire_tag), values)| {
            let mut top: Vec<_> = values
                .into_iter()
                .map(|(value, count)| MetadataValueCount { value, count })
                .collect();
            let present = top.iter().map(|v| v.count).sum();
            let unique = top.len();
            top.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
            top.truncate(8);
            let d = decl.and_then(|m| m.metadata_descs.get(slot));
            MetadataFieldSummary {
                slot,
                phase: match phase {
                    0 => SampleMetadataPhase::Begin,
                    1 => SampleMetadataPhase::End,
                    _ => SampleMetadataPhase::Point,
                },
                name: d.map(|x| x.name.clone()),
                data_type: d.map(|x| x.data_type),
                unit: d.map(|x| x.unit),
                wire_tag,
                present,
                unique,
                top,
            }
        })
        .collect();
    PathMetadataReport {
        matched_calls,
        offset,
        fields,
        records,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiler::{
        MarkerMetadataDesc, Pd3uStreamHeader, ProfilerFrame, ProfilerMarker, ProfilerThread,
        SampleMetadataEntry, ThreadFrameSlice,
    };

    const MAIN: u64 = 0x8000_0000_0000_0010;
    const RENDER: u64 = 0x8000_0000_0000_0011;

    fn sample(
        marker_id: u32,
        depth: u16,
        parent_marker_id: Option<u32>,
        duration_ms: u64,
        children_ms: u64,
        value: Option<&str>,
    ) -> CompletedSample {
        CompletedSample {
            marker_id,
            depth,
            parent_marker_id,
            start_ns: 123,
            duration_ns: duration_ms * 1_000_000,
            children_ns: children_ms * 1_000_000,
            gc_alloc_bytes: 0,
            instance_id: None,
            metadata: value
                .map(|value| SampleMetadataEntry {
                    slot: 0,
                    tag: 8,
                    phase: SampleMetadataPhase::Begin,
                    value: SampleMetadataValue::Text(value.into()),
                })
                .into_iter()
                .collect(),
        }
    }

    fn fixture() -> CpuProfileSession {
        let markers = [(1, "A"), (2, "B"), (3, "C")]
            .into_iter()
            .map(|(id, name)| {
                (
                    id,
                    ProfilerMarker {
                        id,
                        flags: 0,
                        category_id: 1,
                        name: name.into(),
                        metadata_descs: vec![MarkerMetadataDesc {
                            name: "Owner".into(),
                            data_type: 8,
                            unit: 0,
                        }],
                    },
                )
            })
            .collect();
        let threads = [(MAIN, "Main Thread"), (RENDER, "Render Thread")]
            .into_iter()
            .map(|(thread_id, name)| {
                (
                    thread_id,
                    ProfilerThread {
                        thread_id,
                        os_thread_id: 1,
                        index: 1,
                        name: name.into(),
                        group: "".into(),
                    },
                )
            })
            .collect();
        let frame = |frame_index: u32, threads| ProfilerFrame {
            frame_index,
            session_start_ns: Some(0),
            session_end_ns: Some(20_000_000),
            duration_ns: 20_000_000,
            main_thread_busy_ns: 0,
            main_thread_wait_ns: 0,
            render_thread_busy_ns: 0,
            worker_threads_busy_ns: 0,
            gc_alloc_bytes: 0,
            gc_alloc_count: 0,
            threads,
            counters: Default::default(),
        };
        let thread = |thread_id, samples| ThreadFrameSlice {
            thread_id,
            start_ns: Some(0),
            end_ns: Some(20_000_000),
            samples,
            ..Default::default()
        };
        CpuProfileSession {
            source_name: "cpu-detail synthetic".into(),
            raw_byte_len: 0,
            header: Pd3uStreamHeader {
                is_little_endian: true,
                platform_id: 8,
                platform_name: "IPhonePlayer".into(),
                data_version: 0,
                tick_numer: 1,
                tick_denom: 1,
                main_thread_id: MAIN,
                unity_version: None,
            },
            categories: Default::default(),
            markers,
            threads,
            native_types: Default::default(),
            unity_objects: Default::default(),
            frames: vec![
                frame(
                    100,
                    BTreeMap::from([
                        (
                            MAIN,
                            thread(
                                MAIN,
                                vec![
                                    // Completion order: children before parents.
                                    sample(1, 2, Some(2), 2, 0, Some("callback")),
                                    sample(2, 1, Some(1), 6, 2, None),
                                    sample(1, 0, None, 10, 6, Some("top-level")),
                                    sample(1, 1, Some(3), 1, 0, Some("another branch")),
                                    sample(3, 0, None, 3, 1, None),
                                ],
                            ),
                        ),
                        (
                            RENDER,
                            thread(RENDER, vec![sample(1, 0, None, 20, 0, Some("render"))]),
                        ),
                    ]),
                ),
                frame(
                    102,
                    BTreeMap::from([(MAIN, thread(MAIN, vec![sample(2, 0, None, 3, 0, None)]))]),
                ),
                frame(103, BTreeMap::new()),
            ],
            total_blocks: 0,
        }
    }

    fn filter() -> CpuQueryFilter {
        CpuQueryFilter {
            frame_start: Some(100),
            frame_end: Some(100),
            exclude_wait_and_overhead: false,
            ..Default::default()
        }
    }

    #[test]
    fn exact_thread_flame_conserves_time_in_both_directions() {
        let s = fixture();
        let f = filter();
        let direct = detail_flame(&s, &f, MAIN, false);
        let reverse = detail_flame(&s, &f, MAIN, true);
        assert_eq!(direct.total_ms, 13.0);
        assert_eq!(reverse.total_ms, 13.0);
        let a = direct.children.iter().find(|n| n.path == [1]).unwrap();
        assert_eq!(a.self_ms, 4.0);
        assert_eq!(a.total_ms, 10.0);
        assert_eq!(a.children[0].children[0].path, [1, 2, 1]);
        let a = reverse.children.iter().find(|n| n.path == [1]).unwrap();
        assert_eq!(a.self_ms, 7.0);
        assert_eq!(a.children.iter().map(|n| n.total_ms).sum::<f64>(), 3.0);
        assert_eq!(a.children[0].path, [1, 2]);
        assert_eq!(a.children[0].marker_id, Some(1));
        assert_eq!(detail_flame(&s, &f, RENDER, false).total_ms, 20.0);
        let f = CpuQueryFilter { max_depth: Some(1), ..f };
        let shallow = detail_flame(&s, &f, MAIN, false);
        assert_eq!(shallow.total_ms, 13.0);
        assert_eq!(shallow.children[0].self_ms, 4.0);
        assert!(shallow.children[0].children.is_empty());
        assert_eq!(detail_threads(&s)[1].id, RENDER.to_string());
        assert_eq!(detail_threads(&s)[1].role, "render");
    }

    #[test]
    fn compare_paths_are_exact_and_marker_zeros_require_observed_coverage() {
        let mut s = fixture();
        let f = filter();
        let a = exact_compare_tree(&s,&f,MAIN,false);
        let inv = exact_compare_tree(&s,&f,MAIN,true);
        assert_eq!(a.total_ns, "13000000");
        assert_eq!(inv.total_ns, a.total_ns);
        assert_eq!(exact_compare_tree(&s,&f,RENDER,false).total_ns, "20000000");
        let cat = marker_meta(&s,1).1;
        let pts = compare_marker_series(&s,&CpuQueryFilter::default(),MAIN,"A",&cat);
        assert_eq!(pts[0].point.self_ms, Some(7.0));
        assert_eq!(pts[0].marker_id, Some(1));
        assert_eq!(pts[1].point.self_ms, Some(0.0));
        assert_eq!(pts[2].point.self_ms, None);
        let sample = &mut s.frames[0].threads.get_mut(&MAIN).unwrap().samples[0];
        sample.duration_ns = (1u64 << 53) + 11;
        let widened = exact_compare_tree(&s,&f,MAIN,false);
        assert_eq!(widened.total_ns.parse::<u128>().unwrap(), (1u128<<53) + 11_000_011);
    }

    #[test]
    fn metadata_selection_scopes_to_exact_path_and_render_instance_identity() {
        let s = fixture();
        let f = filter();
        let direct = detail_path_metadata(&s, &f, MAIN, &[1, 2, 1], false, 0, 100);
        assert_eq!(direct.matched_calls, 1);
        assert_eq!(direct.fields[0].top[0].value, "callback");
        assert_eq!(direct.records[0].sample_index, 0);
        assert_eq!(direct.records[0].fields[0].name.as_deref(), Some("Owner"));
        let reverse = detail_path_metadata(&s, &f, MAIN, &[1], true, 1, 1);
        assert_eq!(reverse.matched_calls, 3);
        assert_eq!(reverse.fields[0].unique, 3);
        assert_eq!(reverse.records.len(), 1);
        let nested = detail_path_metadata(&s, &f, MAIN, &[1, 2], true, 0, 100);
        assert_eq!(nested.records[0].fields[0].value.as_deref(), Some("callback"));

        let swim = super::super::build_timeline_swimlanes(&s, Some(100), Some(100), 1);
        let lane = swim.lanes.iter().find(|l| l.thread_key == RENDER.to_string()).unwrap();
        let span = &lane.spans[0];
        let raw = detail_sample_metadata(&s, span.frame_index, RENDER, span.sample_index).unwrap();
        assert_eq!(raw.marker_id, span.marker_id);
        assert_eq!(raw.fields[0].value.as_deref(), Some("render"));
        assert!(detail_sample_metadata(&s, 101, MAIN, 0).is_none());
    }

    #[test]
    fn series_distinguishes_covered_zeroes_from_missing_thread_and_frame_ids() {
        let s = fixture();
        let series = detail_marker_series(&s, &CpuQueryFilter::default(), MAIN, 1);
        assert_eq!(series.iter().map(|item| item.frame_index).collect::<Vec<_>>(), [100, 102, 103]);
        assert_eq!(series[0].self_ms, Some(7.0));
        assert_eq!(series[0].calls, Some(3));
        assert_eq!(series[1].self_ms, Some(0.0));
        assert_eq!(series[2].self_ms, None);
        let missing = CpuQueryFilter { frame_start: Some(1), frame_end: Some(1), ..Default::default() };
        assert!(detail_marker_series(&s, &missing, MAIN, 1).is_empty());
    }
}

/// Comparison-specific aggregates retain integer nanoseconds in the JSON wire format.
#[derive(Default)]
struct ExactTrie {
    own_ns: u128,
    attributed_ns: u128,
    calls: u128,
    marker_ids: BTreeSet<u32>,
    children: BTreeMap<(String, String), ExactTrie>,
}

#[derive(Debug, Default, Serialize)]
pub struct ExactCompareNode {
    name: String,
    category: String,
    total_ns: String,
    calls: String,
    marker_ids: Vec<u32>,
    children: Vec<ExactCompareNode>,
}

fn exact_nodes(source: BTreeMap<(String, String), ExactTrie>) -> (Vec<ExactCompareNode>, u128) {
    let mut sum = 0;
    let children = source.into_iter().map(|((name, category), n)| {
        let (children, child_ns) = exact_nodes(n.children);
        let total = n.own_ns + n.attributed_ns + child_ns;
        sum += total;
        ExactCompareNode { name, category, total_ns: total.to_string(), calls: n.calls.to_string(), marker_ids: n.marker_ids.into_iter().collect(), children }
    }).collect();
    (children, sum)
}

/// Reuse the detail view’s observed call paths, but canonically key them by name and
/// category across independent captures. Marker IDs are only valid in their own RAW.
pub fn exact_compare_tree(s: &CpuProfileSession, filter: &CpuQueryFilter, tid: u64, inverted: bool) -> ExactCompareNode {
    let mut roots = BTreeMap::new();
    let mut calls = 0u128;
    let mut names = FxHashMap::default();
    with_thread_paths(s, filter, tid, |_, _, path, sample| {
        let own = u128::from(sample.self_ns());
        calls += 1;
        let cap = path.len().min(128);
        let mut cursor = &mut roots;
        for level in 0..cap {
            let id = if inverted { path[path.len() - 1 - level] } else { path[level] };
            let key = names.entry(id).or_insert_with(|| {
                let (name, category, _, _) = marker_meta(s, id);
                (name.to_owned(), category)
            });
            let n: &mut ExactTrie = cursor.entry(key.clone()).or_default();
            if inverted {
                n.calls += 1;
                n.marker_ids.insert(sample.marker_id);
            }
            if level + 1 == cap {
                if inverted || path.len() > cap {
                    n.attributed_ns += own;
                } else {
                    n.calls += 1;
                    n.marker_ids.insert(sample.marker_id);
                    n.own_ns += own;
                }
            }
            cursor = &mut n.children;
        }
    });
    let (children, total) = exact_nodes(roots);
    ExactCompareNode { name: "Root".into(), category: "Root".into(), total_ns: total.to_string(),
        calls: calls.to_string(), marker_ids: Vec::new(), children }
}

#[derive(Debug, Serialize)]
pub struct CompareMarkerFramePoint {
    #[serde(flatten)]
    point: MarkerFramePoint,
    marker_id: Option<u32>,
}

pub fn compare_marker_series(
    session: &CpuProfileSession, filter: &CpuQueryFilter, tid: u64, name: &str, category: &str,
) -> Vec<CompareMarkerFramePoint> {
    let ids: BTreeSet<_> = session.markers.values().filter(|m| {
        let (n, c, _, _) = marker_meta(session, m.id);
        n == name && c == category
    }).map(|m| m.id).collect();
    exact_frames(session, filter).map(|frame| {
        let mut point = MarkerFramePoint { frame_index: frame.frame_index, self_ms: None, total_ms: None, calls: None };
        let mut marker_id = None;
        if let Some(slice) = frame.threads.get(&tid) {
            let (mut own, mut total, mut calls) = (0u128, 0u128, 0);
            for sample in slice.samples.iter().filter(|sample| ids.contains(&sample.marker_id)) {
                own += u128::from(sample.self_ns());
                total += u128::from(sample.duration_ns);
                calls += 1;
                marker_id = Some(marker_id.map_or(sample.marker_id, |id: u32| id.min(sample.marker_id)));
            }
            if calls > 0 || (slice.start_ns.is_some() && slice.end_ns.is_some()) {
                point.self_ms = Some(own as f64 / 1_000_000.0);
                point.total_ms = Some(total as f64 / 1_000_000.0);
                point.calls = Some(calls);
            }
        }
        CompareMarkerFramePoint { point, marker_id }
    }).collect()
}
