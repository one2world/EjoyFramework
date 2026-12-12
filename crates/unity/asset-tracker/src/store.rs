use crate::ledger::{LedgerState, LoadedLifetimeSession};
use crate::model::*;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Connected Unity Player / SDK registration state reported via `Register` / `Heartbeat` (Section 08).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectedLifetimeAgent {
    pub process_id: String,
    pub project: String,
    pub build_id: String,
    pub catalog_revision: String,
    pub platform: String,
    #[serde(default)]
    pub sync_prerequisite: SyncPrerequisiteStatus,
    #[serde(default = "default_policy_rev")]
    pub policy_revision: u32,
    #[serde(default)]
    pub agent_state: AgentTraceState,
    #[serde(default)]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub last_seq: u64,
    #[serde(default)]
    pub async_bypass_count: usize,
    #[serde(default = "Utc::now")]
    pub last_heartbeat_utc: DateTime<Utc>,
    /// Queued control commands awaiting Unity main-thread safe-point poll (`StartTrace`, `StopTrace`, `InsertMarker`)
    #[serde(default)]
    pub pending_commands: Vec<PendingAgentCommand>,
}

fn default_policy_rev() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingAgentCommand {
    pub command_id: String,
    pub method: String, // "StartTrace" | "StopTrace" | "InsertMarker"
    pub session_id: String,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkDescriptor {
    pub ordinal: usize,
    pub first_seq: u64,
    pub last_seq: u64,
    pub event_count: usize,
    pub checksum_fnv64: String,
    pub filename: String,
}

/// Portable single-file `.alt.json` bundle for offline export & replay without a live game! (Section 11.2)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PortableLifetimeArchive {
    pub format_version: u32,
    pub manifest: SessionManifest,
    pub dictionary: TraceDictionary,
    pub baseline: LedgerState,
    pub events: Vec<TraceEvent>,
    pub integrity_digest: String,
}

impl PortableLifetimeArchive {
    pub fn from_loaded(session: &LoadedLifetimeSession) -> Self {
        let end_state = session.state_at(None);
        Self {
            format_version: 1,
            manifest: session.manifest.clone(),
            dictionary: session.dictionary.clone(),
            baseline: session.baseline.clone(),
            events: session.events.clone(),
            integrity_digest: end_state.state_digest_hex(),
        }
    }

    pub fn into_loaded(self) -> LoadedLifetimeSession {
        LoadedLifetimeSession::new(self.manifest, self.dictionary, self.baseline, self.events)
    }
}

