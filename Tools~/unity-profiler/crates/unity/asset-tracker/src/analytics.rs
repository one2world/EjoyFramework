use crate::ledger::{LedgerState, LoadedLifetimeSession};
use crate::model::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

// ============================================================================
// 1. Overview & Timeline Bucketed Tracks (Section 10.3, 11, 12.1)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelineBucketPoint {
    pub start_seq: u64,
    pub end_seq: u64,
    pub start_ms: f64,
    pub end_ms: f64,
    /// Minimum & maximum unique allocated bytes inside this bucket (never hides spikes behind averages!)
    pub min_unique_alloc_bytes: u64,
    pub max_unique_alloc_bytes: u64,
    pub process_footprint_bytes: Option<u64>,
    pub load_events: usize,
    pub release_events: usize,
    pub markers: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LifetimeOverviewReport {
    pub session_id: String,
    pub as_of_seq: u64,
    pub max_seq: u64,
    pub as_of_time_ms: f64,
    pub data_revision: u64,
    pub sync_prerequisite: SyncPrerequisiteStatus,
    pub graph_tainted_by_gap: bool,
    // Three strictly separated memory accounting scopes (Section 12.1):
    pub object_estimate_cpu_bytes: u64,
    pub object_estimate_gpu_bytes: u64,
    pub object_estimate_total_bytes: u64,
    pub unique_allocation_total_bytes: u64,
    pub unique_allocation_by_domain: Vec<(String, u64)>,
    pub process_footprint_bytes: Option<u64>,
    pub unattributed_footprint_bytes: Option<u64>,
    // Counts
    pub live_assets_count: usize,
    pub destroyed_assets_count: usize,
    pub active_owners_count: usize,
    pub ended_owners_with_active_leases_count: usize,
    pub open_bundles_count: usize,
    pub active_holding_edges_count: usize,
    pub gap_count: usize,
    pub async_bypass_count: usize,
    pub peak_unique_alloc_seq: u64,
    pub peak_unique_alloc_bytes: u64,
    pub timeline_buckets: Vec<TimelineBucketPoint>,
    pub markers: Vec<TraceMarkerRecord>,
}

pub fn compute_unique_live_allocations(st: &LedgerState) -> (u64, BTreeMap<String, u64>) {
    let mut total = 0u64;
    let mut by_dom: BTreeMap<String, u64> = BTreeMap::new();
    for al in st.allocations.values() {
        if al.is_live() {
            total = total.saturating_add(al.bytes);
            *by_dom.entry(format!("{:?}", al.domain)).or_insert(0) += al.bytes;
        }
    }
    (total, by_dom)
}

pub fn query_overview(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
    bucket_count: usize,
) -> LifetimeOverviewReport {
    let st = session.state_at(as_of_seq);
    let mut obj_cpu = 0u64;
    let mut obj_gpu = 0u64;
    let mut live_assets = 0usize;
    let mut destroyed_assets = 0usize;

    for o in st.objects.values() {
        if o.is_alive() {
            live_assets += 1;
            obj_cpu = obj_cpu.saturating_add(o.estimated_cpu_bytes);
            obj_gpu = obj_gpu.saturating_add(o.estimated_gpu_bytes);
        } else {
            destroyed_assets += 1;
        }
    }

    let (uniq_total, by_dom_map) = compute_unique_live_allocations(&st);
    let latest_fp = st.footprint_samples.last().map(|s| s.process_footprint_bytes);
    let unattributed = latest_fp.map(|fp| fp.saturating_sub(uniq_total));

    let active_holding_edges: Vec<&EdgeIntervalRecord> = st
        .edges
        .values()
        .filter(|e| st.active_hold(e))
        .collect();

    let owners_with_leases: FxHashSet<Id64> = active_holding_edges
        .iter()
        .filter(|e| e.source_kind == GraphNodeKind::Owner)
        .map(|e| e.source_id)
        .collect();

    let active_owners_count = st
        .owners
        .values()
        .filter(|o| !o.is_unknown_root && o.closed_seq.is_none())
        .count();
    let ended_owners_with_active_leases_count = st
        .owners
        .values()
        .filter(|o| !o.is_unknown_root && o.closed_seq.is_some() && owners_with_leases.contains(&o.owner_id))
        .count();
    let open_bundles_count = st.bundles.values().filter(|b| b.is_open).count();

    // Build full-session bucketed timeline (preserving min/max spikes across all events!)
    let nb = bucket_count.clamp(8, 120);
    let mut buckets = Vec::new();
    let mut peak_seq = st.as_of_seq;
    let mut peak_bytes = uniq_total;

    if !session.events.is_empty() {
        let total_evs = session.events.len();
        let chunk_sz = (total_evs + nb - 1) / nb;
        let mut sim = session.baseline.clone();
        let (mut cur_uniq, _) = compute_unique_live_allocations(&sim);
        let mut rolling_fp = sim.footprint_samples.last().map(|s| s.process_footprint_bytes);
        peak_bytes = cur_uniq;
        peak_seq = sim.as_of_seq;

        for chunk in session.events.chunks(chunk_sz.max(1)) {
            let s_seq = chunk.first().unwrap().seq;
            let e_seq = chunk.last().unwrap().seq;
            let s_ms = chunk.first().unwrap().monotonic_ms;
            let e_ms = chunk.last().unwrap().monotonic_ms;
            let mut min_b = u64::MAX;
            let mut max_b = 0u64;
            let mut loads = 0usize;
            let mut rels = 0usize;
            let mut mks = Vec::new();
            let mut fp_opt = rolling_fp;

            for ev in chunk {
                match &ev.payload {
                    TraceEventPayload::ObjectBorn { .. } | TraceEventPayload::BundleOpened { .. } => {
                        loads += 1;
                    }
                    TraceEventPayload::EdgeRemoved { .. }
                    | TraceEventPayload::ObjectDestroyed { .. }
                    | TraceEventPayload::BundleClosed { .. } => {
                        rels += 1;
                    }
                    TraceEventPayload::Marker { label } => mks.push(label.clone()),
                    TraceEventPayload::FootprintSample {
                        process_footprint_bytes,
                        ..
                    } => {
                        rolling_fp = Some(*process_footprint_bytes);
                        fp_opt = fp_opt.map_or(Some(*process_footprint_bytes), |prev| {
                            Some(prev.max(*process_footprint_bytes))
                        });
                    }
                    _ => {}
                }
                sim.apply_event(ev);
                cur_uniq = sim
                    .allocations
                    .values()
                    .filter(|a| a.is_live())
                    .map(|a| a.bytes)
                    .sum();
                min_b = min_b.min(cur_uniq);
                max_b = max_b.max(cur_uniq);
                if cur_uniq > peak_bytes {
                    peak_bytes = cur_uniq;
                    peak_seq = ev.seq;
                }
            }
            buckets.push(TimelineBucketPoint {
                start_seq: s_seq,
                end_seq: e_seq,
                start_ms: s_ms,
                end_ms: e_ms,
                min_unique_alloc_bytes: if min_b == u64::MAX { 0 } else { min_b },
                max_unique_alloc_bytes: max_b,
                process_footprint_bytes: fp_opt,
                load_events: loads,
                release_events: rels,
                markers: mks,
            });
        }
    }

    LifetimeOverviewReport {
        session_id: session.manifest.session_id.clone(),
        as_of_seq: st.as_of_seq,
        max_seq: session.max_seq(),
        as_of_time_ms: st.as_of_time_ms,
        data_revision: session.manifest.data_revision,
        sync_prerequisite: session.manifest.sync_prerequisite,
        graph_tainted_by_gap: st.graph_tainted_by_gap,
        object_estimate_cpu_bytes: obj_cpu,
        object_estimate_gpu_bytes: obj_gpu,
        object_estimate_total_bytes: obj_cpu.saturating_add(obj_gpu),
        unique_allocation_total_bytes: uniq_total,
        unique_allocation_by_domain: by_dom_map.into_iter().collect(),
        process_footprint_bytes: latest_fp,
        unattributed_footprint_bytes: unattributed,
        live_assets_count: live_assets,
        destroyed_assets_count: destroyed_assets,
        active_owners_count,
        ended_owners_with_active_leases_count,
        open_bundles_count,
        active_holding_edges_count: active_holding_edges.len(),
        gap_count: st.gaps.len(),
        async_bypass_count: st
            .violations
            .iter()
            .filter(|v| v.status == SyncPrerequisiteStatus::AsyncBypassDetected)
            .count(),
        peak_unique_alloc_seq: peak_seq,
        peak_unique_alloc_bytes: peak_bytes,
        timeline_buckets: buckets,
        markers: session.state_at(None).markers,
    }
}

// ============================================================================
// 2. Graph Reachability, Root Attribution & Layered "Why Not Unloaded" (Section 11.1 & 12)
// ============================================================================

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct NodeKey(GraphNodeKind, Id64);

fn active_binding(st:&LedgerState, e:&EdgeIntervalRecord) -> bool {
    e.semantic==EdgeSemantic::MemoryBinding && e.source_kind==GraphNodeKind::Asset
        && e.target_kind==GraphNodeKind::Allocation && e.is_active_at(st.as_of_seq)
        && st.allocations.get(&e.target_id).is_some_and(|a| a.is_live())
}

