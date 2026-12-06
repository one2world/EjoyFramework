use crate::model::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Frozen point-in-time causal ledger state (used for `baseline`, periodic `checkpoints`, and `as_of_seq` queries).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LedgerState {
    pub as_of_seq: u64,
    pub as_of_time_ms: f64,
    pub owners: BTreeMap<Id64, OwnerRecord>,
    pub requests: BTreeMap<Id64, RequestRecord>,
    pub operations: BTreeMap<Id64, OperationRecord>,
    pub objects: BTreeMap<Id64, AssetObjectRecord>,
    pub bundles: BTreeMap<Id64, BundleRecord>,
    pub allocations: BTreeMap<Id64, AllocationRecord>,
    /// All edge intervals (`[valid_from_seq, valid_to_seq)`) observed up to `as_of_seq`.
    pub edges: BTreeMap<Id64, EdgeIntervalRecord>,
    pub footprint_samples: Vec<FootprintSamplePoint>,
    pub violations: Vec<CoverageViolationRecord>,
    pub gaps: Vec<TraceGapRecord>,
    pub markers: Vec<TraceMarkerRecord>,
    pub ambiguous_releases_count: usize,
    pub graph_tainted_by_gap: bool,
}

impl LedgerState {
    pub fn new() -> Self {
        let mut st = Self::default();
        // Always register the conservative `UnknownRoot` sentinel owner (Section 5.3 & 12.2)
        st.owners.insert(
            Id64::UNKNOWN_ROOT_OWNER,
            OwnerRecord {
                owner_id: Id64::UNKNOWN_ROOT_OWNER,
                owner_type: "UnknownRoot".to_string(),
                name: "<Unknown / Uninstrumented Engine Root>".to_string(),
                parent_owner_id: None,
                site_id: Id64::ZERO,
                opened_seq: 0,
                opened_time_ms: 0.0,
                closed_seq: None,
                closed_time_ms: None,
                is_unknown_root: true,
            },
        );
        st
    }