fn fnv64_hex(events: &[TraceEvent]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for ev in events {
        for &b in &ev.seq.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        for &b in &ev.transaction_id.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

/// Durable session + append-only chunk store + live RPC control gateway under `<data_dir>/lifetime/`.
pub struct LifetimeTraceStore {
    pub root_dir: PathBuf,
    pub agents: FxHashMap<String, ConnectedLifetimeAgent>,
    pub idempotent_results: FxHashMap<(String, String), serde_json::Value>,
}

impl LifetimeTraceStore {
    pub fn open_or_init<P: AsRef<Path>>(data_dir: P) -> Result<Self> {
        let root_dir = data_dir.as_ref().join("lifetime");
        fs::create_dir_all(root_dir.join("sessions"))?;
        Ok(Self {
            root_dir,
            agents: FxHashMap::default(),
            idempotent_results: FxHashMap::default(),
        })
    }

    fn session_dir(&self, session_id: &str) -> PathBuf {
        self.root_dir.join("sessions").join(session_id)
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionManifest>> {
        let mut out = Vec::new();
        let sdir = self.root_dir.join("sessions");
        if !sdir.exists() {
            return Ok(out);
        }
        for entry in fs::read_dir(&sdir)?.flatten() {
            let mp = entry.path().join("manifest.json");
            if mp.is_file() {
                if let Ok(txt) = fs::read_to_string(&mp) {
                    if let Ok(m) = serde_json::from_str::<SessionManifest>(&txt) {
                        out.push(m);
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            b.created_at_utc
                .cmp(&a.created_at_utc)
                .then_with(|| b.session_id.cmp(&a.session_id))
        });
        Ok(out)
    }

    /// Auto-imports loose `*.alt.json` portable archives from `scan_dir` if their `session_id` isn't already stored.
    pub fn auto_import_loose_archives<P: AsRef<Path>>(&mut self, scan_dir: P) -> usize {
        let dir = scan_dir.as_ref();
        if !dir.is_dir() {
            return 0;
        }
        let existing: rustc_hash::FxHashSet<String> = self
            .list_sessions()
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.session_id)
            .collect();
        let mut imported = 0usize;
        if let Ok(entries) = fs::read_dir(dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                let fname = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !p.is_file() || (!fname.ends_with(".alt.json") && !fname.ends_with(".alt")) {
                    continue;
                }
                if let Ok(bytes) = fs::read(&p) {
                    if let Ok(arch) = serde_json::from_slice::<PortableLifetimeArchive>(&bytes) {
                        if !existing.contains(&arch.manifest.session_id) {
                            if self.import_portable_archive_bytes(&bytes).is_ok() {
                                imported += 1;
                            }
                        }
                    }
                }
            }
        }
        imported
    }

    pub fn register_or_heartbeat(
        &mut self,
        mut info: ConnectedLifetimeAgent,
    ) -> ConnectedLifetimeAgent {
        info.last_heartbeat_utc = Utc::now();
        let pending = self
            .agents
            .get(&info.process_id)
            .map(|old| old.pending_commands.clone())
            .unwrap_or_default();
        info.pending_commands = pending;
        self.agents.insert(info.process_id.clone(), info.clone());
        info
    }

    pub fn take_pending_commands(&mut self, process_id: &str) -> Vec<PendingAgentCommand> {
        self.agents
            .get_mut(process_id)
            .map(|a| std::mem::take(&mut a.pending_commands))
            .unwrap_or_default()
    }

    /// Validates sync prerequisite & queues `StartTrace` with idempotency (`process_id + command_id`).
    pub fn request_start_trace(
        &mut self,
        process_id: &str,
        command_id: &str,
        session_id: &str,
        scene_label: &str,
    ) -> Result<serde_json::Value> {
        let idem_key = (process_id.to_string(), command_id.to_string());
        if let Some(prev) = self.idempotent_results.get(&idem_key) {
            return Ok(prev.clone());
        }

        let agent = self
            .agents
            .get_mut(process_id)
            .ok_or_else(|| anyhow!("Process '{process_id}' is not registered or offline"))?;

        // Enforce prerequisite: causal investigation requires synchronous loading prerequisite! (Section 8.1.1)
        if matches!(
            agent.sync_prerequisite,
            SyncPrerequisiteStatus::Unknown | SyncPrerequisiteStatus::AsyncBypassDetected
        ) {
            bail!(
                "StartTrace rejected: process '{}' reported sync_prerequisite={:?}. Please launch with synchronous asset loading enabled.",
                process_id,
                agent.sync_prerequisite
            );
        }

        if agent.active_session_id.is_some()
            && matches!(
                agent.agent_state,
                AgentTraceState::Starting | AgentTraceState::Recording
            )
        {
            bail!("Process '{process_id}' already has an active trace session");
        }

        let lease_token = format!("lease_{}_{}", session_id, Utc::now().timestamp_millis());
        agent.agent_state = AgentTraceState::Starting;
        agent.active_session_id = Some(session_id.to_string());
        agent.lease_token = Some(lease_token.clone());

        let manifest = SessionManifest {
            session_id: session_id.to_string(),
            process_id: process_id.to_string(),
            project: agent.project.clone(),
            build_id: agent.build_id.clone(),
            catalog_revision: agent.catalog_revision.clone(),
            platform: agent.platform.clone(),
            scene_label: if scene_label.is_empty() {
                "LiveSession".to_string()
            } else {
                scene_label.to_string()
            },
            sync_prerequisite: agent.sync_prerequisite,
            policy_revision: agent.policy_revision,
            status: SessionStatus::Creating,
            data_revision: 1,
            baseline_seq: agent.last_seq,
            durable_seq: agent.last_seq,
            analyzed_seq: agent.last_seq,
            end_seq: None,
            total_events: 0,
            gap_count: 0,
            async_bypass_count: agent.async_bypass_count,
            created_at_utc: Utc::now(),
        };

        agent.pending_commands.push(PendingAgentCommand {
            command_id: command_id.to_string(),
            method: "StartTrace".to_string(),
            session_id: session_id.to_string(),
            payload: serde_json::json!({
                "lease_token": lease_token,
                "expected_sync_prerequisite": agent.sync_prerequisite,
            }),
        });

        self.init_session_on_disk(&manifest, &TraceDictionary::default(), &LedgerState::new())?;

        let resp = serde_json::json!({
            "accepted": true,
            "state": "PendingSafePoint",
            "session_id": session_id,
            "lease_token": lease_token,
        });
        self.idempotent_results.insert(idem_key, resp.clone());
        Ok(resp)
    }

    pub fn request_stop_trace(
        &mut self,
        process_id: &str,
        command_id: &str,
        session_id: &str,
    ) -> Result<serde_json::Value> {
        let idem_key = (process_id.to_string(), command_id.to_string());
        if let Some(prev) = self.idempotent_results.get(&idem_key) {
            return Ok(prev.clone());
        }

        if let Some(agent) = self.agents.get_mut(process_id) {
            agent.agent_state = AgentTraceState::Stopping;
            agent.pending_commands.push(PendingAgentCommand {
                command_id: command_id.to_string(),
                method: "StopTrace".to_string(),
                session_id: session_id.to_string(),
                payload: serde_json::json!({}),
            });
        }

        let sdir = self.session_dir(session_id);
        let mp = sdir.join("manifest.json");
        if mp.exists() {
            let mut m: SessionManifest = serde_json::from_str(&fs::read_to_string(&mp)?)?;
            m.status = SessionStatus::Complete;
            m.end_seq = Some(m.durable_seq);
            m.data_revision += 1;
            fs::write(&mp, serde_json::to_vec_pretty(&m)?)?;
        }

        if let Some(agent) = self.agents.get_mut(process_id) {
            agent.agent_state = AgentTraceState::Idle;
            agent.active_session_id = None;
        }

        let resp = serde_json::json!({
            "stopping": true,
            "session_id": session_id,
            "note": "StopTrace stops event recording only; game synchronous loading policy remains unchanged.",
        });
        self.idempotent_results.insert(idem_key, resp.clone());
        Ok(resp)
    }

    pub fn init_session_on_disk(
        &self,
        manifest: &SessionManifest,
        dictionary: &TraceDictionary,
        baseline: &LedgerState,
    ) -> Result<()> {
        let sdir = self.session_dir(&manifest.session_id);
        fs::create_dir_all(sdir.join("chunks"))?;
        fs::write(
            sdir.join("manifest.json"),
            serde_json::to_vec_pretty(manifest)?,
        )?;
        fs::write(
            sdir.join("dictionary.json"),
            serde_json::to_vec_pretty(dictionary)?,
        )?;
        fs::write(
            sdir.join("baseline.json"),
            serde_json::to_vec_pretty(baseline)?,
        )?;
        fs::write(sdir.join("chunks_index.json"), b"[]")?;
        Ok(())
    }

    /// Appends an ordered event batch with `(first_seq, last_seq)` idempotent deduplication,
    /// overlap conflict detection, atomic temp-file rename, and durable watermark advancement! (Section 09.1)
    pub fn ingest_event_batch(
        &mut self,
        session_id: &str,
        mut events: Vec<TraceEvent>,
        mark_complete: bool,
    ) -> Result<SessionManifest> {
        let sdir = self.session_dir(session_id);
        let mp = sdir.join("manifest.json");
        if !mp.exists() {
            bail!("Lifetime session '{session_id}' does not exist");
        }
        let mut manifest: SessionManifest = serde_json::from_str(&fs::read_to_string(&mp)?)?;

        if events.is_empty() {
            if mark_complete {
                manifest.status = SessionStatus::Complete;
                manifest.end_seq = Some(manifest.durable_seq);
                manifest.data_revision += 1;
                fs::write(&mp, serde_json::to_vec_pretty(&manifest)?)?;
            }
            return Ok(manifest);
        }

        events.sort_by_key(|e| e.seq);
        let first_seq = events.first().unwrap().seq;
        let last_seq = events.last().unwrap().seq;
        let checksum = fnv64_hex(&events);

        let idx_path = sdir.join("chunks_index.json");
        let mut index: Vec<ChunkDescriptor> = if idx_path.exists() {
            serde_json::from_str(&fs::read_to_string(&idx_path)?).unwrap_or_default()
        } else {
            Vec::new()
        };

        // Exact duplicate batch retry -> idempotent ACK!
        if let Some(existing) = index
            .iter()
            .find(|c| c.first_seq == first_seq && c.last_seq == last_seq)
        {
            if existing.checksum_fnv64 == checksum {
                return Ok(manifest);
            } else {
                bail!(
                    "Conflicting duplicate seq range [{first_seq}..={last_seq}] with mismatched checksum!"
                );
            }
        }

        // Reject inconsistent overlapping range
        for c in &index {
            let overlaps = first_seq <= c.last_seq && last_seq >= c.first_seq;
            if overlaps {
                bail!(
                    "Overlapping chunk seq range [{first_seq}..={last_seq}] conflicts with existing [{0}..={1}]",
                    c.first_seq,
                    c.last_seq
                );
            }
        }

        let ordinal = index.len();
        let fname = format!("chunk_{ordinal:05}_{first_seq}_{last_seq}.json");
        let tmp_p = sdir.join("chunks").join(format!("{fname}.tmp"));
        let final_p = sdir.join("chunks").join(&fname);
        fs::write(&tmp_p, serde_json::to_vec(&events)?)?;
        fs::rename(&tmp_p, &final_p)?;

        let gaps_in_batch = events
            .iter()
            .filter(|e| matches!(e.payload, TraceEventPayload::TraceGap { .. }))
            .count();
        let bypass_in_batch = events
            .iter()
            .filter(|e| {
                matches!(
                    e.payload,
                    TraceEventPayload::CoverageViolation {
                        status: SyncPrerequisiteStatus::AsyncBypassDetected,
                        ..
                    }
                )
            })
            .count();

        index.push(ChunkDescriptor {
            ordinal,
            first_seq,
            last_seq,
            event_count: events.len(),
            checksum_fnv64: checksum,
            filename: fname,
        });
        fs::write(&idx_path, serde_json::to_vec_pretty(&index)?)?;

        manifest.status = if mark_complete {
            SessionStatus::Complete
        } else {
            SessionStatus::Recording
        };
        manifest.durable_seq = manifest.durable_seq.max(last_seq);
        manifest.analyzed_seq = manifest.durable_seq;
        if mark_complete {
            manifest.end_seq = Some(manifest.durable_seq);
        }
        manifest.total_events += events.len();
        manifest.gap_count += gaps_in_batch;
        manifest.async_bypass_count += bypass_in_batch;
        manifest.data_revision += 1;
        fs::write(&mp, serde_json::to_vec_pretty(&manifest)?)?;

        if let Some(agent) = self.agents.get_mut(&manifest.process_id) {
            agent.last_seq = manifest.durable_seq;
            if !mark_complete {
                agent.agent_state = AgentTraceState::Recording;
            }
        }

        Ok(manifest)
    }

    pub fn insert_marker(&mut self, session_id: &str, label: &str) -> Result<SessionManifest> {
        let loaded = self.load_session(session_id)?;
        let next_seq = loaded.max_seq() + 1;
        let last_ms = loaded
            .events
            .last()
            .map(|e| e.monotonic_ms + 1.0)
            .unwrap_or(0.0);
        let ev = TraceEvent {
            seq: next_seq,
            monotonic_ms: last_ms,
            thread_id: 1,
            frame_id: 0,
            transaction_id: next_seq,
            payload: TraceEventPayload::Marker {
                label: label.to_string(),
            },
        };
        self.ingest_event_batch(session_id, vec![ev], false)
    }

    pub fn save_loaded_session(&mut self, session: &LoadedLifetimeSession) -> Result<SessionManifest> {
        let mut m = session.manifest.clone();
        m.total_events = 0;
        m.durable_seq = session.baseline.as_of_seq;
        m.analyzed_seq = session.baseline.as_of_seq;
        self.init_session_on_disk(&m, &session.dictionary, &session.baseline)?;
        let mark_done = session.manifest.status == SessionStatus::Complete;
        self.ingest_event_batch(&m.session_id, session.events.clone(), mark_done)
    }

    pub fn load_session(&self, session_id: &str) -> Result<LoadedLifetimeSession> {
        let sdir = self.session_dir(session_id);
        let mp = sdir.join("manifest.json");
        let manifest: SessionManifest = serde_json::from_str(
            &fs::read_to_string(&mp)
                .with_context(|| format!("Lifetime session '{session_id}' not found"))?,
        )?;
        let dictionary: TraceDictionary =
            serde_json::from_str(&fs::read_to_string(sdir.join("dictionary.json"))?)
                .unwrap_or_default();
        let baseline: LedgerState =
            serde_json::from_str(&fs::read_to_string(sdir.join("baseline.json"))?)?;
        let index: Vec<ChunkDescriptor> =
            serde_json::from_str(&fs::read_to_string(sdir.join("chunks_index.json"))?)
                .unwrap_or_default();

        let mut all_events = Vec::new();
        for ch in index {
            let cp = sdir.join("chunks").join(&ch.filename);
            if cp.exists() {
                let mut evs: Vec<TraceEvent> = serde_json::from_str(&fs::read_to_string(&cp)?)?;
                all_events.append(&mut evs);
            }
        }
        Ok(LoadedLifetimeSession::new(
            manifest,
            dictionary,
            baseline,
            all_events,
        ))
    }

    pub fn import_portable_archive_bytes(&mut self, bytes: &[u8]) -> Result<SessionManifest> {
        let arch: PortableLifetimeArchive =
            serde_json::from_slice(bytes).context("Invalid .alt.json portable archive")?;
        let loaded = arch.into_loaded();
        self.save_loaded_session(&loaded)
    }

    pub fn export_portable_archive_bytes(&self, session_id: &str) -> Result<Vec<u8>> {
        let loaded = self.load_session(session_id)?;
        let arch = PortableLifetimeArchive::from_loaded(&loaded);
        Ok(serde_json::to_vec_pretty(&arch)?)
    }
}