fn build_active_holding_graph(
    st: &LedgerState,
    excluded_owners: &FxHashSet<Id64>,
    excluded_edges: &FxHashSet<Id64>,
) -> (
    FxHashMap<NodeKey, Vec<(NodeKey, EdgeIntervalRecord)>>,
    FxHashMap<NodeKey, Vec<(NodeKey, EdgeIntervalRecord)>>,
) {
    let mut fwd: FxHashMap<NodeKey, Vec<(NodeKey, EdgeIntervalRecord)>> = FxHashMap::default();
    let mut rev: FxHashMap<NodeKey, Vec<(NodeKey, EdgeIntervalRecord)>> = FxHashMap::default();

    for e in st.edges.values() {
        if !st.active_hold(e) {
            continue;
        }
        if excluded_edges.contains(&e.edge_id) {
            continue;
        }
        if (e.source_kind == GraphNodeKind::Owner && excluded_owners.contains(&e.source_id))
            && e.source_id != Id64::UNKNOWN_ROOT_OWNER
        {
            continue;
        }
        let u = NodeKey(e.source_kind, e.source_id);
        let v = NodeKey(e.target_kind, e.target_id);
        fwd.entry(u).or_default().push((v, e.clone()));
        rev.entry(v).or_default().push((u, e.clone()));
    }
    (fwd, rev)
}

/// Finds all root `Owner`s (including `UnknownRoot`) reaching `target` via active holding edges (cycle-safe BFS).
pub fn find_reaching_roots_and_paths(
    st: &LedgerState,
    target_kind: GraphNodeKind,
    target_id: Id64,
    excluded_owners: &FxHashSet<Id64>,
    excluded_edges: &FxHashSet<Id64>,
) -> (Vec<OwnerRecord>, Vec<Vec<String>>) {
    let (_fwd, rev) = build_active_holding_graph(st, excluded_owners, excluded_edges);
    let start = NodeKey(target_kind, target_id);
    let mut visited: FxHashSet<NodeKey> = FxHashSet::default();
    let mut parent: FxHashMap<NodeKey, (NodeKey, EdgeIntervalRecord)> = FxHashMap::default();
    let mut q = VecDeque::new();
    let mut root_ids = Vec::new();

    visited.insert(start);
    q.push_back(start);

    while let Some(cur) = q.pop_front() {
        if matches!(cur.0, GraphNodeKind::Owner | GraphNodeKind::UnknownRoot) && cur != start {
            root_ids.push(cur.1);
        }
        if let Some(preds) = rev.get(&cur) {
            for (p, edge) in preds {
                if visited.insert(*p) {
                    parent.insert(*p, (cur, edge.clone()));
                    q.push_back(*p);
                } else if matches!(p.0, GraphNodeKind::Owner | GraphNodeKind::UnknownRoot)
                    && !root_ids.contains(&p.1)
                {
                    root_ids.push(p.1);
                }
            }
        }
    }

    root_ids.sort();
    root_ids.dedup();

    let mut owners = Vec::new();
    let mut sample_paths = Vec::new();
    for rid in &root_ids {
        if let Some(o) = st.owners.get(rid) {
            owners.push(o.clone());
        }
        // Reconstruct shortest chain from this root -> target
        let rk = if *rid == Id64::UNKNOWN_ROOT_OWNER {
            NodeKey(GraphNodeKind::UnknownRoot, *rid)
        } else {
            NodeKey(GraphNodeKind::Owner, *rid)
        };
        let mut steps = vec![node_label(st, rk)];
        let mut cur = rk;
        let mut guard = 0usize;
        while cur != start && guard < 16 {
            guard += 1;
            if let Some((nxt, edge)) = parent.get(&cur) {
                steps.push(format!("--[{:?}:{}]--> {}", edge.semantic, edge.reason, node_label(st, *nxt)));
                cur = *nxt;
            } else {
                break;
            }
        }
        if sample_paths.len() < 8 {
            sample_paths.push(steps);
        }
    }

    (owners, sample_paths)
}