    pub fn apply_event(&mut self, ev: &TraceEvent) {
        if ev.seq <= self.as_of_seq && self.as_of_seq > 0 {
            return;
        }
        self.as_of_seq = ev.seq;
        self.as_of_time_ms = ev.monotonic_ms;

        match &ev.payload {
            TraceEventPayload::OwnerOpened {
                owner_id,
                owner_type,
                name,
                parent_owner_id,
                site_id,
            } => {
                self.owners.insert(
                    *owner_id,
                    OwnerRecord {
                        owner_id: *owner_id,
                        owner_type: owner_type.clone(),
                        name: name.clone(),
                        parent_owner_id: *parent_owner_id,
                        site_id: *site_id,
                        opened_seq: ev.seq,
                        opened_time_ms: ev.monotonic_ms,
                        closed_seq: None,
                        closed_time_ms: None,
                        is_unknown_root: false,
                    },
                );
            }

            TraceEventPayload::OwnerClosed { owner_id } => {
                if let Some(o) = self.owners.get_mut(owner_id) {
                    // Closing an Owner is diagnostic only — NEVER auto-releases active leases! (Section 3.2)
                    o.closed_seq = Some(ev.seq);
                    o.closed_time_ms = Some(ev.monotonic_ms);
                }
            }

            TraceEventPayload::RequestBegin {
                request_id,
                owner_id,
                asset_key,
                content_id,
                intent,
                site_id,
            } => {
                self.requests.insert(
                    *request_id,
                    RequestRecord {
                        request_id: *request_id,
                        owner_id: *owner_id,
                        asset_key: asset_key.clone(),
                        content_id: *content_id,
                        intent: *intent,
                        site_id: *site_id,
                        route: None,
                        op_id: None,
                        delivered_runtime_id: None,
                        outcome: RequestOutcome::Pending,
                        begin_seq: ev.seq,
                        begin_time_ms: ev.monotonic_ms,
                        ready_seq: None,
                        ready_time_ms: None,
                        end_seq: None,
                        end_time_ms: None,
                    },
                );
            }

            TraceEventPayload::RequestRouted {
                request_id,
                op_id,
                route,
            } => {
                if let Some(r) = self.requests.get_mut(request_id) {
                    r.op_id = *op_id;
                    r.route = Some(*route);
                }
            }

            TraceEventPayload::RequestReady {
                request_id,
                runtime_id,
            } => {
                if let Some(r) = self.requests.get_mut(request_id) {
                    r.ready_seq = Some(ev.seq);
                    r.ready_time_ms = Some(ev.monotonic_ms);
                    r.delivered_runtime_id = Some(*runtime_id);
                }
            }

            TraceEventPayload::RequestEnd {
                request_id,
                outcome,
                delivered_runtime_id,
            } => {
                if let Some(r) = self.requests.get_mut(request_id) {
                    r.outcome = *outcome;
                    if delivered_runtime_id.is_some() {
                        r.delivered_runtime_id = *delivered_runtime_id;
                    }
                    r.end_seq = Some(ev.seq);
                    r.end_time_ms = Some(ev.monotonic_ms);
                }
            }

            TraceEventPayload::OperationBegin {
                op_id,
                trigger_request_id,
                root_request_id,
                parent_op_id,
                asset_key,
                stage,
                execution_mode,
            } => {
                self.operations.insert(
                    *op_id,
                    OperationRecord {
                        op_id: *op_id,
                        trigger_request_id: *trigger_request_id,
                        root_request_id: *root_request_id,
                        parent_op_id: *parent_op_id,
                        asset_key: asset_key.clone(),
                        stage: stage.clone(),
                        execution_mode: *execution_mode,
                        begin_seq: ev.seq,
                        begin_time_ms: ev.monotonic_ms,
                        end_seq: None,
                        end_time_ms: None,
                        succeeded: None,
                    },
                );
            }

            TraceEventPayload::OperationEnd { op_id, succeeded } => {
                if let Some(op) = self.operations.get_mut(op_id) {
                    op.end_seq = Some(ev.seq);
                    op.end_time_ms = Some(ev.monotonic_ms);
                    op.succeeded = Some(*succeeded);
                }
            }

            TraceEventPayload::ObjectBorn {
                runtime_id,
                content_id,
                asset_key,
                name,
                asset_type,
                bundle_id,
                instance_id_hint,
                estimated_cpu_bytes,
                estimated_gpu_bytes,
                provenance,
                sync_status,
                root_request_id,
                trigger_op_id,
                parent_op_id,
                site_id,
            } => {
                let first_load_cause = root_request_id.map(|rreq| {
                    let (root_owner_id, root_owner_name, root_intent) = self
                        .requests
                        .get(&rreq)
                        .map(|req| {
                            let oname = self
                                .owners
                                .get(&req.owner_id)
                                .map(|o| o.name.clone())
                                .unwrap_or_else(|| format!("Owner#{}", req.owner_id));
                            (req.owner_id, oname, req.intent)
                        })
                        .unwrap_or((
                            Id64::UNKNOWN_ROOT_OWNER,
                            "<UnknownRoot>".to_string(),
                            RequestIntent::Unknown,
                        ));
                    FirstLoadCause {
                        root_request_id: rreq,
                        root_owner_id,
                        root_owner_name,
                        root_intent,
                        trigger_op_id: trigger_op_id.unwrap_or(Id64::ZERO),
                        parent_op_id: *parent_op_id,
                        site_id: *site_id,
                        first_seq: ev.seq,
                        first_time_ms: ev.monotonic_ms,
                        provenance: *provenance,
                    }
                });

                self.objects.insert(
                    *runtime_id,
                    AssetObjectRecord {
                        runtime_id: *runtime_id,
                        content_id: *content_id,
                        asset_key: asset_key.clone(),
                        name: name.clone(),
                        asset_type: asset_type.clone(),
                        bundle_id: *bundle_id,
                        instance_id_hint: *instance_id_hint,
                        state: ObjectLifecycleState::Born,
                        unload_stage: UnloadStage::None,
                        unload_policy: "Default".to_string(),
                        estimated_cpu_bytes: *estimated_cpu_bytes,
                        estimated_gpu_bytes: *estimated_gpu_bytes,
                        provenance: *provenance,
                        sync_status: *sync_status,
                        first_load_cause,
                        born_seq: ev.seq,
                        born_time_ms: ev.monotonic_ms,
                        ready_seq: None,
                        ready_time_ms: None,
                        destroy_requested_seq: None,
                        destroy_requested_time_ms: None,
                        destroyed_seq: None,
                        destroyed_time_ms: None,
                        last_hold_released_seq: None,
                        last_hold_released_time_ms: None,
                    },
                );

                // If native/pre-existing object has no causal request, bind conservative UnknownRoot edge
                if root_request_id.is_none()
                    && matches!(
                        provenance,
                        Provenance::NativeObserved | Provenance::PreExisting | Provenance::Unknown
                    )
                {
                    let synth_edge_id = Id64((1u64 << 62) | runtime_id.0);
                    self.edges.insert(
                        synth_edge_id,
                        EdgeIntervalRecord {
                            edge_id: synth_edge_id,
                            source_kind: GraphNodeKind::UnknownRoot,
                            source_id: Id64::UNKNOWN_ROOT_OWNER,
                            target_kind: GraphNodeKind::Asset,
                            target_id: *runtime_id,
                            semantic: EdgeSemantic::Retention,
                            state: HoldState::Active,
                            reason: "UnexplainedNativeRoot".to_string(),
                            provider: "EngineHook".to_string(),
                            evidence: *provenance,
                            request_id: None,
                            create_site_id: *site_id,
                            remove_site_id: None,
                            slot: None,
                            valid_from_seq: ev.seq,
                            valid_from_ms: ev.monotonic_ms,
                            valid_to_seq: None,
                            valid_to_ms: None,
                        },
                    );
                }
            }

            TraceEventPayload::ObjectReady { runtime_id } => {
                if let Some(obj) = self.objects.get_mut(runtime_id) {
                    obj.state = ObjectLifecycleState::Ready;
                    if obj.ready_seq.is_none() {
                        obj.ready_seq = Some(ev.seq);
                        obj.ready_time_ms = Some(ev.monotonic_ms);
                    }
                }
            }

            TraceEventPayload::ObjectDestroyRequested { runtime_id } => {
                if let Some(obj) = self.objects.get_mut(runtime_id) {
                    obj.state = ObjectLifecycleState::DestroyRequested;
                    obj.destroy_requested_seq = Some(ev.seq);
                    obj.destroy_requested_time_ms = Some(ev.monotonic_ms);
                }
            }

            TraceEventPayload::ObjectDestroyed { runtime_id } => {
                if let Some(obj) = self.objects.get_mut(runtime_id) {
                    obj.state = ObjectLifecycleState::Destroyed;
                    obj.destroyed_seq = Some(ev.seq);
                    obj.destroyed_time_ms = Some(ev.monotonic_ms);
                }
                // Any still-active holding edge pointing to a force-destroyed object becomes `RevokedDangling`
                // rather than silently cleared! (Section 4.3)
                for e in self.edges.values_mut() {
                    if e.target_kind == GraphNodeKind::Asset
                        && e.target_id == *runtime_id
                        && e.valid_to_seq.is_none()
                        && e.semantic.is_holding_edge()
                    {
                        if e.source_kind == GraphNodeKind::UnknownRoot {
                            e.state = HoldState::Released;
                            e.valid_to_seq = Some(ev.seq);
                            e.valid_to_ms = Some(ev.monotonic_ms);
                        } else {
                            e.state = HoldState::RevokedDangling;
                        }
                    }
                }
            }

            TraceEventPayload::UnloadStageChanged {
                runtime_id,
                stage,
                policy,
            } => {
                if let Some(obj) = self.objects.get_mut(runtime_id) {
                    obj.unload_stage = *stage;
                    obj.unload_policy = policy.clone();
                }
            }

            TraceEventPayload::BundleOpened {
                bundle_id,
                content_id,
                bundle_name,
                file_hash,
                container_bytes,
            } => {
                self.bundles.insert(
                    *bundle_id,
                    BundleRecord {
                        bundle_id: *bundle_id,
                        content_id: *content_id,
                        bundle_name: bundle_name.clone(),
                        file_hash: file_hash.clone(),
                        container_bytes: *container_bytes,
                        is_open: true,
                        unloaded_with_false: false,
                        opened_seq: ev.seq,
                        opened_time_ms: ev.monotonic_ms,
                        closed_seq: None,
                        closed_time_ms: None,
                    },
                );
            }

            TraceEventPayload::BundleClosed {
                bundle_id,
                unload_all_loaded_objects,
            } => {
                if let Some(b) = self.bundles.get_mut(bundle_id) {
                    b.is_open = false;
                    b.unloaded_with_false = !*unload_all_loaded_objects;
                    b.closed_seq = Some(ev.seq);
                    b.closed_time_ms = Some(ev.monotonic_ms);
                }
                // `AssetBundle.Unload(false)` keeps loaded objects alive! Only `Unload(true)` destroys bundle objects.
                if *unload_all_loaded_objects {
                    let member_ids: Vec<Id64> = self
                        .objects
                        .values()
                        .filter(|o| o.bundle_id == Some(*bundle_id) && o.is_alive())
                        .map(|o| o.runtime_id)
                        .collect();
                    for rid in member_ids {
                        if let Some(obj) = self.objects.get_mut(&rid) {
                            obj.state = ObjectLifecycleState::Destroyed;
                            obj.destroyed_seq = Some(ev.seq);
                            obj.destroyed_time_ms = Some(ev.monotonic_ms);
                        }
                        for e in self.edges.values_mut() {
                            if e.target_kind == GraphNodeKind::Asset
                                && e.target_id == rid
                                && e.valid_to_seq.is_none()
                                && e.semantic.is_holding_edge()
                            {
                                e.state = HoldState::RevokedDangling;
                            }
                        }
                    }
                }
            }

            TraceEventPayload::EdgeAdded {
                edge_id,
                source_kind,
                source_id,
                target_kind,
                target_id,
                semantic,
                reason,
                provider,
                evidence,
                request_id,
                site_id,
                slot,
            } => {
                // Slot replacement rule (Section 2.2): if `slot` is non-empty on the same `(source, slot)`, close prior active slot edge first!
                if let Some(ref slot_name) = slot {
                    if !slot_name.is_empty() {
                        for prior in self.edges.values_mut() {
                            if prior.source_kind == *source_kind
                                && prior.source_id == *source_id
                                && prior.slot.as_deref() == Some(slot_name.as_str())
                                && prior.valid_to_seq.is_none()
                            {
                                prior.state = HoldState::Released;
                                prior.valid_to_seq = Some(ev.seq);
                                prior.valid_to_ms = Some(ev.monotonic_ms);
                                prior.remove_site_id = Some(*site_id);
                            }
                        }
                    }
                }

                self.edges.insert(
                    *edge_id,
                    EdgeIntervalRecord {
                        edge_id: *edge_id,
                        source_kind: *source_kind,
                        source_id: *source_id,
                        target_kind: *target_kind,
                        target_id: *target_id,
                        semantic: *semantic,
                        state: HoldState::Active,
                        reason: reason.clone(),
                        provider: provider.clone(),
                        evidence: *evidence,
                        request_id: *request_id,
                        create_site_id: *site_id,
                        remove_site_id: None,
                        slot: slot.clone(),
                        valid_from_seq: ev.seq,
                        valid_from_ms: ev.monotonic_ms,
                        valid_to_seq: None,
                        valid_to_ms: None,
                    },
                );
            }

            TraceEventPayload::EdgeTransferred {
                old_edge_id,
                new_edge_id,
                new_source_kind,
                new_source_id,
                reason,
                site_id,
            } => {
                if let Some(old_e) = self.edges.get_mut(old_edge_id).cloned() {
                    if let Some(mut_old) = self.edges.get_mut(old_edge_id) {
                        mut_old.state = HoldState::Released;
                        mut_old.valid_to_seq = Some(ev.seq);
                        mut_old.valid_to_ms = Some(ev.monotonic_ms);
                        mut_old.remove_site_id = Some(*site_id);
                    }
                    self.edges.insert(
                        *new_edge_id,
                        EdgeIntervalRecord {
                            edge_id: *new_edge_id,
                            source_kind: *new_source_kind,
                            source_id: *new_source_id,
                            target_kind: old_e.target_kind,
                            target_id: old_e.target_id,
                            semantic: old_e.semantic,
                            state: HoldState::Active,
                            reason: reason.clone(),
                            provider: old_e.provider,
                            evidence: old_e.evidence,
                            request_id: old_e.request_id,
                            create_site_id: *site_id,
                            remove_site_id: None,
                            slot: old_e.slot,
                            valid_from_seq: ev.seq,
                            valid_from_ms: ev.monotonic_ms,
                            valid_to_seq: None,
                            valid_to_ms: None,
                        },
                    );
                }
            }

            TraceEventPayload::EdgeRemoved {
                edge_id,
                reason: _,
                site_id,
            } => {
                let mut target_asset_to_check = None;
                if let Some(e) = self.edges.get_mut(edge_id) {
                    if e.valid_to_seq.is_none() {
                        e.state = HoldState::Released;
                        e.valid_to_seq = Some(ev.seq);
                        e.valid_to_ms = Some(ev.monotonic_ms);
                        e.remove_site_id = Some(*site_id);
                        if e.target_kind == GraphNodeKind::Asset && e.semantic.is_holding_edge() {
                            target_asset_to_check = Some(e.target_id);
                        }
                    }
                }
                if let Some(rid) = target_asset_to_check {
                    let any_remaining = self.edges.values().any(|e| {
                        e.target_kind == GraphNodeKind::Asset
                            && e.target_id == rid
                            && e.semantic.is_holding_edge()
                            && e.valid_to_seq.is_none()
                    });
                    if !any_remaining {
                        if let Some(obj) = self.objects.get_mut(&rid) {
                            obj.last_hold_released_seq = Some(ev.seq);
                            obj.last_hold_released_time_ms = Some(ev.monotonic_ms);
                            if obj.unload_stage == UnloadStage::None && obj.is_alive() {
                                obj.unload_stage = UnloadStage::UnloadEligible;
                            }
                        }
                    }
                }
            }

            TraceEventPayload::AmbiguousRelease {
                owner_id: _,
                candidate_edge_ids,
                reason: _,
            } => {
                self.ambiguous_releases_count += 1;
                for cid in candidate_edge_ids {
                    if let Some(e) = self.edges.get_mut(cid) {
                        if e.valid_to_seq.is_none() {
                            e.state = HoldState::AmbiguousReleased;
                        }
                    }
                }
            }

            TraceEventPayload::AllocationAttached {
                allocation_id,
                binding_edge_id,
                runtime_id,
                domain,
                bytes,
                label,
            } => {
                self.allocations
                    .entry(*allocation_id)
                    .or_insert(AllocationRecord {
                        allocation_id: *allocation_id,
                        domain: *domain,
                        bytes: *bytes,
                        label: label.clone(),
                        created_seq: ev.seq,
                        created_time_ms: ev.monotonic_ms,
                        freed_seq: None,
                        freed_time_ms: None,
                    });
                self.edges.insert(
                    *binding_edge_id,
                    EdgeIntervalRecord {
                        edge_id: *binding_edge_id,
                        source_kind: GraphNodeKind::Asset,
                        source_id: *runtime_id,
                        target_kind: GraphNodeKind::Allocation,
                        target_id: *allocation_id,
                        semantic: EdgeSemantic::MemoryBinding,
                        state: HoldState::Active,
                        reason: "MemoryBinding".to_string(),
                        provider: "EngineAllocator".to_string(),
                        evidence: Provenance::NativeObserved,
                        request_id: None,
                        create_site_id: Id64::ZERO,
                        remove_site_id: None,
                        slot: None,
                        valid_from_seq: ev.seq,
                        valid_from_ms: ev.monotonic_ms,
                        valid_to_seq: None,
                        valid_to_ms: None,
                    },
                );
            }

            TraceEventPayload::AllocationDetached { binding_edge_id } => {
                if let Some(e) = self.edges.get_mut(binding_edge_id) {
                    if e.valid_to_seq.is_none() {
                        e.state = HoldState::Released;
                        e.valid_to_seq = Some(ev.seq);
                        e.valid_to_ms = Some(ev.monotonic_ms);
                    }
                }
            }

            TraceEventPayload::AllocationFreed { allocation_id } => {
                if let Some(al) = self.allocations.get_mut(allocation_id) {
                    al.freed_seq = Some(ev.seq);
                    al.freed_time_ms = Some(ev.monotonic_ms);
                }
                for e in self.edges.values_mut() {
                    if e.semantic == EdgeSemantic::MemoryBinding
                        && e.target_id == *allocation_id
                        && e.valid_to_seq.is_none()
                    {
                        e.state = HoldState::Released;
                        e.valid_to_seq = Some(ev.seq);
                        e.valid_to_ms = Some(ev.monotonic_ms);
                    }
                }
            }

            TraceEventPayload::FootprintSample {
                process_footprint_bytes,
                native_bytes,
                managed_bytes,
                gpu_bytes,
            } => {
                self.footprint_samples.push(FootprintSamplePoint {
                    seq: ev.seq,
                    time_ms: ev.monotonic_ms,
                    process_footprint_bytes: *process_footprint_bytes,
                    native_bytes: *native_bytes,
                    managed_bytes: *managed_bytes,
                    gpu_bytes: *gpu_bytes,
                });
            }

            TraceEventPayload::CoverageViolation {
                request_id,
                asset_key,
                status,
                site_id,
                detail,
            } => {
                self.violations.push(CoverageViolationRecord {
                    seq: ev.seq,
                    time_ms: ev.monotonic_ms,
                    request_id: *request_id,
                    asset_key: asset_key.clone(),
                    status: *status,
                    site_id: *site_id,
                    detail: detail.clone(),
                });
            }

            TraceEventPayload::TraceGap {
                dropped_events,
                reason,
            } => {
                self.graph_tainted_by_gap = true;
                self.gaps.push(TraceGapRecord {
                    seq: ev.seq,
                    time_ms: ev.monotonic_ms,
                    dropped_events: *dropped_events,
                    reason: reason.clone(),
                });
            }

            TraceEventPayload::Marker { label } => {
                self.markers.push(TraceMarkerRecord {
                    seq: ev.seq,
                    time_ms: ev.monotonic_ms,
                    frame_id: ev.frame_id,
                    label: label.clone(),
                });
            }
        }
    }

