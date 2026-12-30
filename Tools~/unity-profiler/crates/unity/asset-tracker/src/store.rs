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
    /// Server-issued generation for UI commands. Ignore any value sent by an SDK.
    #[serde(skip_deserializing)]
    pub registration: String,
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

impl ConnectedLifetimeAgent {
    pub fn online(&self) -> bool {
        // The SDK normally heartbeats every 250 ms. Allow a slow HTTP request and a retry.
        Utc::now() - self.last_heartbeat_utc < chrono::Duration::seconds(20)
    }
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

fn fnv64_hex(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf29ce484222325u64, |h,b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}")
}

/// Durable session + append-only chunk store + live RPC control gateway under `<data_dir>/lifetime/`.
pub struct LifetimeTraceStore {
    pub root_dir: PathBuf,
    scanned: FxHashMap<PathBuf, (std::time::SystemTime, u64, String)>,
    pub agents: FxHashMap<String, ConnectedLifetimeAgent>,
    pub idempotent_results: FxHashMap<(String, String), serde_json::Value>,
}

impl LifetimeTraceStore {
    pub fn open_or_init<P: AsRef<Path>>(data_dir: P) -> Result<Self> {
        let root_dir = data_dir.as_ref().join("lifetime");
        fs::create_dir_all(root_dir.join("sessions"))?;
        Ok(Self {
            root_dir,
            scanned: FxHashMap::default(),
            agents: FxHashMap::default(),
            idempotent_results: FxHashMap::default(),
        })
    }