fn node_label(st: &LedgerState, nk: NodeKey) -> String {
    match nk.0 {
        GraphNodeKind::Owner | GraphNodeKind::UnknownRoot => st
            .owners
            .get(&nk.1)
            .map(|o| format!("{} ({})", o.name, o.owner_type))
            .unwrap_or_else(|| format!("Owner#{}", nk.1)),
        GraphNodeKind::Asset => st
            .objects
            .get(&nk.1)
            .map(|a| format!("{} [{}#{}]", a.name, a.asset_type, a.runtime_id))
            .unwrap_or_else(|| format!("Asset#{}", nk.1)),
        GraphNodeKind::Bundle => st
            .bundles
            .get(&nk.1)
            .map(|b| format!("Bundle:{}", b.bundle_name))
            .unwrap_or_else(|| format!("Bundle#{}", nk.1)),
        GraphNodeKind::Allocation => st
            .allocations
            .get(&nk.1)
            .map(|a| format!("Alloc#{} ({:?})", a.allocation_id, a.domain))
            .unwrap_or_else(|| format!("Alloc#{}", nk.1)),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WhyNotUnloadedVerdict {
    /// `ActiveBusinessLease` | `DependencyOrCacheOrBundleRetention` | `ManagerUnloadNotScheduled`
    /// | `EngineDestroyPending` | `AllocationLingeringAfterDestroy` | `UnloadedCleanly` | `Unexplained`
    pub layer: String,
    pub summary_zh: String,
    pub summary_en: String,
    pub blocking_evidences: Vec<String>,
    pub next_investigation_zh: String,
    pub next_investigation_en: String,
}

pub fn explain_why_not_unloaded(st: &LedgerState, obj: &AssetObjectRecord) -> WhyNotUnloadedVerdict {
    let empty = FxHashSet::default();
    let (roots, paths) =
        find_reaching_roots_and_paths(st, GraphNodeKind::Asset, obj.runtime_id, &empty, &empty);

    if !obj.is_alive() {
        let mut bound = FxHashSet::default();
        let mut shared = FxHashSet::default();
        for e in st.edges.values().filter(|e| active_binding(st,e)) {
            if e.source_id == obj.runtime_id { bound.insert(e.target_id); }
            else if st.objects.get(&e.source_id).is_some_and(|o| o.is_alive()) { shared.insert(e.target_id); }
        }
        let live_allocs: Vec<_> = bound.difference(&shared).filter_map(|id| st.allocations.get(id)).collect();
        if !live_allocs.is_empty() {
            let bytes: u64 = live_allocs.iter().map(|a| a.bytes).sum();
            return WhyNotUnloadedVerdict {
                layer: "AllocationLingeringAfterDestroy".to_string(),
                summary_zh: format!(
                    "对象已于 seq={} 销毁，但关联的 {} 个底层分配 ({} B) 尚未释放",
                    obj.destroyed_seq.unwrap_or(0),
                    live_allocs.len(),
                    bytes
                ),
                summary_en: "Object destroyed, but bound GPU/native allocation(s) still live".to_string(),
                blocking_evidences: live_allocs
                    .iter()
                    .map(|a| format!("Alloc#{} {:?} ({} B)", a.allocation_id, a.domain, a.bytes))
                    .collect(),
                next_investigation_zh: "排查 GPU Fence 延迟回收、共享纹理解包缓存或自定义原生内存池复用。".to_string(),
                next_investigation_en: "Inspect GPU fence deferred release, shared texture upload cache, or custom native pool reuse.".to_string(),
            };
        }
        return WhyNotUnloadedVerdict {
            layer: "UnloadedCleanly".to_string(),
            summary_zh: "对象与底层关联分配均已完整卸载释放。".to_string(),
            summary_en: "Object and bound allocations unloaded cleanly.".to_string(),
            blocking_evidences: Vec::new(),
            next_investigation_zh: "无需操作。".to_string(),
            next_investigation_en: "No action required.".to_string(),
        };
    }

    // Direct business leases (`Lease`) vs indirect retention (`Retention` / `Reference` / Pool / Bundle)
    let direct_leases: Vec<&EdgeIntervalRecord> = st
        .edges
        .values()
        .filter(|e| {
            st.active_hold(e)
                && e.target_kind == GraphNodeKind::Asset
                && e.target_id == obj.runtime_id
                && e.semantic == EdgeSemantic::Lease
        })
        .collect();

    let non_unknown_roots: Vec<&OwnerRecord> =
        roots.iter().filter(|r| !r.is_unknown_root).collect();

    if !direct_leases.is_empty() {
        return WhyNotUnloadedVerdict {
            layer: "ActiveBusinessLease".to_string(),
            summary_zh: format!(
                "仍存在 {} 条直接业务 Lease（涉及 {} 个根 Owner）",
                direct_leases.len(),
                non_unknown_roots.len().max(1)
            ),
            summary_en: format!("Held by {} active business Lease(s)", direct_leases.len()),
            blocking_evidences: paths.into_iter().map(|p| p.join(" ")).collect(),
            next_investigation_zh: "核查上述根 Owner 是否已退出业务阶段但漏调 Release（尤其是已 Closed 的 Owner）。".to_string(),
            next_investigation_en: "Verify whether any root Owner above already exited its lifecycle without calling Release (especially Closed Owners).".to_string(),
        };
    }

    if !non_unknown_roots.is_empty() {
        return WhyNotUnloadedVerdict {
            layer: "DependencyOrCacheOrBundleRetention".to_string(),
            summary_zh: format!(
                "直接业务请求已释放，但被 {} 个上游根（对象池/依赖链/UI/Bundle）间接持有",
                non_unknown_roots.len()
            ),
            summary_en: "No direct business lease, but retained via pool, dependency chain, or bundle".to_string(),
            blocking_evidences: paths.into_iter().map(|p| p.join(" ")).collect(),
            next_investigation_zh: "检查对象池清理时机、共享贴图/材质跨系统共持或 AssetBundle 容器释放策略。".to_string(),
            next_investigation_en: "Check object-pool purge timing, cross-system shared material/texture holds, or AssetBundle unload policy.".to_string(),
        };
    }

    // Check `AssetBundle.Unload(false)` stranded asset
    if let Some(bid) = obj.bundle_id {
        if let Some(b) = st.bundles.get(&bid) {
            if b.unloaded_with_false {
                return WhyNotUnloadedVerdict {
                    layer: "DependencyOrCacheOrBundleRetention".to_string(),
                    summary_zh: format!(
                        "所属 Bundle '{}' 调用了 Unload(false)，已加载子对象脱离容器仍驻留内存",
                        b.bundle_name
                    ),
                    summary_en: "Parent AssetBundle unloaded with Unload(false), stranding loaded object".to_string(),
                    blocking_evidences: vec![format!(
                        "Bundle#{} '{}' closed at seq={} with unloadAllLoadedObjects=false",
                        b.bundle_id,
                        b.bundle_name,
                        b.closed_seq.unwrap_or(0)
                    )],
                    next_investigation_zh: "触发 Resources.UnloadUnusedAssets() 或改为引用清零后使用 Unload(true)。".to_string(),
                    next_investigation_en: "Call Resources.UnloadUnusedAssets() or switch to Unload(true) once active references drop to zero.".to_string(),
                };
            }
        }
    }

    if obj.state == ObjectLifecycleState::DestroyRequested {
        let wait_ms = st.as_of_time_ms - obj.destroy_requested_time_ms.unwrap_or(st.as_of_time_ms);
        return WhyNotUnloadedVerdict {
            layer: "EngineDestroyPending".to_string(),
            summary_zh: format!("已发起销毁请求 ({wait_ms:.1} ms)，等待引擎完成异步销毁"),
            summary_en: "Destroy requested; awaiting engine object destruction".to_string(),
            blocking_evidences: vec![format!(
                "DestroyRequested at seq={}",
                obj.destroy_requested_seq.unwrap_or(0)
            )],
            next_investigation_zh: "跟进后续帧引擎原生 ObjectDestroyed 事件及异步上传管线状态。".to_string(),
            next_investigation_en: "Follow subsequent frame ObjectDestroyed events and async GPU upload pipeline state.".to_string(),
        };
    }

    if obj.unload_stage == UnloadStage::UnloadEligible || obj.last_hold_released_seq.is_some() {
        let wait_ms = st.as_of_time_ms - obj.last_hold_released_time_ms.unwrap_or(st.as_of_time_ms);
        return WhyNotUnloadedVerdict {
            layer: "ManagerUnloadNotScheduled".to_string(),
            summary_zh: format!(
                "所有已知持有已于 {:.1} ms 前释放（处于 UnloadEligible），资源管理器尚未调度实际卸载",
                wait_ms.max(0.0)
            ),
            summary_en: "All known holds released; awaiting manager unload / UnloadUnusedAssets schedule".to_string(),
            blocking_evidences: vec![format!(
                "Last hold released at seq={}, policy={}",
                obj.last_hold_released_seq.unwrap_or(0),
                obj.unload_policy
            )],
            next_investigation_zh: "属于延迟卸载缓存窗口或尚未到达切场景 UnloadUnusedAssets 触发点。".to_string(),
            next_investigation_en: "Within deferred-unload cache window or awaiting scene-transition UnloadUnusedAssets.".to_string(),
        };
    }

    WhyNotUnloadedVerdict {
        layer: "Unexplained".to_string(),
        summary_zh: "未观测到有效业务持有边（Unexplained — 可能存在未接入路径、C# 静态字段引用或追踪缺口，不直接判定泄漏）".to_string(),
        summary_en: "Unexplained residency (uninstrumented path, static C# field, or trace gap)".to_string(),
        blocking_evidences: roots
            .iter()
            .map(|r| format!("{} ({})", r.name, r.owner_type))
            .collect(),
        next_investigation_zh: "结合 Memory Snapshot (.snap) 抓取此刻托管/原生根引用链做交叉取证。".to_string(),
        next_investigation_en: "Capture a Memory Snapshot (.snap) at this point to cross-verify Managed/Native GC root chains.".to_string(),
    }
}

// ============================================================================
// 3. Asset Explorer & Asset Detail (Section 11 & 11.1)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssetExplorerRow {
    pub runtime_id: Id64,
    pub content_id: Id64,
    pub asset_key: String,
    pub name: String,
    pub asset_type: String,
    pub state: ObjectLifecycleState,
    pub estimated_bytes: u64,
    pub unique_alloc_bytes: u64,
    pub duplicate_instance_count: usize,
    pub sync_status: SyncPrerequisiteStatus,
    pub first_trigger_owner: String,
    pub first_trigger_intent: Option<RequestIntent>,
    pub current_roots: Vec<String>,
    pub ownership_mode: String, // "Exclusive" | "Shared" | "Unheld" | "UnknownRoot" | "Destroyed"
    pub why_not_unloaded_layer: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssetDetailReport {
    pub as_of_seq: u64,
    pub as_of_time_ms: f64,
    pub object: AssetObjectRecord,
    pub duplicate_runtime_ids: Vec<Id64>,
    pub active_roots: Vec<OwnerRecord>,
    pub active_root_paths: Vec<Vec<String>>,
    pub ownership_mode: String,
    pub why_not_unloaded: WhyNotUnloadedVerdict,
    pub current_incoming_holds: Vec<EdgeIntervalRecord>,
    pub historical_holds: Vec<EdgeIntervalRecord>,
    pub outgoing_dependencies: Vec<EdgeIntervalRecord>,
    pub catalog_dependencies: Vec<EdgeIntervalRecord>,
    pub memory_bindings: Vec<(EdgeIntervalRecord, Option<AllocationRecord>)>,
    pub related_operations: Vec<OperationRecord>,
    pub coverage_notes: Vec<String>,
    pub entity_names: FxHashMap<String, String>,
}

pub fn query_assets(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
    search: Option<&str>,
    include_destroyed: bool,
) -> Vec<AssetExplorerRow> {
    let st = session.state_at(as_of_seq);
    let q = search.unwrap_or("").trim().to_lowercase();
    let empty = FxHashSet::default();

    let mut content_alive_counts: FxHashMap<Id64, usize> = FxHashMap::default();
    for o in st.objects.values() {
        if o.is_alive() {
            *content_alive_counts.entry(o.content_id).or_insert(0) += 1;
        }
    }

    let mut rows = Vec::new();
    for o in st.objects.values() {
        if !include_destroyed && !o.is_alive() {
            continue;
        }
        let bundle_matches = o
            .bundle_id
            .and_then(|bid| st.bundles.get(&bid))
            .map(|b| {
                b.bundle_name.to_lowercase().contains(&q)
                    || format!("bundle:{}", b.bundle_id.0) == q
            })
            .unwrap_or(false);
        if !q.is_empty()
            && !o.name.to_lowercase().contains(&q)
            && !o.asset_key.to_lowercase().contains(&q)
            && !o.asset_type.to_lowercase().contains(&q)
            && !bundle_matches
        {
            continue;
        }

        let (roots, _) =
            find_reaching_roots_and_paths(&st, GraphNodeKind::Asset, o.runtime_id, &empty, &empty);
        let non_unk: Vec<&OwnerRecord> = roots.iter().filter(|r| !r.is_unknown_root).collect();
        let ownership_mode = if !o.is_alive() {
            "Destroyed".to_string()
        } else if non_unk.len() == 1 && roots.len() == 1 {
            "Exclusive".to_string()
        } else if non_unk.len() > 1 {
            "Shared".to_string()
        } else if roots.iter().any(|r| r.is_unknown_root) {
            "UnknownRoot".to_string()
        } else {
            "Unheld".to_string()
        };

        let uniq_alloc: u64 = st
            .edges
            .values()
            .filter(|e| {
                e.semantic == EdgeSemantic::MemoryBinding
                    && e.source_id == o.runtime_id
                    && e.is_active_at(st.as_of_seq)
            })
            .filter_map(|e| st.allocations.get(&e.target_id))
            .filter(|a| a.is_live())
            .map(|a| a.bytes)
            .sum();

        let why = explain_why_not_unloaded(&st, o);

        rows.push(AssetExplorerRow {
            runtime_id: o.runtime_id,
            content_id: o.content_id,
            asset_key: o.asset_key.clone(),
            name: o.name.clone(),
            asset_type: o.asset_type.clone(),
            state: o.state,
            estimated_bytes: o.total_estimated_bytes(),
            unique_alloc_bytes: uniq_alloc,
            duplicate_instance_count: content_alive_counts.get(&o.content_id).copied().unwrap_or(1),
            sync_status: o.sync_status,
            first_trigger_owner: o
                .first_load_cause
                .as_ref()
                .map(|c| c.root_owner_name.clone())
                .unwrap_or_else(|| "<Unknown>".to_string()),
            first_trigger_intent: o.first_load_cause.as_ref().map(|c| c.root_intent),
            current_roots: roots.iter().map(|r| r.name.clone()).collect(),
            ownership_mode,
            why_not_unloaded_layer: why.layer,
        });
    }

    rows.sort_by(|a, b| {
        b.unique_alloc_bytes
            .max(b.estimated_bytes)
            .cmp(&a.unique_alloc_bytes.max(a.estimated_bytes))
            .then_with(|| a.runtime_id.cmp(&b.runtime_id))
    });
    rows
}

pub fn query_asset_detail(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
    runtime_id: Id64,
) -> Option<AssetDetailReport> {
    let st = session.state_at(as_of_seq);
    let obj = st.objects.get(&runtime_id)?.clone();
    let empty = FxHashSet::default();
    let (active_roots, active_root_paths) =
        find_reaching_roots_and_paths(&st, GraphNodeKind::Asset, runtime_id, &empty, &empty);
    let non_unk = active_roots.iter().filter(|r| !r.is_unknown_root).count();
    let ownership_mode = if !obj.is_alive() {
        "Destroyed".to_string()
    } else if non_unk == 1 && active_roots.len() == 1 {
        "Exclusive".to_string()
    } else if non_unk > 1 {
        "Shared".to_string()
    } else if active_roots.iter().any(|r| r.is_unknown_root) {
        "UnknownRoot".to_string()
    } else {
        "Unheld".to_string()
    };

    let duplicate_runtime_ids: Vec<Id64> = st
        .objects
        .values()
        .filter(|o| o.content_id == obj.content_id && o.runtime_id != runtime_id && o.is_alive())
        .map(|o| o.runtime_id)
        .collect();

    let mut current_incoming_holds = Vec::new();
    let mut historical_holds = Vec::new();
    let mut outgoing_dependencies = Vec::new();
    let mut catalog_dependencies = Vec::new();
    let mut memory_bindings = Vec::new();

    for e in st.edges.values() {
        if e.target_kind == GraphNodeKind::Asset
            && e.target_id == runtime_id
            && e.semantic.is_holding_edge()
        {
            if st.active_hold(e) {
                current_incoming_holds.push(e.clone());
            }
            historical_holds.push(e.clone());
        } else if e.source_kind == GraphNodeKind::Asset && e.source_id == runtime_id {
            match e.semantic {
                EdgeSemantic::CatalogDependency => catalog_dependencies.push(e.clone()),
                EdgeSemantic::MemoryBinding => {
                    let alloc = st.allocations.get(&e.target_id).cloned();
                    memory_bindings.push((e.clone(), alloc));
                }
                _ => outgoing_dependencies.push(e.clone()),
            }
        }
    }

    let related_operations: Vec<OperationRecord> = st
        .operations
        .values()
        .filter(|op| {
            op.asset_key == obj.asset_key
                || obj
                    .first_load_cause
                    .as_ref()
                    .map_or(false, |c| c.trigger_op_id == op.op_id || c.root_request_id == op.root_request_id)
        })
        .cloned()
        .collect();

    let mut coverage_notes = Vec::new();
    if st.graph_tainted_by_gap {
        coverage_notes.push("会话曾出现事件缓冲溢出 Gap，历史区间可能不完整。".to_string());
    }
    if obj.sync_status != SyncPrerequisiteStatus::VerifiedSync {
        coverage_notes.push(format!(
            "该资源路径同步前提状态为 {:?}，因果边可能受异步边界影响。",
            obj.sync_status
        ));
    }

    let why_not_unloaded = explain_why_not_unloaded(&st, &obj);

    let mut entity_names: FxHashMap<String, String> = FxHashMap::default();
    for o in st.owners.values() {
        entity_names.insert(format!("Owner:{}", o.owner_id), o.name.clone());
    }
    for a in st.objects.values() {
        entity_names.insert(format!("Asset:{}", a.runtime_id), a.name.clone());
        entity_names.insert(format!("RuntimeAsset:{}", a.runtime_id), a.name.clone());
    }
    for b in st.bundles.values() {
        entity_names.insert(format!("Bundle:{}", b.bundle_id), b.bundle_name.clone());
    }

    Some(AssetDetailReport {
        as_of_seq: st.as_of_seq,
        as_of_time_ms: st.as_of_time_ms,
        object: obj,
        duplicate_runtime_ids,
        active_roots,
        active_root_paths,
        ownership_mode,
        why_not_unloaded,
        current_incoming_holds,
        historical_holds,
        outgoing_dependencies,
        catalog_dependencies,
        memory_bindings,
        related_operations,
        coverage_notes,
        entity_names,
    })
}

// ============================================================================
// 4. Owner Explorer & Release Simulator `Reach(G, R) \ Reach(G - E', R)` (Section 12.2)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OwnerExplorerRow {
    pub owner_id: Id64,
    pub owner_type: String,
    pub name: String,
    pub is_active: bool,
    pub opened_seq: u64,
    pub closed_seq: Option<u64>,
    pub direct_holds_count: usize,
    pub reachable_assets_count: usize,
    pub exclusive_alloc_bytes: u64,
    pub shared_alloc_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReleaseSimulationReport {
    pub as_of_seq: u64,
    pub dropped_owner_ids: Vec<Id64>,
    pub dropped_edge_ids: Vec<Id64>,
    /// Tier 1: Confirmed ledger fact — assets losing ALL active holding paths from root set `R`
    pub logically_unheld_assets: Vec<AssetExplorerRow>,
    pub logically_unheld_estimated_bytes: u64,
    /// Tier 2: Deduplicated `AllocationId`s whose *every* bound live asset becomes unheld (excluding `Unload(false)` stranded)
    pub estimated_reclaimable_allocations: Vec<AllocationRecord>,
    pub estimated_reclaimable_bytes: u64,
    /// Assets reachable from the dropped owner(s) that remain blocked by co-owners or `UnknownRoot`
    pub still_blocked_assets: Vec<(String, Vec<String>)>,
}

fn compute_reachable_assets_from_roots(
    st: &LedgerState,
    excluded_owners: &FxHashSet<Id64>,
    excluded_edges: &FxHashSet<Id64>,
) -> FxHashSet<Id64> {
    let (fwd, _) = build_active_holding_graph(st, excluded_owners, excluded_edges);
    let mut visited: FxHashSet<NodeKey> = FxHashSet::default();
    let mut q = VecDeque::new();

    for owner in st.owners.values() {
        if owner.owner_id != Id64::UNKNOWN_ROOT_OWNER && excluded_owners.contains(&owner.owner_id) {
            continue;
        }
        let nk = if owner.is_unknown_root {
            NodeKey(GraphNodeKind::UnknownRoot, owner.owner_id)
        } else {
            NodeKey(GraphNodeKind::Owner, owner.owner_id)
        };
        if fwd.contains_key(&nk) && visited.insert(nk) {
            q.push_back(nk);
        }
    }

    let mut reached_assets = FxHashSet::default();
    while let Some(cur) = q.pop_front() {
        if cur.0 == GraphNodeKind::Asset {
            reached_assets.insert(cur.1);
        }
        if let Some(nexts) = fwd.get(&cur) {
            for (nxt, _) in nexts {
                if visited.insert(*nxt) {
                    q.push_back(*nxt);
                }
            }
        }
    }
    reached_assets
}

pub fn simulate_release(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
    drop_owner_ids: &[Id64],
    drop_edge_ids: &[Id64],
) -> ReleaseSimulationReport {
    let st = session.state_at(as_of_seq);
    let empty_o = FxHashSet::default();
    let empty_e = FxHashSet::default();
    let drop_o: FxHashSet<Id64> = drop_owner_ids
        .iter()
        .copied()
        .filter(|id| *id != Id64::UNKNOWN_ROOT_OWNER)
        .collect();
    let drop_e: FxHashSet<Id64> = drop_edge_ids.iter().copied().collect();

    let reach_before = compute_reachable_assets_from_roots(&st, &empty_o, &empty_e);
    let reach_after = compute_reachable_assets_from_roots(&st, &drop_o, &drop_e);

    let lost_ids: FxHashSet<Id64> = reach_before.difference(&reach_after).copied().collect();
    let all_rows = query_assets(session, Some(st.as_of_seq), None, false);
    let logically_unheld_assets: Vec<AssetExplorerRow> = all_rows
        .iter()
        .filter(|r| lost_ids.contains(&r.runtime_id))
        .cloned()
        .collect();
    let logically_unheld_estimated_bytes: u64 = logically_unheld_assets
        .iter()
        .map(|a| a.estimated_bytes)
        .sum();

    // Unique Allocation deduplication: an allocation is reclaimable ONLY if every live asset bound to it is in `lost_ids`
    // AND none of those assets are stranded by an already-closed `Bundle.Unload(false)` without an explicit unload pass!
    let mut alloc_bound_live_assets: FxHashMap<Id64, Vec<Id64>> = FxHashMap::default();
    for e in st.edges.values() {
        if e.semantic == EdgeSemantic::MemoryBinding && e.is_active_at(st.as_of_seq) {
            if let Some(obj) = st.objects.get(&e.source_id) {
                if obj.is_alive() {
                    alloc_bound_live_assets
                        .entry(e.target_id)
                        .or_default()
                        .push(obj.runtime_id);
                }
            }
        }
    }

    let mut estimated_reclaimable_allocations = Vec::new();
    let mut estimated_reclaimable_bytes = 0u64;
    for (aid, bound_rids) in &alloc_bound_live_assets {
        if !bound_rids.is_empty() && bound_rids.iter().all(|rid| lost_ids.contains(rid)
            && !st.objects[rid].bundle_id.and_then(|id| st.bundles.get(&id)).is_some_and(|b| b.unloaded_with_false)) {
            if let Some(al) = st.allocations.get(aid) {
                if al.is_live() {
                    estimated_reclaimable_bytes =
                        estimated_reclaimable_bytes.saturating_add(al.bytes);
                    estimated_reclaimable_allocations.push(al.clone());
                }
            }
        }
    }

    // Also identify assets that were held by `drop_owner_ids` before, yet STILL remain reachable in `reach_after`!
    // A removed edge can affect descendants even if another path keeps them alive.
    let (forward,_) = build_active_holding_graph(&st,&empty_o,&empty_e);
    let mut queue: VecDeque<_> = st.edges.values().filter(|e| drop_e.contains(&e.edge_id) && st.active_hold(e))
        .map(|e| NodeKey(e.target_kind,e.target_id)).collect();
    let mut affected = FxHashSet::default();
    while let Some(key) = queue.pop_front() {
        if affected.insert(key) {
            if let Some(next)=forward.get(&key) { queue.extend(next.iter().map(|(k,_)| *k)); }
        }
    }
    let mut still_blocked_assets = Vec::new();
    for r in &all_rows {
        if reach_after.contains(&r.runtime_id) {
            let (roots_before, _) = find_reaching_roots_and_paths(
                &st,
                GraphNodeKind::Asset,
                r.runtime_id,
                &empty_o,
                &empty_e,
            );
            if affected.contains(&NodeKey(GraphNodeKind::Asset,r.runtime_id)) || roots_before.iter().any(|o| drop_o.contains(&o.owner_id)) {
                let (roots_after, _) = find_reaching_roots_and_paths(
                    &st,
                    GraphNodeKind::Asset,
                    r.runtime_id,
                    &drop_o,
                    &drop_e,
                );
                still_blocked_assets.push((
                    format!("{} [{}]", r.name, r.asset_type),
                    roots_after.into_iter().map(|o| o.name).collect(),
                ));
            }
        }
    }

    ReleaseSimulationReport {
        as_of_seq: st.as_of_seq,
        dropped_owner_ids: drop_owner_ids.to_vec(),
        dropped_edge_ids: drop_edge_ids.to_vec(),
        logically_unheld_assets,
        logically_unheld_estimated_bytes,
        estimated_reclaimable_allocations,
        estimated_reclaimable_bytes,
        still_blocked_assets,
    }
}

pub fn query_owners(session: &LoadedLifetimeSession, as_of_seq: Option<u64>) -> Vec<OwnerExplorerRow> {
    let st = session.state_at(as_of_seq);
    let (fwd, _) = build_active_holding_graph(&st, &FxHashSet::default(), &FxHashSet::default());
    let mut rows = Vec::new();

    for owner in st.owners.values() {
        if owner.is_unknown_root {
            let nk = NodeKey(GraphNodeKind::UnknownRoot, owner.owner_id);
            if !fwd.contains_key(&nk) {
                continue;
            }
        }
        let nk = if owner.is_unknown_root {
            NodeKey(GraphNodeKind::UnknownRoot, owner.owner_id)
        } else {
            NodeKey(GraphNodeKind::Owner, owner.owner_id)
        };
        let direct_holds_count = fwd.get(&nk).map_or(0, |v| v.len());

        // BFS from this single owner
        let mut vis = FxHashSet::default();
        let mut q = VecDeque::new();
        vis.insert(nk);
        q.push_back(nk);
        let mut my_assets = Vec::new();
        while let Some(c) = q.pop_front() {
            if c.0 == GraphNodeKind::Asset {
                my_assets.push(c.1);
            }
            if let Some(ns) = fwd.get(&c) {
                for (nxt, _) in ns {
                    if vis.insert(*nxt) {
                        q.push_back(*nxt);
                    }
                }
            }
        }

        let sim = if owner.is_unknown_root {
            None
        } else {
            Some(simulate_release(
                session,
                Some(st.as_of_seq),
                &[owner.owner_id],
                &[],
            ))
        };
        let excl_bytes = sim.as_ref().map_or(0, |s| s.estimated_reclaimable_bytes);

        let mut total_bound_allocs = FxHashSet::default();
        for rid in &my_assets {
            for e in st.edges.values() {
                if e.semantic == EdgeSemantic::MemoryBinding
                    && e.source_id == *rid
                    && e.is_active_at(st.as_of_seq)
                {
                    total_bound_allocs.insert(e.target_id);
                }
            }
        }
        let total_alloc_bytes: u64 = total_bound_allocs
            .iter()
            .filter_map(|aid| st.allocations.get(aid))
            .filter(|a| a.is_live())
            .map(|a| a.bytes)
            .sum();

        rows.push(OwnerExplorerRow {
            owner_id: owner.owner_id,
            owner_type: owner.owner_type.clone(),
            name: owner.name.clone(),
            is_active: owner.closed_seq.is_none(),
            opened_seq: owner.opened_seq,
            closed_seq: owner.closed_seq,
            direct_holds_count,
            reachable_assets_count: my_assets.len(),
            exclusive_alloc_bytes: excl_bytes,
            shared_alloc_bytes: total_alloc_bytes.saturating_sub(excl_bytes),
        });
    }

    rows.sort_by(|a, b| {
        b.exclusive_alloc_bytes
            .add(b.shared_alloc_bytes)
            .cmp(&a.exclusive_alloc_bytes.add(a.shared_alloc_bytes))
    });
    rows
}

trait SatAddHelper {
    fn add(self, rhs: Self) -> Self;
}
impl SatAddHelper for u64 {
    fn add(self, rhs: Self) -> Self {
        self.saturating_add(rhs)
    }
}

// ============================================================================
// 5. Bundle Explorer (Section 11)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BundleExplorerRow {
    pub bundle_id: Id64,
    pub bundle_name: String,
    pub is_open: bool,
    pub unloaded_with_false: bool,
    pub container_bytes: u64,
    pub live_member_objects_count: usize,
    pub live_member_estimated_bytes: u64,
    pub external_blocking_owners: Vec<String>,
}

pub fn query_bundles(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
) -> Vec<BundleExplorerRow> {
    let st = session.state_at(as_of_seq);
    let empty = FxHashSet::default();
    let mut out = Vec::new();

    for b in st.bundles.values() {
        let members: Vec<&AssetObjectRecord> = st
            .objects
            .values()
            .filter(|o| o.bundle_id == Some(b.bundle_id) && o.is_alive())
            .collect();
        let mut blockers = FxHashSet::default();
        for m in &members {
            let (roots, _) = find_reaching_roots_and_paths(
                &st,
                GraphNodeKind::Asset,
                m.runtime_id,
                &empty,
                &empty,
            );
            for r in roots {
                blockers.insert(r.name);
            }
        }
        let mut external_blocking_owners: Vec<String> = blockers.into_iter().collect();
        external_blocking_owners.sort();

        out.push(BundleExplorerRow {
            bundle_id: b.bundle_id,
            bundle_name: b.bundle_name.clone(),
            is_open: b.is_open,
            unloaded_with_false: b.unloaded_with_false,
            container_bytes: b.container_bytes,
            live_member_objects_count: members.len(),
            live_member_estimated_bytes: members.iter().map(|m| m.total_estimated_bytes()).sum(),
            external_blocking_owners,
        });
    }
    out.sort_by(|a, b| {
        (b.unloaded_with_false && b.live_member_objects_count > 0)
            .cmp(&(a.unloaded_with_false && a.live_member_objects_count > 0))
            .then_with(|| (b.live_member_objects_count > 0).cmp(&(a.live_member_objects_count > 0)))
            .then_with(|| b.live_member_estimated_bytes.cmp(&a.live_member_estimated_bytes))
            .then_with(|| b.container_bytes.cmp(&a.container_bytes))
    });
    out
}

pub fn fmt_byte_seconds(mib_s: f64) -> String {
    if mib_s >= 0.1 {
        format!("{mib_s:.2} MiB·s")
    } else if mib_s >= 0.0001 {
        format!("{:.2} KiB·s", mib_s * 1024.0)
    } else if mib_s > 0.0 {
        format!("{:.0} B·s", mib_s * 1_048_576.0)
    } else {
        "0 B·s".to_string()
    }
}

// ============================================================================
// 6. Preload Causality & Piecewise Exclusive `MiB·s` Residency Cost (Section 13)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreloadAssetRow {
    pub runtime_id: Id64,
    pub name: String,
    pub asset_type: String,
    pub preload_owner: String,
    pub ready_time_ms: f64,
    pub first_demand_time_ms: Option<f64>,
    pub lead_time_ms: Option<f64>,
    /// `"Claimed"` | `"Unclaimed"` | `"RightTruncated"`
    pub claim_status: String,
    pub attributed_bytes: u64,
    /// Exact piecewise integral of `(exclusive_preload_bytes / 1048576) * dt_seconds`
    /// over intervals where ONLY `Preload` roots hold the asset!
    pub exclusive_preload_mib_seconds: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreloadAuditReport {
    pub experimental_sync_mode_warning_zh: String,
    pub experimental_sync_mode_warning_en: String,
    pub total_preloaded_assets: usize,
    pub claimed_count: usize,
    pub unclaimed_count: usize,
    pub right_truncated_count: usize,
    pub total_exclusive_preload_mib_seconds: f64,
    pub rows: Vec<PreloadAssetRow>,
}

pub fn analyze_preloads(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
) -> PreloadAuditReport {
    let cap_seq = as_of_seq.unwrap_or_else(|| session.max_seq()).min(session.max_seq());
    let final_st = session.state_at(Some(cap_seq));

    // Identify all assets whose immutable `first_load_cause.root_intent == RequestIntent::Preload`
    let preload_rids: Vec<Id64> = final_st
        .objects
        .values()
        .filter(|o| {
            o.first_load_cause
                .as_ref()
                .map_or(false, |c| c.root_intent == RequestIntent::Preload)
        })
        .map(|o| o.runtime_id)
        .collect();

    let mut byte_seconds = FxHashMap::<Id64, f64>::default();
    let mut peak = FxHashMap::<Id64, u64>::default();
    // Piecewise exact integration across event timestamps `[t_i, t_{i+1})`!
    let mut first_demand_ms_map: FxHashMap<Id64, f64> = FxHashMap::default();

    let mut sim = session.baseline.clone();
    let relevant_evs: Vec<&TraceEvent> = session
        .events
        .iter()
        .filter(|e| e.seq <= cap_seq)
        .collect();

    for idx in 0..relevant_evs.len() {
        let ev = relevant_evs[idx];
        sim.apply_event(ev);
        let next_ms = if idx + 1 < relevant_evs.len() {
            relevant_evs[idx + 1].monotonic_ms
        } else {
            sim.as_of_time_ms
        };
        let dt_ms = (next_ms - ev.monotonic_ms).max(0.0);

        // Traverse each intent once per interval. A request on the edge takes precedence
        // over the historical role of its owner.
        let (forward,_) = build_active_holding_graph(&sim,&FxHashSet::default(),&FxHashSet::default());
        let mut queue = VecDeque::new();
        let mut delivered = FxHashMap::default();
        for r in sim.requests.values() {
            if let Some(rid) = r.delivered_runtime_id {
                let current = delivered.entry((r.owner_id, rid)).or_insert(r);
                if r.begin_seq > current.begin_seq {
                    *current = r;
                }
                if r.intent == RequestIntent::Demand {
                    first_demand_ms_map.entry(rid).or_insert(ev.monotonic_ms);
                }
            }
        }
        for (key,children) in &forward {
            if !matches!(key.0,GraphNodeKind::Owner|GraphNodeKind::UnknownRoot) { continue; }
            for (next,e) in children {
                let request = e.request_id.and_then(|id|sim.requests.get(&id));
                let intent = request.or_else(|| delivered.get(&(key.1, next.1)).copied()).map(|r|r.intent);
                let preload = intent == Some(RequestIntent::Preload);
                let flag = if key.0==GraphNodeKind::UnknownRoot {4u8} else if preload {1} else {2};
                queue.push_back((*next,flag));
            }
        }
        let mut flags=FxHashMap::<NodeKey,u8>::default();
        while let Some((key,flag))=queue.pop_front() {
            let mask=flags.entry(key).or_default();
            if *mask & flag != 0 { continue; }
            *mask |= flag;
            if let Some(children)=forward.get(&key) {
                queue.extend(children.iter().map(|(next,_)| (*next,flag)));
            }
        }
        let mut exclusive=FxHashSet::default();
        for &rid in &preload_rids {
            let Some(obj)=sim.objects.get(&rid) else {continue};
            if obj.ready_seq.is_none() || !obj.is_alive() {continue;}
            let flag=flags.get(&NodeKey(GraphNodeKind::Asset,rid)).copied().unwrap_or_default();
            if flag & 2 != 0 { first_demand_ms_map.entry(rid).or_insert(ev.monotonic_ms); }
            if flag==1 {
                exclusive.insert(rid);
            }
        }
        let mut bindings=FxHashMap::<Id64,FxHashSet<Id64>>::default();
        let mut measured=FxHashSet::default();
        for e in sim.edges.values().filter(|e|e.semantic==EdgeSemantic::MemoryBinding) {
            measured.insert(e.source_id);
            if active_binding(&sim,e) && sim.objects.get(&e.source_id).is_some_and(|o|o.is_alive()) {
                bindings.entry(e.target_id).or_default().insert(e.source_id);
            }
        }
        let mut amounts=FxHashMap::<Id64,u64>::default();
        for (aid,owners) in bindings {
            if !owners.is_subset(&exclusive) {continue;}
            let bytes=sim.allocations[&aid].bytes;
            let mut owners:Vec<_>=owners.into_iter().collect();
            owners.sort_by_key(|id|id.0);
            let count=owners.len() as u64;
            for (i,rid) in owners.into_iter().enumerate() {
                *amounts.entry(rid).or_default() += bytes/count + u64::from((i as u64)<bytes%count);
            }
        }
        for rid in exclusive {
            let bytes=if measured.contains(&rid) { amounts.get(&rid).copied().unwrap_or(0) }
                else {sim.objects[&rid].total_estimated_bytes()};
            *byte_seconds.entry(rid).or_default() += bytes as f64 * dt_ms / 1000.0;
            let max=peak.entry(rid).or_default();
            *max=(*max).max(bytes);
        }
    }

    // When scrubbing to an earlier `as_of_seq < session.max_seq()`, the future is not yet observed
    // (`RightTruncated`), so live pending preloads must NOT be prematurely condemned as `"Unclaimed"`!
    let session_ended =
        session.manifest.status == SessionStatus::Complete && cap_seq >= session.max_seq();
    let mut rows = Vec::new();
    let mut claimed_count = 0usize;
    let mut unclaimed_count = 0usize;
    let mut right_truncated_count = 0usize;
    let mut total_mib_s = 0.0f64;

    for rid in preload_rids {
        let obj = &final_st.objects[&rid];
        let ready_ms = obj.ready_time_ms.unwrap_or(obj.born_time_ms);
        let first_demand = first_demand_ms_map.get(&rid).copied();
        let lead_time_ms = first_demand.map(|d| (d - ready_ms).max(0.0));

        let alloc_bytes = peak.get(&rid).copied().unwrap_or(0);
        let mib_s = byte_seconds.get(&rid).copied().unwrap_or(0.0) / (1024.0 * 1024.0);
        total_mib_s += mib_s;

        let claim_status = if first_demand.is_some() {
            claimed_count += 1;
            "Claimed".to_string()
        } else if session_ended || !obj.is_alive() {
            unclaimed_count += 1;
            "Unclaimed".to_string()
        } else {
            right_truncated_count += 1;
            "RightTruncated".to_string()
        };

        rows.push(PreloadAssetRow {
            runtime_id: rid,
            name: obj.name.clone(),
            asset_type: obj.asset_type.clone(),
            preload_owner: obj
                .first_load_cause
                .as_ref()
                .map(|c| c.root_owner_name.clone())
                .unwrap_or_default(),
            ready_time_ms: ready_ms,
            first_demand_time_ms: first_demand,
            lead_time_ms,
            claim_status,
            attributed_bytes: alloc_bytes,
            exclusive_preload_mib_seconds: mib_s,
        });
    }

    rows.sort_by(|a, b| {
        b.exclusive_preload_mib_seconds
            .partial_cmp(&a.exclusive_preload_mib_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    PreloadAuditReport {
        experimental_sync_mode_warning_zh:
            "口径说明：同步加载前提下的追踪会话仅用于定位首次加载因果、持有阻塞路径与独占预加载驻留成本 (MiB·s)，不可用于评价正常异步模式下的帧卡顿或自动推荐预加载 Deadline。"
                .to_string(),
        experimental_sync_mode_warning_en:
            "Scope Note: Sessions recorded under forced synchronous loading are strictly for first-load causality, retention blockers, and exclusive preload residency cost (MiB·s) — do not use them to judge async frame hitches or auto-tune preload deadlines."
                .to_string(),
        total_preloaded_assets: rows.len(),
        claimed_count,
        unclaimed_count,
        right_truncated_count,
        total_exclusive_preload_mib_seconds: total_mib_s,
        rows,
    }
}

// ============================================================================
// 7. Evidence-Backed Diagnostics & Formula-Safe CSV Export (Section 11 & 11.2)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LifetimeDiagnosticItem {
    pub rule_id: String,
    pub severity: String, // "Critical" | "Warning" | "Info"
    pub target_runtime_id: Option<Id64>,
    pub target_owner_id: Option<Id64>,
    pub title_zh: String,
    pub title_en: String,
    pub evidence: String,
    pub estimated_impact_bytes: u64,
    pub recommendation_zh: String,
    pub recommendation_en: String,
}

pub fn run_diagnostics(
    session: &LoadedLifetimeSession,
    as_of_seq: Option<u64>,
) -> Vec<LifetimeDiagnosticItem> {
    let st = session.state_at(as_of_seq);
    let mut items = Vec::new();

    // 1. Ended Owner still holding active Lease(s)
    for owner in st.owners.values() {
        if owner.is_unknown_root || owner.closed_seq.is_none() {
            continue;
        }
        let leaked_edges: Vec<&EdgeIntervalRecord> = st
            .edges
            .values()
            .filter(|e| {
                e.is_active_at(st.as_of_seq)
                    && e.source_kind == GraphNodeKind::Owner
                    && e.source_id == owner.owner_id
                    && e.semantic == EdgeSemantic::Lease
            })
            .collect();
        if !leaked_edges.is_empty() {
            let sim = simulate_release(session, Some(st.as_of_seq), &[owner.owner_id], &[]);
            items.push(LifetimeDiagnosticItem {
                rule_id: "ALT-001-ENDED-OWNER-LEASE".to_string(),
                severity: "Critical".to_string(),
                target_runtime_id: leaked_edges.first().and_then(|e| {
                    (e.target_kind == GraphNodeKind::Asset).then_some(e.target_id)
                }),
                target_owner_id: Some(owner.owner_id),
                title_zh: format!(
                    "已结束业务域 '{}' 仍遗留 {} 条未释放 Lease",
                    owner.name,
                    leaked_edges.len()
                ),
                title_en: format!(
                    "Ended owner '{}' still holds {} unreleased Lease(s)",
                    owner.name,
                    leaked_edges.len()
                ),
                evidence: format!(
                    "OwnerClosed at seq={}, active edgeIds=[{}]",
                    owner.closed_seq.unwrap_or(0),
                    leaked_edges
                        .iter()
                        .take(5)
                        .map(|e| e.edge_id.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                estimated_impact_bytes: sim.estimated_reclaimable_bytes,
                recommendation_zh: "在业务作用域销毁生命周期（OnClose / OnDestroy）核对句柄并补齐 ReleaseHold。".to_string(),
                recommendation_en: "Audit handles during Owner teardown (OnClose / OnDestroy) and ensure ReleaseHold is called.".to_string(),
            });
        }
    }

    // 2. Duplicate live runtime instances of the same `ContentId`
    let mut by_content: FxHashMap<Id64, Vec<&AssetObjectRecord>> = FxHashMap::default();
    for o in st.objects.values().filter(|o| o.is_alive()) {
        by_content.entry(o.content_id).or_default().push(o);
    }
    for (cid, group) in by_content {
        if group.len() > 1 {
            let dup_bytes: u64 = group
                .iter()
                .skip(1)
                .map(|o| o.total_estimated_bytes())
                .sum();
            items.push(LifetimeDiagnosticItem {
                rule_id: "ALT-002-DUPLICATE-CONTENT-INSTANCE".to_string(),
                severity: "Critical".to_string(),
                target_runtime_id: Some(group[0].runtime_id),
                target_owner_id: None,
                title_zh: format!(
                    "同一静态资源 '{}' (ContentId={}) 同时存活 {} 份运行时副本",
                    group[0].name,
                    cid,
                    group.len()
                ),
                title_en: format!(
                    "Asset '{}' (ContentId={}) has {} concurrent live runtime copies",
                    group[0].name,
                    cid,
                    group.len()
                ),
                evidence: format!(
                    "runtimeIds=[{}]",
                    group
                        .iter()
                        .map(|o| o.runtime_id.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                estimated_impact_bytes: dup_bytes,
                recommendation_zh: "排查 Bundle.Unload(false) 后重载或绕过统一缓存的直接 Instantiate/Load。".to_string(),
                recommendation_en: "Check for Bundle.Unload(false) followed by reload, or direct Load/Instantiate bypassing the asset cache.".to_string(),
            });
        }
    }

    // 3. `Bundle.Unload(false)` stranded objects
    for b in st.bundles.values().filter(|b| b.unloaded_with_false) {
        let stranded: Vec<&AssetObjectRecord> = st
            .objects
            .values()
            .filter(|o| o.bundle_id == Some(b.bundle_id) && o.is_alive())
            .collect();
        if !stranded.is_empty() {
            items.push(LifetimeDiagnosticItem {
                rule_id: "ALT-003-BUNDLE-UNLOAD-FALSE".to_string(),
                severity: "Warning".to_string(),
                target_runtime_id: Some(stranded[0].runtime_id),
                target_owner_id: None,
                title_zh: format!(
                    "Bundle '{}' 执行了 Unload(false)，遗留 {} 个未销毁子资源",
                    b.bundle_name,
                    stranded.len()
                ),
                title_en: format!(
                    "Bundle '{}' closed via Unload(false), stranding {} live member asset(s)",
                    b.bundle_name,
                    stranded.len()
                ),
                evidence: format!(
                    "BundleClosed(false) at seq={}, sample runtimeId={}",
                    b.closed_seq.unwrap_or(0),
                    stranded[0].runtime_id
                ),
                estimated_impact_bytes: stranded.iter().map(|o| o.total_estimated_bytes()).sum(),
                recommendation_zh: "若后续再次加载同名 Bundle 将造成双份纹理/网格驻留；建议统一由引用计数归零后执行 Unload(true)。".to_string(),
                recommendation_en: "Reloading this bundle later will duplicate textures/meshes; prefer ref-counted Unload(true) once holds reach zero.".to_string(),
            });
        }
    }

    // 4. Unclaimed or costly preloads
    let preload = analyze_preloads(session, Some(st.as_of_seq));
    for pr in &preload.rows {
        if pr.claim_status == "Unclaimed" || pr.exclusive_preload_mib_seconds >= 2000.0 {
            let cost_str = fmt_byte_seconds(pr.exclusive_preload_mib_seconds);
            items.push(LifetimeDiagnosticItem {
                rule_id: "ALT-004-PRELOAD-COST".to_string(),
                severity: if pr.claim_status == "Unclaimed" {
                    "Warning".to_string()
                } else {
                    "Info".to_string()
                },
                target_runtime_id: Some(pr.runtime_id),
                target_owner_id: None,
                title_zh: format!(
                    "预加载资源 '{}' 状态={}，独占提前驻留成本 {}",
                    pr.name, pr.claim_status, cost_str
                ),
                title_en: format!(
                    "Preloaded asset '{}' status={}, exclusive residency cost {}",
                    pr.name, pr.claim_status, cost_str
                ),
                evidence: format!(
                    "PreloadOwner={}, Ready={:.0}ms, FirstDemand={}",
                    pr.preload_owner,
                    pr.ready_time_ms,
                    pr.first_demand_time_ms
                        .map(|m| format!("{m:.0}ms"))
                        .unwrap_or_else(|| "Never".to_string())
                ),
                estimated_impact_bytes: pr.attributed_bytes,
                recommendation_zh: "评估推迟预加载时机或改为进入前置阶段按需加载，并在正常异步构建中复验帧耗时。".to_string(),
                recommendation_en: "Consider deferring preload timing or switching to on-demand loading, then verify frame times in an async build.".to_string(),
            });
        }
    }

    // 5. ObjectPool / AssetCache retaining assets originally loaded by already-closed business Owners!
    let empty_set = FxHashSet::default();
    let is_pool_or_cache = |o: &OwnerRecord| -> bool {
        let ot = o.owner_type.to_lowercase();
        let on = o.name.to_lowercase();
        ot.contains("pool")
            || ot.contains("cache")
            || on.contains("pool")
            || on.contains("cache")
    };
    let mut pool_retained_by_owner: FxHashMap<Id64, Vec<(&AssetObjectRecord, String)>> =
        FxHashMap::default();
    for obj in st.objects.values().filter(|o| o.is_alive()) {
        let Some(fc) = &obj.first_load_cause else {
            continue;
        };
        let orig_closed = st
            .owners
            .get(&fc.root_owner_id)
            .is_some_and(|orig| orig.closed_seq.is_some() && !is_pool_or_cache(orig));
        if !orig_closed {
            continue;
        }
        let (roots, _) =
            find_reaching_roots_and_paths(&st, GraphNodeKind::Asset, obj.runtime_id, &empty_set, &empty_set);
        let non_unk: Vec<&OwnerRecord> = roots.iter().filter(|r| !r.is_unknown_root).collect();
        if !non_unk.is_empty() && non_unk.iter().all(|r| is_pool_or_cache(r)) {
            for r in non_unk {
                pool_retained_by_owner
                    .entry(r.owner_id)
                    .or_default()
                    .push((obj, fc.root_owner_name.clone()));
            }
        }
    }
    for (pool_oid, mut held_list) in pool_retained_by_owner {
        if let Some(pool_owner) = st.owners.get(&pool_oid) {
            held_list.sort_by(|a, b| b.0.total_estimated_bytes().cmp(&a.0.total_estimated_bytes()));
            let sim = simulate_release(session, Some(st.as_of_seq), &[pool_oid], &[]);
            let est_bytes: u64 = held_list.iter().map(|(o, _)| o.total_estimated_bytes()).sum();
            let impact = sim.estimated_reclaimable_bytes.max(est_bytes);
            let mut closed_origins: Vec<String> = held_list.iter().map(|(_, n)| n.clone()).collect();
            closed_origins.sort();
            closed_origins.dedup();
            items.push(LifetimeDiagnosticItem {
                rule_id: "ALT-006-POOL-CACHE-RETENTION".to_string(),
                severity: "Warning".to_string(),
                target_runtime_id: held_list.first().map(|(o, _)| o.runtime_id),
                target_owner_id: Some(pool_oid),
                title_zh: format!(
                    "对象池/缓存 '{}' 仍在驻留 {} 个已关闭业务域（{}）遗留的资源",
                    pool_owner.name,
                    held_list.len(),
                    closed_origins.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                ),
                title_en: format!(
                    "Pool/Cache '{}' still retains {} asset(s) loaded by closed owner(s) ({})",
                    pool_owner.name,
                    held_list.len(),
                    closed_origins.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                ),
                evidence: format!(
                    "Sample assets: {}",
                    held_list
                        .iter()
                        .take(4)
                        .map(|(o, orig)| format!("{}#{} (from {})", o.name, o.runtime_id, orig))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                estimated_impact_bytes: impact,
                recommendation_zh: "在切出战斗/关闭大型 UI 后按策略收缩或清空对应对象池（如 Purge UIFormInstancePool）并触发 UnloadUnusedAssets。".to_string(),
                recommendation_en: "Trim or purge this pool/cache upon stage/UI exit and trigger UnloadUnusedAssets to reclaim pooled assets.".to_string(),
            });
        }
    }

    // 5. Sync prerequisite violations / trace gaps
    for v in &st.violations {
        items.push(LifetimeDiagnosticItem {
            rule_id: "ALT-005-SYNC-PREREQ-VIOLATION".to_string(),
            severity: "Warning".to_string(),
            target_runtime_id: None,
            target_owner_id: None,
            title_zh: format!("检测到同步加载前提违例 ({:?}): {}", v.status, v.asset_key),
            title_en: format!("Sync-loading prerequisite violation ({:?}): {}", v.status, v.asset_key),
            evidence: format!("seq={}, detail={}", v.seq, v.detail),
            estimated_impact_bytes: 0,
            recommendation_zh: "接入方需将该冷加载路径收口至同步模式，或显式登记为异步边界例外。".to_string(),
            recommendation_en: "Route this cold-load path through synchronous mode during tracing, or register it as an explicit async boundary.".to_string(),
        });
    }

    items.sort_by(|a, b| b.estimated_impact_bytes.cmp(&a.estimated_impact_bytes));
    items
}

fn csv_safe_cell(s: &str) -> String {
    // Prevent CSV formula injection (`=`, `+`, `-`, `@` prefix) per Section 11.2!
    let sanitized = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    format!("\"{}\"", sanitized.replace('"', "\"\""))
}

pub fn export_diagnostics_csv(session_id: &str, as_of_seq: u64, items: &[LifetimeDiagnosticItem]) -> String {
    let mut out = String::from(
        "session_id,as_of_seq,rule_id,severity,runtime_id,owner_id,impact_bytes,title,evidence,recommendation\n",
    );
    for it in items {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            csv_safe_cell(session_id),
            as_of_seq,
            csv_safe_cell(&it.rule_id),
            csv_safe_cell(&it.severity),
            it.target_runtime_id.map(|i| i.to_string()).unwrap_or_default(),
            it.target_owner_id.map(|i| i.to_string()).unwrap_or_default(),
            it.estimated_impact_bytes,
            csv_safe_cell(&it.title_zh),
            csv_safe_cell(&it.evidence),
            csv_safe_cell(&it.recommendation_zh),
        ));
    }
    out
}

// ============================================================================
// 8. Multi-Session Causal Alignment & Compare (Section 11)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContentCompareRow {
    pub content_id: Id64,
    pub name: String,
    pub asset_type: String,
    pub live_count_a: usize,
    pub live_count_b: usize,
    pub bytes_a: u64,
    pub bytes_b: u64,
    pub delta_bytes: i64,
    pub first_owner_b: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LifetimeSessionCompareReport {
    pub session_a: String,
    pub session_b: String,
    pub policy_warning: Option<String>,
    pub peak_unique_bytes_a: u64,
    pub peak_unique_bytes_b: u64,
    pub delta_peak_bytes: i64,
    pub preload_mib_s_a: f64,
    pub preload_mib_s_b: f64,
    pub content_diffs: Vec<ContentCompareRow>,
}

pub fn compare_lifetime_sessions(
    a: &LoadedLifetimeSession,
    b: &LoadedLifetimeSession,
) -> LifetimeSessionCompareReport {
    let ov_a = query_overview(a, None, 24);
    let ov_b = query_overview(b, None, 24);
    let pr_a = analyze_preloads(a, None);
    let pr_b = analyze_preloads(b, None);

    let st_a = a.state_at(None);
    let st_b = b.state_at(None);

    let mut map_a: FxHashMap<Id64, (String, String, usize, u64)> = FxHashMap::default();
    for o in st_a.objects.values().filter(|o| o.is_alive()) {
        let ent = map_a
            .entry(o.content_id)
            .or_insert_with(|| (o.name.clone(), o.asset_type.clone(), 0, 0));
        ent.2 += 1;
        ent.3 = ent.3.saturating_add(o.total_estimated_bytes());
    }

    let mut map_b: FxHashMap<Id64, (String, String, usize, u64, String)> = FxHashMap::default();
    for o in st_b.objects.values().filter(|o| o.is_alive()) {
        let owner = o
            .first_load_cause
            .as_ref()
            .map(|c| c.root_owner_name.clone())
            .unwrap_or_else(|| "<Unknown>".to_string());
        let ent = map_b
            .entry(o.content_id)
            .or_insert_with(|| (o.name.clone(), o.asset_type.clone(), 0, 0, owner));
        ent.2 += 1;
        ent.3 = ent.3.saturating_add(o.total_estimated_bytes());
    }

    let mut all_cids: FxHashSet<Id64> = map_a.keys().copied().collect();
    all_cids.extend(map_b.keys().copied());

    let mut content_diffs = Vec::new();
    for cid in all_cids {
        let (na, ta, ca, ba) = map_a
            .get(&cid)
            .cloned()
            .unwrap_or_else(|| ("".to_string(), "".to_string(), 0, 0));
        let (nb, tb, cb, bb, ob) = map_b
            .get(&cid)
            .cloned()
            .unwrap_or_else(|| (na.clone(), ta.clone(), 0, 0, "-".to_string()));
        if ca == cb && ba == bb {
            continue;
        }
        content_diffs.push(ContentCompareRow {
            content_id: cid,
            name: if !nb.is_empty() { nb } else { na },
            asset_type: if !tb.is_empty() { tb } else { ta },
            live_count_a: ca,
            live_count_b: cb,
            bytes_a: ba,
            bytes_b: bb,
            delta_bytes: bb as i64 - ba as i64,
            first_owner_b: ob,
        });
    }
    content_diffs.sort_by(|x, y| y.delta_bytes.abs().cmp(&x.delta_bytes.abs()));

    let policy_warning = if a.manifest.sync_prerequisite != b.manifest.sync_prerequisite {
        Some(format!(
            "两份会话同步覆盖状态不同 ({:?} vs {:?})，仅可对齐 ContentId 持有与驻留行为，禁止直接对比耗时指标。",
            a.manifest.sync_prerequisite, b.manifest.sync_prerequisite
        ))
    } else {
        None
    };

    LifetimeSessionCompareReport {
        session_a: a.manifest.session_id.clone(),
        session_b: b.manifest.session_id.clone(),
        policy_warning,
        peak_unique_bytes_a: ov_a.peak_unique_alloc_bytes,
        peak_unique_bytes_b: ov_b.peak_unique_alloc_bytes,
        delta_peak_bytes: ov_b.peak_unique_alloc_bytes as i64 - ov_a.peak_unique_alloc_bytes as i64,
        preload_mib_s_a: pr_a.total_exclusive_preload_mib_seconds,
        preload_mib_s_b: pr_b.total_exclusive_preload_mib_seconds,
        content_diffs,
    }
}