    /// Deterministic 64-bit FNV-1a canonical digest over live objects, bundles, allocations, and active edges
    /// so `TraceSimulator` verifies `live_ledger.state_digest_hex() == replay.state_digest_hex()`!
    pub fn state_digest_hex(&self) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        let mut mix = |bytes: &[u8]| {
            for &b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
        };

        mix(&self.as_of_seq.to_le_bytes());
        for (id, obj) in &self.objects {
            mix(&id.0.to_le_bytes());
            mix(&[obj.state as u8]);
            mix(&obj.estimated_cpu_bytes.to_le_bytes());
            mix(&obj.estimated_gpu_bytes.to_le_bytes());
            if let Some(ref fc) = obj.first_load_cause {
                mix(&fc.root_request_id.0.to_le_bytes());
                mix(&fc.root_owner_id.0.to_le_bytes());
            }
        }
        for (id, b) in &self.bundles {
            mix(&id.0.to_le_bytes());
            mix(&[u8::from(b.is_open), u8::from(b.unloaded_with_false)]);
        }
        for (id, al) in &self.allocations {
            mix(&id.0.to_le_bytes());
            mix(&[u8::from(al.is_live())]);
            mix(&al.bytes.to_le_bytes());
        }
        for (id, e) in &self.edges {
            if e.is_active_at(self.as_of_seq) {
                mix(&id.0.to_le_bytes());
                mix(&e.source_id.0.to_le_bytes());
                mix(&e.target_id.0.to_le_bytes());
                mix(&[e.state as u8]);
            }
        }
        format!("{h:016x}")
    }
}