    fn session_dir(&self, session_id: &str) -> Result<PathBuf> {
        profiler_storage::check_id(session_id)?;
        let dir = self.root_dir.join("sessions").join(session_id);
        if dir.is_symlink() || dir.join("chunks").is_symlink() { bail!("Invalid session directory"); }
        Ok(dir)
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
        let mut existing: rustc_hash::FxHashSet<String> = self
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
                let Ok(meta) = ent.metadata() else { continue };
                let Ok(time) = meta.modified() else { continue };
                if self.scanned.get(&p).is_some_and(|(t, len, id)|
                    *t == time && *len == meta.len() && existing.contains(id)) {
                    continue;
                }
                #[derive(Deserialize)]
                struct Header { manifest: SessionManifest }
                let Ok(bytes) = fs::read(&p) else { continue };
                let Ok(header) = serde_json::from_slice::<Header>(&bytes) else { continue };
                let sid = header.manifest.session_id;
                if !existing.contains(&sid) {
                    if self.import_named_archive(&bytes, p.file_name().and_then(|n| n.to_str()), None).is_err() {
                        continue;
                    }
                    existing.insert(sid.clone());
                    imported += 1;
                }
                self.scanned.insert(p, (time, meta.len(), sid));
            }
        }
        imported
    }

    pub fn register_or_heartbeat(
        &mut self,
        mut info: ConnectedLifetimeAgent,
    ) -> ConnectedLifetimeAgent {
        info.last_heartbeat_utc = Utc::now();
        // Never deliver commands to a new process reusing an expired SDK identifier.
        info.pending_commands.clear();
        info.registration = info.last_heartbeat_utc.timestamp_nanos_opt().unwrap().to_string();
        if let Some(old) = self.agents.get(&info.process_id).filter(|old|
            old.online() && old.build_id == info.build_id && old.project == info.project
            && old.platform == info.platform && old.catalog_revision == info.catalog_revision)
        {
            info.registration.clone_from(&old.registration);
            let waiting_start = old.agent_state == AgentTraceState::Starting
                && info.agent_state==AgentTraceState::Idle && info.active_session_id.is_none();
            if waiting_start || (old.active_session_id.is_some() && old.active_session_id==info.active_session_id
                && !matches!(info.agent_state,AgentTraceState::Faulted|AgentTraceState::Offline|AgentTraceState::Disabled)) {
                info.pending_commands=old.pending_commands.clone();
                if waiting_start || old.agent_state==AgentTraceState::Stopping {
                    info.agent_state=old.agent_state;
                    info.active_session_id=old.active_session_id.clone();
                }
                info.lease_token=old.lease_token.clone();
            }
        }
        self.agents.insert(info.process_id.clone(), info.clone());
        info
    }

    pub fn take_pending_commands(&mut self, process_id: &str) -> Vec<PendingAgentCommand> {
        self.agents
            .get_mut(process_id)
            .map(|a| {
                // Older SDKs read only one command's fields. Keep FIFO order across heartbeats.
                let count = a.pending_commands.len().min(1);
                a.pending_commands.drain(..count).collect()
            })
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

        if !agent.online() {
            bail!("SDK heartbeat expired. Refresh the process list.");
        }
        if agent.pending_commands.iter().any(|cmd| cmd.method == "StartTrace") {
            bail!("Waiting for the SDK to receive StartTrace");
        }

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

        if agent.active_session_id.is_some() || agent.agent_state!=AgentTraceState::Idle {
            bail!("Process '{process_id}' already has an active trace session or is not idle");
        }
        let lease_token = format!("lease_{}_{}", session_id, Utc::now().timestamp_millis());
        let manifest = SessionManifest {
            original_filename: Some(format!("{session_id}.alt.json")), captured_at_utc: None,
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

        if self.session_dir(session_id)?.join("manifest.json").exists() {
            bail!("Session already exists");
        }
        self.init_session_on_disk(&manifest, &TraceDictionary::default(), &LedgerState::new())?;
        let agent=self.agents.get_mut(process_id).unwrap();
        agent.agent_state = AgentTraceState::Starting;
        agent.active_session_id = Some(session_id.to_string());
        agent.lease_token = Some(lease_token.clone());

        agent.pending_commands.push(PendingAgentCommand {
            command_id: command_id.to_string(),
            method: "StartTrace".to_string(),
            session_id: session_id.to_string(),
            payload: serde_json::json!({
                "lease_token": lease_token,
                "expected_sync_prerequisite": agent.sync_prerequisite,
            }),
        });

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

        let mp = self.session_dir(session_id)?.join("manifest.json");
        let mut m: SessionManifest = serde_json::from_str(&fs::read_to_string(&mp)?)?;
        if m.process_id != process_id || m.session_id != session_id {
            bail!("StopTrace target does not match the recorded session");
        }
        // The SDK may also send StopTrace after it has flushed its final batch.
        if m.status != SessionStatus::Complete && m.status != SessionStatus::Finalizing {
            let agent = self.agents.get_mut(process_id)
                .ok_or_else(|| anyhow!("SDK process is offline"))?;
            if !agent.online() {
                bail!("SDK heartbeat expired. Reconnect the same process before stopping.");
            }
            if agent.active_session_id.as_deref() != Some(session_id) {
                bail!("SDK is not recording this session");
            }
            m.status = SessionStatus::Finalizing;
            m.data_revision += 1;
            profiler_storage::atomic_write(&mp, serde_json::to_vec_pretty(&m)?)?;
            agent.agent_state = AgentTraceState::Stopping;
            agent.pending_commands.push(PendingAgentCommand {
                command_id: command_id.to_string(),
                method: "StopTrace".to_string(),
                session_id: session_id.to_string(),
                payload: serde_json::json!({}),
            });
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
        let sdir = self.session_dir(&manifest.session_id)?;
        fs::create_dir_all(sdir.join("chunks"))?;
        profiler_storage::atomic_write(
            sdir.join("manifest.json"),
            serde_json::to_vec_pretty(manifest)?,
        )?;
        profiler_storage::atomic_write(
            sdir.join("dictionary.json"),
            serde_json::to_vec_pretty(dictionary)?,
        )?;
        profiler_storage::atomic_write(
            sdir.join("baseline.json"),
            serde_json::to_vec_pretty(baseline)?,
        )?;
        profiler_storage::atomic_write(sdir.join("chunks_index.json"), b"[]")?;
        Ok(())
    }

    /// Appends an ordered event batch with `(first_seq, last_seq)` idempotent deduplication,
    /// overlap conflict detection, atomic temp-file rename, and durable watermark advancement! (Section 09.1)
    pub fn ingest_event_batch(
        &mut self,
        session_id: &str,
        events: Vec<TraceEvent>,
        mark_complete: bool,
    ) -> Result<SessionManifest> {
        self.ingest_timed_batch(session_id, events, mark_complete, None)
    }

    pub fn ingest_timed_batch(&mut self, session_id: &str, mut events: Vec<TraceEvent>,
        mark_complete: bool, captured: Option<DateTime<Utc>>) -> Result<SessionManifest> {
        let sdir = self.session_dir(session_id)?;
        let mp = sdir.join("manifest.json");
        if !mp.exists() {
            bail!("Lifetime session '{session_id}' does not exist");
        }
        let mut manifest: SessionManifest = serde_json::from_str(&fs::read_to_string(&mp)?)?;

        manifest.captured_at_utc = manifest.captured_at_utc.or(captured);
        if events.is_empty() {
            if matches!(manifest.status, SessionStatus::Complete | SessionStatus::Failed) { return Ok(manifest); }
            if mark_complete {
                manifest.status = if manifest.total_events == 0 { SessionStatus::Failed } else { SessionStatus::Complete };
                manifest.end_seq = Some(manifest.durable_seq);
                manifest.data_revision += 1;
                profiler_storage::atomic_write(&mp, serde_json::to_vec_pretty(&manifest)?)?;
            }
            if mark_complete {
                self.update_recording_state(&manifest);
            }
            return Ok(manifest);
        }

        events.sort_by_key(|e| e.seq);
        let first_seq = events.first().unwrap().seq;
        let last_seq = events.last().unwrap().seq;
        let bytes = serde_json::to_vec(&events)?;
        let checksum = fnv64_hex(&bytes);

        let idx_path = sdir.join("chunks_index.json");
        let mut index: Vec<ChunkDescriptor> = if idx_path.exists() {
            serde_json::from_str(&fs::read_to_string(&idx_path)?)?
        } else {
            Vec::new()
        };

        // Exact duplicate batch retry -> idempotent ACK!
        if let Some(existing) = index
            .iter()
            .find(|c| c.first_seq == first_seq && c.last_seq == last_seq)
        {
            profiler_storage::check_id(&existing.filename)?;
            if fs::read(sdir.join("chunks").join(&existing.filename))? == bytes {
                if mark_complete && manifest.status != SessionStatus::Complete && last_seq == manifest.durable_seq {
                    return self.ingest_timed_batch(session_id, vec![], true, captured);
                }
                return Ok(manifest);
            } else {
                bail!(
                    "Conflicting duplicate seq range [{first_seq}..={last_seq}] with mismatched checksum!"
                );
            }
        }

        if matches!(manifest.status, SessionStatus::Complete | SessionStatus::Failed) { bail!("Session already closed"); }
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
        profiler_storage::atomic_write(sdir.join("chunks").join(&fname), bytes)?;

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
        profiler_storage::atomic_write(&idx_path, serde_json::to_vec_pretty(&index)?)?;

        manifest.status = if mark_complete {
            SessionStatus::Complete
        } else if manifest.status == SessionStatus::Finalizing {
            SessionStatus::Finalizing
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
        profiler_storage::atomic_write(&mp, serde_json::to_vec_pretty(&manifest)?)?;

        self.update_recording_state(&manifest);
        Ok(manifest)
    }

    fn update_recording_state(&mut self, manifest: &SessionManifest) {
        if let Some(agent) = self.agents.get_mut(&manifest.process_id) {
            if agent.active_session_id.as_ref() != Some(&manifest.session_id) {
                return;
            }
            agent.last_seq = manifest.durable_seq;
            match manifest.status {
                SessionStatus::Complete | SessionStatus::Failed => {
                    agent.agent_state = AgentTraceState::Idle;
                    agent.active_session_id = None;
                    agent.pending_commands.retain(|c| c.session_id != manifest.session_id);
                }
                SessionStatus::Finalizing => agent.agent_state = AgentTraceState::Stopping,
                _ => agent.agent_state = AgentTraceState::Recording,
            }
        }
    }

    pub fn insert_marker(&mut self, session_id: &str, label: &str) -> Result<SessionManifest> {
        // Only the recording process can allocate sequence numbers and timestamps.
        let path = self.session_dir(session_id)?.join("manifest.json");
        let manifest: SessionManifest = serde_json::from_slice(&fs::read(path)?)?;
        let agent = self.agents.get_mut(&manifest.process_id)
            .ok_or_else(|| anyhow!("SDK process is offline"))?;
        if !agent.online() || manifest.status != SessionStatus::Recording
            || agent.agent_state != AgentTraceState::Recording
            || agent.active_session_id.as_deref() != Some(session_id)
        {
            bail!("SDK is not recording this session");
        }
        agent.pending_commands.push(PendingAgentCommand {
            command_id: format!("marker_{}", Utc::now().timestamp_micros()),
            method: "InsertMarker".into(),
            session_id: session_id.into(),
            payload: serde_json::json!({"label":label}),
        });
        Ok(manifest)
    }

    pub fn save_loaded_session(&mut self, session: &LoadedLifetimeSession) -> Result<SessionManifest> {
        let mut m = session.manifest.clone();
        if let Ok(previous) = self.revision(&m.session_id) {
            m.data_revision = previous;
        }
        m.total_events = 0;
        m.gap_count = 0;
        m.async_bypass_count = 0;
        m.status = SessionStatus::Recording;
        m.durable_seq = session.baseline.as_of_seq;
        m.analyzed_seq = session.baseline.as_of_seq;
        self.init_session_on_disk(&m, &session.dictionary, &session.baseline)?;
        let mark_done = session.manifest.status == SessionStatus::Complete;
        let mut saved = self.ingest_event_batch(&m.session_id, session.events.clone(), mark_done)?;
        if saved.status != session.manifest.status && saved.status != SessionStatus::Failed {
            saved.status = session.manifest.status;
            let path = self.session_dir(&saved.session_id)?.join("manifest.json");
            profiler_storage::atomic_write(path, serde_json::to_vec_pretty(&saved)?)?;
        }
        Ok(saved)
    }

    pub fn revision(&self, session_id: &str) -> Result<u64> {
        let path = self.session_dir(session_id)?.join("manifest.json");
        Ok(serde_json::from_slice::<SessionManifest>(&fs::read(path)?)?.data_revision)
    }

    pub fn load_session(&self, session_id: &str) -> Result<LoadedLifetimeSession> {
        self.prepare_read(session_id)?()
    }

    /// Freeze the index under the writer lock. Parse the immutable event chunks and
    /// build replay checkpoints after releasing it, so SDK heartbeats can proceed.
    pub fn prepare_read(&self, session_id: &str) -> Result<impl FnOnce() -> Result<LoadedLifetimeSession> + 'static> {
        let sdir = self.session_dir(session_id)?;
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
            serde_json::from_str(&fs::read_to_string(sdir.join("chunks_index.json"))?)?;

        Ok(move || {
            let mut all_events = Vec::new();
            for ch in index {
                profiler_storage::check_id(&ch.filename)?;
                let cp = sdir.join("chunks").join(&ch.filename);
                let mut evs: Vec<TraceEvent> = serde_json::from_slice(&fs::read(cp)?)?;
                all_events.append(&mut evs);
            }
            Ok(LoadedLifetimeSession::new(manifest, dictionary, baseline, all_events))
        })
    }

    pub fn import_portable_archive_bytes(&mut self, bytes: &[u8]) -> Result<SessionManifest> {
        self.import_named_archive(bytes, None, None)
    }

    pub fn import_named_archive(&mut self, bytes: &[u8], filename: Option<&str>, captured: Option<DateTime<Utc>>) -> Result<SessionManifest> {
        let mut arch: PortableLifetimeArchive =
            serde_json::from_slice(bytes).context("Invalid .alt.json portable archive")?;
        if let Some(name) = filename {
            arch.manifest.original_filename = Some(name.to_owned());
        }
        arch.manifest.captured_at_utc = arch.manifest.captured_at_utc.or(captured);
        let loaded = arch.into_loaded();
        self.save_loaded_session(&loaded)
    }

    pub fn export_portable_archive_bytes(&self, session_id: &str) -> Result<Vec<u8>> {
        let loaded = self.load_session(session_id)?;
        let arch = PortableLifetimeArchive::from_loaded(&loaded);
        Ok(serde_json::to_vec_pretty(&arch)?)
    }
}

#[test]
fn remote_stop_requires_final_sdk_batch() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("alt-stop-{}", Utc::now().timestamp_nanos_opt().unwrap()));
    let mut store = LifetimeTraceStore::open_or_init(&dir)?;
    store.register_or_heartbeat(serde_json::from_value(serde_json::json!({
        "process_id":"app","project":"test","platform":"Android","build_id":"test",
        "catalog_revision":"1","sync_prerequisite":"VerifiedSync"
    }))?);
    let heartbeat = store.agents["app"].clone();
    store.agents.get_mut("app").unwrap().last_heartbeat_utc -= chrono::Duration::seconds(30);
    assert!(store.request_start_trace("app","stale","sid","test").is_err());
    assert!(store.list_sessions()?.is_empty());
    store.register_or_heartbeat(heartbeat.clone());
    store.request_start_trace("app","start","sid","test")?;
    assert!(store.request_start_trace("app","double","other","test").is_err());
    assert_eq!(store.take_pending_commands("app")[0].method,"StartTrace");
    store.register_or_heartbeat(heartbeat.clone());
    assert_eq!(store.agents["app"].agent_state, AgentTraceState::Starting);
    assert!(store.request_start_trace("app","retry","other","test").is_err());
    assert!(store.insert_marker("sid","before recording").is_err());
    let first = TraceEvent {seq:1, monotonic_ms:0.0, thread_id:1, frame_id:0,
        transaction_id:1, payload:TraceEventPayload::Marker{label:"start".into()}};
    store.ingest_event_batch("sid",vec![first.clone()],false)?;
    assert_eq!(store.ingest_event_batch("sid",vec![first.clone()],false)?.total_events,1);
    let mut conflict = first;
    conflict.payload = TraceEventPayload::Marker{label:"different".into()};
    assert!(store.ingest_event_batch("sid",vec![conflict],false).is_err());
    assert_eq!(store.insert_marker("sid","Web")?.durable_seq,1);
    assert!(store.request_stop_trace("wrong","bad","sid").is_err());
    store.request_stop_trace("app","stop","sid")?;
    let marker=store.take_pending_commands("app");
    assert_eq!(marker.len(),1);
    assert_eq!(marker[0].payload["label"],"Web");
    assert_eq!(store.take_pending_commands("app")[0].method,"StopTrace");
    assert!(store.insert_marker("sid","after stop").is_err());
    assert_eq!(store.list_sessions()?[0].status, SessionStatus::Finalizing);
    assert_eq!(store.ingest_event_batch("sid",Vec::new(),false)?.status, SessionStatus::Finalizing);
    let started = "2026-01-02T03:04:05.123Z".parse::<DateTime<Utc>>()?;
    assert_eq!(store.ingest_timed_batch("sid",Vec::new(),true,Some(started))?.status, SessionStatus::Complete);
    let session=store.list_sessions()?.remove(0);
    assert_eq!(session.captured_at_utc, Some(started));
    assert_eq!(session.original_filename.as_deref(),Some("sid.alt.json"));
    assert_eq!(store.agents["app"].agent_state, AgentTraceState::Idle);
    store.request_start_trace("app","empty","empty","test")?;
    assert_eq!(store.ingest_event_batch("empty",vec![],true)?.status,SessionStatus::Failed);
    assert_eq!(store.agents["app"].agent_state, AgentTraceState::Idle);
    fs::remove_dir_all(&dir)?;
    Ok(())
}