/// Complete replayable session in memory with automatic periodic `Checkpoints` for fast `as_of_seq` scrubbing.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoadedLifetimeSession {
    pub manifest: SessionManifest,
    pub dictionary: TraceDictionary,
    pub baseline: LedgerState,
    pub events: Vec<TraceEvent>,
    #[serde(skip)]
    pub checkpoints: Vec<(u64, LedgerState)>,
}

impl LoadedLifetimeSession {
    pub const CHECKPOINT_INTERVAL: usize = 250;

    pub fn new(
        manifest: SessionManifest,
        dictionary: TraceDictionary,
        baseline: LedgerState,
        mut events: Vec<TraceEvent>,
    ) -> Self {
        events.sort_by_key(|e| e.seq);
        events.dedup_by_key(|e| e.seq);
        let mut s = Self {
            manifest,
            dictionary,
            baseline,
            events,
            checkpoints: Vec::new(),
        };
        s.rebuild_checkpoints();
        s
    }

    pub fn rebuild_checkpoints(&mut self) {
        self.checkpoints.clear();
        let mut cur = self.baseline.clone();
        self.checkpoints.push((cur.as_of_seq, cur.clone()));
        for (idx, ev) in self.events.iter().enumerate() {
            cur.apply_event(ev);
            if (idx + 1) % Self::CHECKPOINT_INTERVAL == 0 {
                self.checkpoints.push((cur.as_of_seq, cur.clone()));
            }
        }
    }

    pub fn max_seq(&self) -> u64 {
        self.events
            .last()
            .map(|e| e.seq)
            .unwrap_or(self.baseline.as_of_seq)
    }

    /// Reconstructs exact causal ledger state at `target_seq` from the nearest preceding checkpoint!
    pub fn state_at(&self, target_seq: Option<u64>) -> LedgerState {
        let cap_seq = target_seq.unwrap_or_else(|| self.max_seq()).min(self.max_seq());
        let mut state = self
            .checkpoints
            .iter()
            .rev()
            .find(|(s, _)| *s <= cap_seq)
            .map(|(_, st)| st.clone())
            .unwrap_or_else(|| self.baseline.clone());

        let start_after = state.as_of_seq;
        let idx = self.events.partition_point(|e| e.seq <= start_after);
        for ev in &self.events[idx..] {
            if ev.seq > cap_seq {
                break;
            }
            state.apply_event(ev);
        }
        state
    }
}
