use crate::cpu::budget::{CpuBudgetConfig, CpuBudgetSummary, ProjectConfig};
use crate::cpu_analysis::{analyze_cpu_deep, CpuQueryFilter};
use crate::omem::budget::SnapshotValues;
use crate::object_memory::ObjectMemorySnapshot;
use crate::profiler::CpuProfileSession;
use crate::snap_deep::{audit_memory_waste, build_object_memory_deep_report};
use crate::unity_views::{format_bytes, format_signed_bytes};
use crate::AnalyzedSnapshot;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-256 (zero external crate dependency)
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    format!(
        "{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}",
        h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]
    )
}

// ============================================================================
// 1. Tier-1 Permanent Lightweight `.summary.json` & Session Metadata Schema
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IngestMetaInput {
    pub session_id: Option<String>,
    pub project: Option<String>,
    pub app_version: Option<String>,
    pub git_branch: Option<String>,
    pub git_commit: Option<String>,
    pub scene: Option<String>,
    pub device_model: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub captured_at_utc: Option<DateTime<Utc>>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
    pub pinned_baseline: bool,
    /// When `true`, references the source file path in-place without duplicating into `blobs/`
    pub link_in_place: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapTier1Metrics {
    #[serde(default)]
    pub captured_at_utc: Option<DateTime<Utc>>,
    pub committed_bytes: u64,
    pub resident_bytes: u64,
    pub native_bytes: u64,
    pub managed_bytes: u64,
    pub graphics_bytes: u64,
    pub executables_bytes: u64,
    pub untracked_bytes: u64,
    pub texture2d_bytes: u64,
    pub mesh_bytes: u64,
    pub font_bytes: u64,
    pub duplicate_waste_bytes: u64,
    pub readable_waste_bytes: u64,
    pub duplicate_strings_waste_bytes: u64,
    pub sparse_collections_waste_bytes: u64,
    pub leaked_shells_count: usize,
    pub potential_savings_bytes: u64,
    pub top_types: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OmemTier1Metrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_device_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbench_values: Option<SnapshotValues>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at_utc: Option<DateTime<Utc>>,
    pub total_tracked_bytes: u64,
    pub unity_objects_bytes: u64,
    pub unity_objects_count: usize,
    pub native_subsystem_bytes: u64,
    pub executable_and_dlls_bytes: u64,
    pub managed_used_bytes: u64,
    pub orphan_native_bytes: u64,
    pub duplicate_waste_bytes: u64,
    pub serialized_files_bytes: u64,
    pub top_classes: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawTier1Metrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_budget: Option<CpuBudgetSummary>,
    pub frame_count: usize,
    pub total_duration_ms: f64,
    pub avg_fps: f64,
    pub low_1pct_fps: f64,
    pub low_0_1pct_fps: f64,
    pub min_frame_ms: f64,
    pub q1_frame_ms: f64,
    pub median_frame_ms: f64,
    pub mean_frame_ms: f64,
    pub q3_frame_ms: f64,
    pub p95_frame_ms: f64,
    pub p99_frame_ms: f64,
    pub max_frame_ms: f64,
    pub iqr_frame_ms: f64,
    pub main_busy_ms: f64,
    pub render_busy_ms: f64,
    pub gc_alloc_per_frame_bytes: u64,
    pub jank_count: usize,
    pub big_jank_count: usize,
    pub jank_per_10min: f64,
    /// `(marker_name, avg_self_us_per_frame)` for fast commit-to-commit blame
    pub top_markers_self_us: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ArtifactSummaryPayload {
    Snap(SnapTier1Metrics),
    Omem(OmemTier1Metrics),
    Raw(RawTier1Metrics),
}

/// Tier-1 permanent lightweight summary JSON (`~30-100 KB`), kept forever even if Tier-2 raw blobs are pruned.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArtifactSummary {
    pub artifact_id: String,
    pub session_id: String,
    pub format: String,
    pub original_filename: String,
    pub sha256_hex: String,
    pub raw_size_bytes: u64,
    pub created_at_utc: DateTime<Utc>,
    pub project: String,
    pub unity_version: Option<String>,
    pub platform: String,
    pub health_score: u8,
    pub payload: ArtifactSummaryPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionArtifactRef {
    pub artifact_id: String,
    pub format: String,
    pub original_filename: String,
    pub sha256_hex: String,
    pub raw_size_bytes: u64,
    pub health_score: u8,
    pub summary_rel_path: String,
    /// Relative path inside `<repo>/blobs/...` OR external path if ingested with `link_in_place`; `None` if pruned!
    pub blob_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub project: String,
    pub app_version: String,
    pub unity_version: Option<String>,
    pub platform: String,
    pub device_model: String,
    pub git_branch: String,
    pub git_commit: String,
    pub scene: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub pinned_baseline: bool,
    pub created_at_utc: DateTime<Utc>,
    pub artifacts: Vec<SessionArtifactRef>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionFilter {
    pub project: Option<String>,
    pub git_branch: Option<String>,
    pub scene: Option<String>,
    pub tag: Option<String>,
    pub pinned_only: bool,
}

pub fn extract_artifact_summary(
    artifact_id: String,
    session_id: String,
    filename: &str,
    bytes: &[u8],
) -> Result<ArtifactSummary> {
    extract_artifact_summary_with_budget(artifact_id, session_id, filename, bytes, None, sha256_hex(bytes))
}

fn extract_artifact_summary_with_budget(
    artifact_id: String,
    session_id: String,
    filename: &str,
    bytes: &[u8],
    cpu_budget: Option<&ProjectConfig>,
    sha: String,
) -> Result<ArtifactSummary> {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let raw_size_bytes = bytes.len() as u64;

    match ext.as_str() {
        "snap" => {
            let snap = AnalyzedSnapshot::from_bytes(filename, bytes.to_vec())?;
            let sum = snap.summary();
            let adv = snap.advise(None);
            let waste = audit_memory_waste(&snap, 10);
            let uobjs = snap.unity_objects();

            let cat_bytes = |label_sub: &str| -> u64 {
                sum.categories
                    .iter()
                    .find(|c| c.category.to_lowercase().contains(label_sub))
                    .map_or(0, |c| c.committed_bytes)
            };
            let uo_bytes = |tname: &str| -> u64 {
                uobjs
                    .iter()
                    .find(|u| u.type_name == tname)
                    .map_or(0, |u| u.total_size)
            };

            let mut top_types: Vec<(String, u64)> = uobjs
                .iter()
                .take(25)
                .map(|u| (format!("Native::{}", u.type_name), u.total_size))
                .collect();
            for m in snap
                .dominator
                .summarize_by_type(&snap.graph, &snap.raw)
                .into_iter()
                .filter(|r| !r.type_name.starts_with("Native::"))
                .take(20)
            {
                top_types.push((m.type_name, m.retained_size));
            }
            top_types.sort_by(|a, b| b.1.cmp(&a.1));
            top_types.truncate(40);

            Ok(ArtifactSummary {
                artifact_id,
                session_id,
                format: "snap".to_string(),
                original_filename: filename.to_string(),
                sha256_hex: sha,
                raw_size_bytes,
                created_at_utc: snap.raw.record_date.unwrap_or_else(Utc::now),
                project: sum.product_name.clone(),
                unity_version: Some(sum.unity_version.clone()),
                platform: sum.platform.clone(),
                health_score: adv.health_score,
                payload: ArtifactSummaryPayload::Snap(SnapTier1Metrics {
                    captured_at_utc: snap.raw.record_date,
                    committed_bytes: sum.total_committed,
                    resident_bytes: sum.total_resident,
                    native_bytes: cat_bytes("native"),
                    managed_bytes: cat_bytes("managed"),
                    graphics_bytes: cat_bytes("graphics"),
                    executables_bytes: cat_bytes("executable"),
                    untracked_bytes: cat_bytes("untracked"),
                    texture2d_bytes: uo_bytes("Texture2D"),
                    mesh_bytes: uo_bytes("Mesh"),
                    font_bytes: uo_bytes("Font"),
                    duplicate_waste_bytes: waste.duplicate_assets_wasted_bytes,
                    readable_waste_bytes: waste.readable_assets_wasted_bytes,
                    duplicate_strings_waste_bytes: waste.duplicate_strings_wasted_bytes,
                    sparse_collections_waste_bytes: waste.sparse_collections_wasted_bytes,
                    leaked_shells_count: sum.leaked_shells_count,
                    potential_savings_bytes: adv.total_estimated_savings_bytes,
                    top_types,
                }),
            })
        }
        "omem" => {
            let omem = ObjectMemorySnapshot::from_bytes(filename, bytes)?;
            let rep = omem.analyze();
            let deep = build_object_memory_deep_report(&omem, 5);
            let values = SnapshotValues::from_capture(&omem)?;
            let duplicate_waste_bytes: u64 =
                rep.duplicate_clusters.iter().map(|d| d.wasted_bytes).sum();
            let top_classes: Vec<(String, u64)> = rep
                .class_groups
                .iter()
                .take(40)
                .map(|g| (g.class_name.clone(), g.total_bytes))
                .collect();

            Ok(ArtifactSummary {
                artifact_id,
                session_id,
                format: "omem".to_string(),
                original_filename: filename.to_string(),
                sha256_hex: sha,
                raw_size_bytes,
                created_at_utc: Utc::now(),
                project: "UnityProject".to_string(),
                unity_version: Some(format!("ObjectMemory v{}", omem.version)),
                platform: if omem.is_little_endian {
                    "LittleEndianPlayer".to_string()
                } else {
                    "BigEndianPlayer".to_string()
                },
                health_score: rep.health_score,
                payload: ArtifactSummaryPayload::Omem(OmemTier1Metrics {
                    capture_device_model: None,
                    captured_at_utc: None,
                    total_tracked_bytes: rep.total_tracked_bytes,
                    unity_objects_bytes: rep.unity_objects_bytes,
                    unity_objects_count: rep.unity_objects_count,
                    native_subsystem_bytes: rep.native_subsystem_bytes,
                    executable_and_dlls_bytes: rep.executable_and_dlls_bytes,
                    managed_used_bytes: rep.managed_heap_used_bytes,
                    orphan_native_bytes: deep.orphan_native_assets_bytes,
                    duplicate_waste_bytes,
                    serialized_files_bytes: values.serialized_files.unwrap_or(0),
                    workbench_values: Some(values),
                    top_classes,
                }),
            })
        }
        "raw" => {
            let sess = CpuProfileSession::from_bytes(filename, bytes)?;
            let legacy = sess.analyze(30);
            let deep = analyze_cpu_deep(&sess, &CpuQueryFilter::default());
            let d = &deep.distribution;
            let top_markers_self_us: Vec<(String, u64)> = deep
                .markers_by_self
                .iter()
                .take(40)
                .map(|m| (m.marker_name.clone(), (m.self_mean_ms * 1000.0).round() as u64))
                .collect();

            let raw_budget = CpuBudgetSummary::from_session(&sess, cpu_budget, &artifact_id);
            Ok(ArtifactSummary {
                artifact_id,
                session_id,
                format: "raw".to_string(),
                original_filename: filename.to_string(),
                sha256_hex: sha,
                raw_size_bytes,
                created_at_utc: Utc::now(),
                project: "UnityProject".to_string(),
                unity_version: sess.header.unity_version.clone(),
                platform: sess.header.platform_name.clone(),
                health_score: legacy.health_score,
                payload: ArtifactSummaryPayload::Raw(RawTier1Metrics {
                    captured_at_utc: None,
                    cpu_budget: Some(raw_budget),
                    frame_count: d.frame_count,
                    total_duration_ms: d.total_duration_ms,
                    avg_fps: d.avg_fps,
                    low_1pct_fps: d.low_1pct_fps,
                    low_0_1pct_fps: d.low_0_1pct_fps,
                    min_frame_ms: d.min_ms,
                    q1_frame_ms: d.q1_ms,
                    median_frame_ms: d.median_ms,
                    mean_frame_ms: d.mean_ms,
                    q3_frame_ms: d.q3_ms,
                    p95_frame_ms: d.p95_ms,
                    p99_frame_ms: d.p99_ms,
                    max_frame_ms: d.max_ms,
                    iqr_frame_ms: d.iqr_ms,
                    main_busy_ms: legacy.avg_main_thread_busy_ms,
                    render_busy_ms: legacy.avg_render_thread_busy_ms,
                    gc_alloc_per_frame_bytes: legacy.avg_gc_alloc_bytes_per_frame,
                    jank_count: d.jank_count,
                    big_jank_count: d.big_jank_count,
                    jank_per_10min: d.jank_per_10min,
                    top_markers_self_us,
                }),
            })
        }
        _ => bail!(
            "Unsupported capture extension '.{ext}' in '{filename}' (expected .snap, .omem, or .raw)"
        ),
    }
}

// ============================================================================
// 2. `UmpRepository` Two-Tier Local / Server Data Directory Manager
// ============================================================================

#[derive(Clone, Debug)]
pub struct UmpRepository {
    pub root_dir: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PruneReport {
    pub scanned_sessions: usize,
    pub pruned_blobs_count: usize,
    pub reclaimed_bytes: u64,
    pub dry_run: bool,
}

impl UmpRepository {
    pub fn open_or_init<P: AsRef<Path>>(dir: P) -> Result<Self> {
        let root_dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(root_dir.join("sessions"))?;
        fs::create_dir_all(root_dir.join("summaries"))?;
        fs::create_dir_all(root_dir.join("blobs"))?;
        Ok(Self { root_dir })
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root_dir.join("sessions")
    }

    pub fn summaries_dir(&self) -> PathBuf {
        self.root_dir.join("summaries")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.root_dir.join("blobs")
    }

    /// Ingests raw bytes (from CLI `ingest`, Web upload, or `ump push`) into Tier-1 `summaries/` + Tier-2 `blobs/`.
    pub fn ingest_bytes(
        &self,
        original_filename: &str,
        bytes: &[u8],
        meta: &IngestMetaInput,
        external_source_path: Option<&Path>,
    ) -> Result<(SessionRecord, ArtifactSummary)> {
        let now = Utc::now();
        let sha = sha256_hex(bytes);
        let session_id = meta.session_id.clone().unwrap_or_else(|| {
            format!(
                "s_{}_{}",
                now.format("%Y%m%d_%H%M%S%9f"),
                &sha[..6]
            )
        });
        let ext = Path::new(original_filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin")
            .to_lowercase();
        profiler_storage::check_id(&session_id)?;
        profiler_storage::check_id(&ext)?;
        let scope = sha256_hex(session_id.as_bytes());
        let artifact_id = format!("a_{}_{}_{}", &sha[..20], &scope[..20], ext);

        // Reuse the RAW session already being parsed for ingestion. Listing/trends
        // never reload the original; historical captures require explicit reindex.
        let project_name = meta.project.as_deref().map(str::trim).filter(|p| !p.is_empty())
            .unwrap_or("UnityProject");
        let cpu_config = if ext == "raw" { CpuBudgetConfig::load(&self.root_dir).unwrap_or_else(|err| {
            // Retain measurements even if the optional project rules need repair.
            eprintln!("CPU budget unavailable during import: {err:#}");
            CpuBudgetConfig::default()
        }) } else { CpuBudgetConfig::default() };
        let mut summary = extract_artifact_summary_with_budget(
            artifact_id.clone(),
            session_id.clone(),
            original_filename,
            bytes,
            cpu_config.projects.get(project_name), sha.clone(),
        )?;
        if let Some(ref p) = meta.project {
            if !p.trim().is_empty() {
                summary.project = p.trim().to_string();
            }
        }

        let _lock = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // A second import must not erase the recording clock of identical bytes.
        let previous = self.load_summary(&format!("summaries/{artifact_id}.summary.json"))
            .ok().filter(|s| s.sha256_hex == sha).and_then(|s| match s.payload {
                ArtifactSummaryPayload::Raw(v) => v.captured_at_utc,
                ArtifactSummaryPayload::Omem(v) => v.captured_at_utc,
                ArtifactSummaryPayload::Snap(v) => v.captured_at_utc,
            });
        // Only the UTC start stamp adopted by this recorder is portable.
        // Legacy live_*_YYYYMMDD_HHMMSS names were stamped after receiving data.
        let prefix = match ext.as_str() {
            "raw" => "live_cpu_", "omem" => "live_sample_", _ => "live_heap_",
        };
        let stamped = Path::new(original_filename).file_stem().and_then(|n| n.to_str())
            .and_then(|s| s.strip_prefix(prefix)).filter(|s| s.len()==19)
            .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S%3fZ").ok())
            .map(|d| d.and_utc());
        let captured = previous.or(meta.captured_at_utc).or(stamped);
        if let ArtifactSummaryPayload::Snap(snap) = &mut summary.payload {
            snap.captured_at_utc = snap.captured_at_utc.or(captured);
        }
        if let ArtifactSummaryPayload::Raw(raw) = &mut summary.payload {
            raw.captured_at_utc = captured;
        }
        if let ArtifactSummaryPayload::Omem(omem) = &mut summary.payload {
            omem.captured_at_utc = captured;
            omem.capture_device_model = meta.device_model.clone();
            if let Some(p) = meta.platform.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                summary.platform = crate::cpu::budget::normal_platform(p);
            }
        }

        // Persist Tier-1 lightweight summary JSON
        let summary_rel = format!("summaries/{artifact_id}.summary.json");
        let summary_abs = self.root_dir.join(&summary_rel);
        profiler_storage::atomic_write(&summary_abs, serde_json::to_vec_pretty(&summary)?)?;

        // Persist or link Tier-2 raw blob
        let blob_path = if meta.link_in_place {
            external_source_path.map(|p| {
                fs::canonicalize(p)
                    .unwrap_or_else(|_| p.to_path_buf())
                    .display()
                    .to_string()
            })
        } else {
            let blob_rel = format!("blobs/{sha}.{ext}");
            let blob_abs = self.root_dir.join(&blob_rel);
            if !blob_abs.exists() {
                profiler_storage::atomic_write(&blob_abs, bytes)?;
            }
            Some(blob_rel)
        };

        // Create or merge into existing `SessionRecord`
        let session_file = self.sessions_dir().join(format!("{session_id}.json"));
        let mut session = if session_file.exists() {
            let txt = fs::read_to_string(&session_file)?;
            serde_json::from_str::<SessionRecord>(&txt)?
        } else {
            SessionRecord {
                session_id: session_id.clone(),
                project: meta
                    .project
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| summary.project.clone()),
                app_version: meta
                    .app_version
                    .clone()
                    .unwrap_or_default(),
                unity_version: summary.unity_version.clone(),
                platform: summary.platform.clone(),
                device_model: meta
                    .device_model
                    .clone()
                    .unwrap_or_else(|| summary.platform.clone()),
                git_branch: meta
                    .git_branch
                    .clone()
                    .unwrap_or_else(|| "main".to_string()),
                git_commit: meta.git_commit.clone().unwrap_or_default(),
                scene: meta
                    .scene
                    .clone()
                    .unwrap_or_else(|| "Default".to_string()),
                tags: meta.tags.clone(),
                notes: meta.notes.clone().unwrap_or_default(),
                pinned_baseline: meta.pinned_baseline,
                created_at_utc: summary.created_at_utc,
                artifacts: Vec::new(),
            }
        };

        if session.project == "UnityProject" && summary.project != "UnityProject" {
            session.project = summary.project.clone();
        }
        if meta.pinned_baseline {
            session.pinned_baseline = true;
        }
        for t in &meta.tags {
            if !session.tags.contains(t) {
                session.tags.push(t.clone());
            }
        }

        // Replace if same sha/format already attached, otherwise push
        session.artifacts.retain(|a| a.artifact_id != artifact_id);
        session.artifacts.push(SessionArtifactRef {
            artifact_id: artifact_id.clone(),
            format: summary.format.clone(),
            original_filename: Path::new(original_filename)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(original_filename)
                .to_string(),
            sha256_hex: sha,
            raw_size_bytes: summary.raw_size_bytes,
            health_score: summary.health_score,
            summary_rel_path: summary_rel,
            blob_path,
        });

        profiler_storage::atomic_write(&session_file, serde_json::to_vec_pretty(&session)?)?;
        Ok((session, summary))
    }

    pub fn ingest_file<P: AsRef<Path>>(
        &self,
        path: P,
        meta: &IngestMetaInput,
    ) -> Result<(SessionRecord, ArtifactSummary)> {
        let p = path.as_ref();
        let bytes = fs::read(p).with_context(|| format!("Failed to read {}", p.display()))?;
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("capture.snap");
        self.ingest_bytes(fname, &bytes, meta, Some(p))
    }

    /// Auto-discovers loose `.snap`, `.omem`, `.raw` files sitting directly inside `dir` and indexes any new ones
    /// (`link_in_place = true`) so `ump serve captures/` works out-of-the-box with zero manual steps!
    pub fn auto_index_loose_captures<P: AsRef<Path>>(&self, scan_dir: P) -> Result<usize> {
        let dir = scan_dir.as_ref();
        if !dir.exists() {
            return Ok(0);
        }
        let existing_sessions = self.list_sessions(&SessionFilter::default())?;
        let known_files: FxHashSet<String> = existing_sessions
            .iter()
            .flat_map(|s| s.artifacts.iter().map(|a| a.original_filename.clone()))
            .collect();

        let mut indexed = 0usize;
        for entry in fs::read_dir(dir)?.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            if !matches!(ext.as_str(), "snap" | "omem" | "raw") {
                continue;
            }
            let fname = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if known_files.contains(&fname) {
                continue;
            }
            // Keep each format capture independent (`auto_raw_*`, `auto_omem_*`, `auto_snap_*`)
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("capture");
            let mut id = format!("auto_{ext}_{stem}");
            if profiler_storage::check_id(&id).is_err() {
                id = format!("auto_{ext}_{}", sha256_hex(fname.as_bytes()));
            }
            let meta = IngestMetaInput {
                session_id: Some(id),
                scene: Some(stem.to_string()),
                tags: vec!["auto-indexed".to_string()],
                link_in_place: true,
                ..Default::default()
            };
            if self.ingest_file(&p, &meta).is_ok() {
                indexed += 1;
            }
        }
        Ok(indexed)
    }

    pub fn list_sessions(&self, filter: &SessionFilter) -> Result<Vec<SessionRecord>> {
        let mut out = Vec::new();
        if !self.sessions_dir().exists() {
            return Ok(out);
        }
        for entry in fs::read_dir(self.sessions_dir())?.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(txt) = fs::read_to_string(&p) else {
                continue;
            };
            let Ok(rec) = serde_json::from_str::<SessionRecord>(&txt) else {
                continue;
            };

            if filter.pinned_only && !rec.pinned_baseline {
                continue;
            }
            if let Some(ref proj) = filter.project {
                if !proj.is_empty() && !rec.project.to_lowercase().contains(&proj.to_lowercase()) {
                    continue;
                }
            }
            if let Some(ref br) = filter.git_branch {
                if !br.is_empty() && !rec.git_branch.to_lowercase().contains(&br.to_lowercase()) {
                    continue;
                }
            }
            if let Some(ref sc) = filter.scene {
                if !sc.is_empty() && !rec.scene.to_lowercase().contains(&sc.to_lowercase()) {
                    continue;
                }
            }
            if let Some(ref tg) = filter.tag {
                let tg_l = tg.to_lowercase();
                if !tg.is_empty() && !rec.tags.iter().any(|t| t.to_lowercase().contains(&tg_l)) {
                    continue;
                }
            }
            out.push(rec);
        }
        // Newest first
        out.sort_by(|a, b| {
            b.created_at_utc
                .cmp(&a.created_at_utc)
                .then_with(|| b.session_id.cmp(&a.session_id))
        });
        Ok(out)
    }

    pub fn get_session(&self, session_id: &str) -> Result<SessionRecord> {
        profiler_storage::check_id(session_id)?;
        let p = self.sessions_dir().join(format!("{session_id}.json"));
        let txt = fs::read_to_string(&p)
            .with_context(|| format!("Session '{session_id}' not found in repository"))?;
        Ok(serde_json::from_str(&txt)?)
    }

    pub fn update_session_metadata(
        &self,
        session_id: &str,
        pinned_baseline: Option<bool>,
        add_tags: &[String],
        notes: Option<String>,
        scene: Option<String>,
    ) -> Result<SessionRecord> {
        let _lock = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut rec = self.get_session(session_id)?;
        if let Some(pin) = pinned_baseline {
            rec.pinned_baseline = pin;
        }
        for t in add_tags {
            if !t.trim().is_empty() && !rec.tags.contains(t) {
                rec.tags.push(t.clone());
            }
        }
        if let Some(n) = notes {
            rec.notes = n;
        }
        if let Some(sc) = scene {
            if !sc.trim().is_empty() {
                rec.scene = sc;
            }
        }
        profiler_storage::check_id(session_id)?;
        let p = self.sessions_dir().join(format!("{session_id}.json"));
        profiler_storage::atomic_write(&p, serde_json::to_vec_pretty(&rec)?)?;
        Ok(rec)
    }

    pub fn load_summary(&self, artifact_id_or_rel: &str) -> Result<ArtifactSummary> {
        let id = match artifact_id_or_rel.strip_prefix("summaries/") {
            Some(name) => name.strip_suffix(".summary.json").context("Invalid summary name")?,
            None => artifact_id_or_rel,
        };
        profiler_storage::check_id(id)?;
        let path = self.summaries_dir().join(format!("{id}.summary.json"));
        let txt = fs::read_to_string(&path)
            .with_context(|| format!("Summary file {} not found", path.display()))?;
        Ok(serde_json::from_str(&txt)?)
    }

    /// Recompute a historical RAW budget summary only on explicit request.
    pub fn reindex_cpu_budget(&self, artifact_id: &str) -> Result<()> {
        let _lock = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (session, art) = self.find_artifact_session(artifact_id)?;
        let mut summary = self.load_summary(&art.summary_rel_path)?;
        let ArtifactSummaryPayload::Raw(raw) = &mut summary.payload else {
            bail!("Budget reindex requires a RAW artifact");
        };
        let (_, blob) = self.resolve_artifact_blob(artifact_id)?;
        let parsed = CpuProfileSession::load_file(&blob)?;
        let config = CpuBudgetConfig::load(&self.root_dir)?;
        raw.cpu_budget = Some(CpuBudgetSummary::from_session(&parsed, config.projects.get(&session.project), artifact_id));
        let dest = self.root_dir.join(&art.summary_rel_path);
        profiler_storage::atomic_write(dest, serde_json::to_vec_pretty(&summary)?)?;
        Ok(())
    }

    /// Rebuild only the immutable measurement inventory, retaining capture/device metadata.
    pub fn reindex_omem_budget(&self, artifact_id: &str) -> Result<()> {
        let _lock = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_, art) = self.find_artifact_session(artifact_id)?;
        let mut summary = self.load_summary(&art.summary_rel_path)?;
        let ArtifactSummaryPayload::Omem(omem) = &mut summary.payload else {
            bail!("Object Memory budget reindex requires an .omem artifact");
        };
        let (_, blob) = self.resolve_artifact_blob(artifact_id)?;
        let parsed = ObjectMemorySnapshot::load_file(&blob)?;
        let values = SnapshotValues::from_capture(&parsed)?;
        omem.serialized_files_bytes = values.serialized_files.unwrap_or(0);
        omem.workbench_values = Some(values);
        let dest = self.root_dir.join(&art.summary_rel_path);
        profiler_storage::atomic_write(dest, serde_json::to_vec_pretty(&summary)?)?;
        Ok(())
    }

    /// Resolves the physical path to a Tier-2 raw capture file given `(session_id, artifact_id)` or `artifact_id`.
    pub fn resolve_artifact_blob(&self, artifact_id: &str) -> Result<(SessionArtifactRef, PathBuf)> {
        for rec in self.list_sessions(&SessionFilter::default())? {
            for art in rec.artifacts {
                if art.artifact_id == artifact_id {
                    let Some(ref bp) = art.blob_path else {
                        bail!(
                            "Raw blob for artifact '{}' was pruned; Tier-1 summary remains available",
                            art.artifact_id
                        );
                    };
                    let candidate = PathBuf::from(bp);
                    let resolved = if candidate.is_absolute() && candidate.exists() {
                        candidate
                    } else {
                        self.root_dir.join(bp)
                    };
                    if !resolved.exists() {
                        bail!("Raw capture file '{}' no longer exists on disk", resolved.display());
                    }
                    return Ok((art, resolved));
                }
            }
        }
        Err(anyhow!("Artifact '{artifact_id}' not found in repository"))
    }

    pub fn find_artifact_session(&self, artifact_id: &str) -> Result<(SessionRecord, SessionArtifactRef)> {
        for rec in self.list_sessions(&SessionFilter::default())? {
            if let Some(art) = rec.artifacts.iter().find(|a| a.artifact_id == artifact_id).cloned() {
                return Ok((rec, art));
            }
        }
        Err(anyhow!("Artifact '{artifact_id}' not found in repository"))
    }

    /// Lists independent capture records strictly scoped to a single format (`"raw"`, `"omem"`, or `"snap"`),
    /// enriched with Tier-1 `.summary.json` metrics so each format workspace renders tailored columns!
    pub fn list_artifacts_by_format(
        &self,
        format: &str,
        filter: &SessionFilter,
    ) -> Result<Vec<FormatArtifactRecord>> {
        let want = format.trim().to_lowercase();
        let sessions = self.list_sessions(filter)?;
        let mut out = Vec::new();
        for s in sessions {
            for art in s.artifacts {
                if art.format != want {
                    continue;
                }
                let Ok(summary) = self.load_summary(&art.summary_rel_path) else {
                    continue;
                };
                let blob_available = art.blob_path.as_ref().map_or(false, |bp| {
                    let cand = PathBuf::from(bp);
                    if cand.is_absolute() {
                        cand.exists()
                    } else {
                        self.root_dir.join(bp).exists()
                    }
                });
                out.push(FormatArtifactRecord {
                    artifact_id: art.artifact_id,
                    session_id: s.session_id.clone(),
                    format: art.format,
                    original_filename: art.original_filename,
                    raw_size_bytes: art.raw_size_bytes,
                    health_score: art.health_score,
                    blob_available,
                    pinned_baseline: s.pinned_baseline,
                    project: s.project.clone(),
                    app_version: s.app_version.clone(),
                    unity_version: summary.unity_version.clone().or_else(|| s.unity_version.clone()),
                    platform: summary.platform.clone(),
                    device_model: s.device_model.clone(),
                    git_branch: s.git_branch.clone(),
                    git_commit: s.git_commit.clone(),
                    scene: s.scene.clone(),
                    notes: s.notes.clone(),
                    created_at_utc: summary.created_at_utc,
                    payload: summary.payload,
                });
            }
        }
        out.sort_by(|a, b| {
            b.created_at_utc
                .cmp(&a.created_at_utc)
                .then_with(|| b.artifact_id.cmp(&a.artifact_id))
        });
        Ok(out)
    }

    /// Prunes Tier-2 `blobs/` belonging to non-pinned sessions older than `keep_days`, while keeping all Tier-1 `.summary.json` files intact!
    pub fn prune_old_blobs(&self, keep_days: i64, dry_run: bool) -> Result<PruneReport> {
        let _lock = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = Utc::now() - ChronoDuration::days(keep_days.max(0));
        let sessions = self.list_sessions(&SessionFilter::default())?;
        let scanned_sessions = sessions.len();

        // Collect SHA blobs still needed by recent or pinned sessions
        let mut protected_rel_blobs = FxHashSet::default();
        for s in &sessions {
            if s.pinned_baseline || s.created_at_utc >= cutoff {
                for a in &s.artifacts {
                    if let Some(ref bp) = a.blob_path {
                        if bp.starts_with("blobs/") {
                            protected_rel_blobs.insert(bp.clone());
                        }
                    }
                }
            }
        }

        let mut counted = FxHashSet::default();
        let mut pruned_blobs_count = 0usize;
        let mut reclaimed_bytes = 0u64;

        for mut s in sessions {
            if s.pinned_baseline || s.created_at_utc >= cutoff {
                continue;
            }
            let mut modified = false;
            for a in &mut s.artifacts {
                if let Some(bp) = a.blob_path.clone() {
                    if bp.starts_with("blobs/") && !protected_rel_blobs.contains(&bp) {
                        let abs = self.root_dir.join(&bp);
                        profiler_storage::check_id(&bp[6..])?;
                        if counted.insert(bp.clone()) && abs.exists() {
                            let sz = fs::metadata(&abs).map(|m| m.len()).unwrap_or(0);
                            reclaimed_bytes += sz;
                            pruned_blobs_count += 1;
                            if !dry_run {
                                fs::remove_file(&abs)?;
                            }
                        }
                        if !dry_run {
                            a.blob_path = None;
                            modified = true;
                        }
                    }
                }
            }
            if modified && !dry_run {
                profiler_storage::check_id(&s.session_id)?;
                let p = self.sessions_dir().join(format!("{}.json", s.session_id));
                profiler_storage::atomic_write(&p, serde_json::to_vec_pretty(&s)?)?;
            }
        }

        Ok(PruneReport {
            scanned_sessions,
            pruned_blobs_count,
            reclaimed_bytes,
            dry_run,
        })
    }
}

// ============================================================================
// 3. Historical Data Trends & Automatic Regression Blame (`ump trend`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FormatArtifactRecord {
    pub artifact_id: String,
    pub session_id: String,
    pub format: String,
    pub original_filename: String,
    pub raw_size_bytes: u64,
    pub health_score: u8,
    pub blob_available: bool,
    pub pinned_baseline: bool,
    pub project: String,
    pub app_version: String,
    pub unity_version: Option<String>,
    pub platform: String,
    pub device_model: String,
    pub git_branch: String,
    pub git_commit: String,
    pub scene: String,
    pub notes: String,
    pub created_at_utc: DateTime<Utc>,
    pub payload: ArtifactSummaryPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FormatTrendPoint {
    pub artifact_id: String,
    pub session_id: String,
    pub format: String,
    pub label: String,
    pub original_filename: String,
    pub scene: String,
    pub app_version: String,
    pub git_commit: String,
    pub pinned_baseline: bool,
    pub health_score: u8,
    pub created_at_utc: DateTime<Utc>,
    pub payload: ArtifactSummaryPayload,
    pub regressions: Vec<RegressionBlameItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FormatTrendReport {
    pub format: String,
    pub points: Vec<FormatTrendPoint>,
}

pub fn compute_format_trends(
    repo: &UmpRepository,
    format: &str,
    filter: &SessionFilter,
    last_n: usize,
) -> Result<FormatTrendReport> {
    let mut items = repo.list_artifacts_by_format(format, filter)?;
    items.truncate(last_n.max(2));
    items.reverse(); // chronological: oldest -> newest

    let mut points = Vec::with_capacity(items.len());
    let mut prev_snap: Option<(u64, Vec<(String, u64)>)> = None;
    let mut prev_omem: Option<(u64, Vec<(String, u64)>)> = None;
    let mut prev_raw: Option<(f64, Vec<(String, u64)>)> = None;

    for item in items {
        let mut regressions = Vec::new();
        match &item.payload {
            ArtifactSummaryPayload::Snap(m) => {
                if let Some((prev_b, ref prev_top)) = prev_snap {
                    let delta = m.committed_bytes as i64 - prev_b as i64;
                    if delta >= 5 * 1024 * 1024 {
                        regressions.push(RegressionBlameItem {
                            domain: "SNAP".to_string(),
                            summary: format!("Committed 净增长 {}", format_signed_bytes(delta)),
                            top_contributors: diff_top_pairs(prev_top, &m.top_types, false),
                        });
                    }
                }
                prev_snap = Some((m.committed_bytes, m.top_types.clone()));
            }
            ArtifactSummaryPayload::Omem(o) => {
                if let Some((prev_b, ref prev_top)) = prev_omem {
                    let delta = o.total_tracked_bytes as i64 - prev_b as i64;
                    if delta >= 2 * 1024 * 1024 {
                        regressions.push(RegressionBlameItem {
                            domain: "OMEM".to_string(),
                            summary: format!("Tracked 对象内存增长 {}", format_signed_bytes(delta)),
                            top_contributors: diff_top_pairs(prev_top, &o.top_classes, false),
                        });
                    }
                }
                prev_omem = Some((o.total_tracked_bytes, o.top_classes.clone()));
            }
            ArtifactSummaryPayload::Raw(r) => {
                if let Some((prev_p95, ref prev_top)) = prev_raw {
                    let d_ms = r.p95_frame_ms - prev_p95;
                    if d_ms >= 0.8 {
                        regressions.push(RegressionBlameItem {
                            domain: "RAW".to_string(),
                            summary: format!("P95 帧耗时退化 +{d_ms:.2} ms"),
                            top_contributors: diff_top_pairs(prev_top, &r.top_markers_self_us, true),
                        });
                    }
                }
                prev_raw = Some((r.p95_frame_ms, r.top_markers_self_us.clone()));
            }
        }

        let label = if !item.git_commit.is_empty() {
            format!(
                "{} ({})",
                item.app_version,
                item.git_commit.chars().take(7).collect::<String>()
            )
        } else {
            format!("{} ({})", item.scene, item.original_filename)
        };

        points.push(FormatTrendPoint {
            artifact_id: item.artifact_id,
            session_id: item.session_id,
            format: item.format,
            label,
            original_filename: item.original_filename,
            scene: item.scene,
            app_version: item.app_version,
            git_commit: item.git_commit,
            pinned_baseline: item.pinned_baseline,
            health_score: item.health_score,
            created_at_utc: item.created_at_utc,
            payload: item.payload,
            regressions,
        });
    }

    Ok(FormatTrendReport {
        format: format.trim().to_lowercase(),
        points,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegressionBlameItem {
    pub domain: String,
    pub summary: String,
    pub top_contributors: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrendPoint {
    pub session_id: String,
    pub label: String,
    pub created_at_utc: DateTime<Utc>,
    pub app_version: String,
    pub git_commit: String,
    pub scene: String,
    pub pinned_baseline: bool,
    // Memory metrics (from `.snap` or `.omem`)
    pub committed_or_tracked_bytes: Option<u64>,
    pub resident_bytes: Option<u64>,
    pub texture_or_unity_obj_bytes: Option<u64>,
    pub duplicate_waste_bytes: Option<u64>,
    pub leaked_shells_count: Option<usize>,
    // CPU metrics (from `.raw`)
    pub avg_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub p95_frame_ms: Option<f64>,
    pub main_busy_ms: Option<f64>,
    pub gc_alloc_per_frame_bytes: Option<u64>,
    pub jank_per_10min: Option<f64>,
    // Blame items compared to immediately preceding point
    pub regressions: Vec<RegressionBlameItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoricalTrendReport {
    pub filter: SessionFilter,
    pub points: Vec<TrendPoint>,
}

fn diff_top_pairs(prev: &[(String, u64)], curr: &[(String, u64)], is_microseconds: bool) -> Vec<String> {
    let prev_map: FxHashMap<&str, u64> = prev.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let mut deltas: Vec<(&str, i64)> = curr
        .iter()
        .map(|(k, v)| {
            let pv = prev_map.get(k.as_str()).copied().unwrap_or(0);
            (k.as_str(), *v as i64 - pv as i64)
        })
        .filter(|(_, d)| *d > 0)
        .collect();
    deltas.sort_by(|a, b| b.1.cmp(&a.1));
    deltas
        .into_iter()
        .take(4)
        .map(|(name, d)| {
            if is_microseconds {
                format!("{name} (+{:.2} ms/f)", d as f64 / 1000.0)
            } else {
                format!("{name} ({})", format_signed_bytes(d))
            }
        })
        .collect()
}

pub fn compute_historical_trends(
    repo: &UmpRepository,
    filter: &SessionFilter,
    last_n: usize,
) -> Result<HistoricalTrendReport> {
    let mut sessions = repo.list_sessions(filter)?;
    sessions.truncate(last_n.max(2));
    // Reverse to chronological order (oldest -> newest)
    sessions.reverse();

    let mut points: Vec<TrendPoint> = Vec::with_capacity(sessions.len());
    let mut prev_mem_top: Option<(u64, Vec<(String, u64)>)> = None;
    let mut prev_cpu_top: Option<(f64, Vec<(String, u64)>)> = None;

    for s in sessions {
        let mut pt = TrendPoint {
            label: if !s.git_commit.is_empty() {
                format!("{} ({})", s.app_version, s.git_commit.chars().take(7).collect::<String>())
            } else {
                format!("{} [{}]", s.scene, s.session_id)
            },
            session_id: s.session_id.clone(),
            created_at_utc: s.created_at_utc,
            app_version: s.app_version.clone(),
            git_commit: s.git_commit.clone(),
            scene: s.scene.clone(),
            pinned_baseline: s.pinned_baseline,
            committed_or_tracked_bytes: None,
            resident_bytes: None,
            texture_or_unity_obj_bytes: None,
            duplicate_waste_bytes: None,
            leaked_shells_count: None,
            avg_fps: None,
            low_1pct_fps: None,
            p95_frame_ms: None,
            main_busy_ms: None,
            gc_alloc_per_frame_bytes: None,
            jank_per_10min: None,
            regressions: Vec::new(),
        };

        let mut cur_mem_top: Option<(u64, Vec<(String, u64)>)> = None;
        let mut cur_cpu_top: Option<(f64, Vec<(String, u64)>)> = None;

        for art in &s.artifacts {
            let Ok(sum) = repo.load_summary(&art.summary_rel_path) else {
                continue;
            };
            match sum.payload {
                ArtifactSummaryPayload::Snap(m) => {
                    pt.committed_or_tracked_bytes = Some(m.committed_bytes);
                    pt.resident_bytes = Some(m.resident_bytes);
                    pt.texture_or_unity_obj_bytes = Some(m.texture2d_bytes);
                    pt.duplicate_waste_bytes = Some(m.duplicate_waste_bytes);
                    pt.leaked_shells_count = Some(m.leaked_shells_count);
                    cur_mem_top = Some((m.committed_bytes, m.top_types));
                }
                ArtifactSummaryPayload::Omem(o) => {
                    if pt.committed_or_tracked_bytes.is_none() {
                        pt.committed_or_tracked_bytes = Some(o.total_tracked_bytes);
                    }
                    if pt.texture_or_unity_obj_bytes.is_none() {
                        pt.texture_or_unity_obj_bytes = Some(o.unity_objects_bytes);
                    }
                    if pt.duplicate_waste_bytes.is_none() {
                        pt.duplicate_waste_bytes = Some(o.duplicate_waste_bytes);
                    }
                    if cur_mem_top.is_none() {
                        cur_mem_top = Some((o.total_tracked_bytes, o.top_classes));
                    }
                }
                ArtifactSummaryPayload::Raw(r) => {
                    pt.avg_fps = Some(r.avg_fps);
                    pt.low_1pct_fps = Some(r.low_1pct_fps);
                    pt.p95_frame_ms = Some(r.p95_frame_ms);
                    pt.main_busy_ms = Some(r.main_busy_ms);
                    pt.gc_alloc_per_frame_bytes = Some(r.gc_alloc_per_frame_bytes);
                    pt.jank_per_10min = Some(r.jank_per_10min);
                    cur_cpu_top = Some((r.p95_frame_ms, r.top_markers_self_us));
                }
            }
        }

        if let (Some((prev_b, ref p_list)), Some((cur_b, ref c_list))) = (&prev_mem_top, &cur_mem_top) {
            let delta = *cur_b as i64 - *prev_b as i64;
            if delta >= 5 * 1024 * 1024 {
                pt.regressions.push(RegressionBlameItem {
                    domain: "Memory".to_string(),
                    summary: format!("内存净增长 {}", format_signed_bytes(delta)),
                    top_contributors: diff_top_pairs(p_list, c_list, false),
                });
            }
        }
        if let (Some((prev_p95, ref p_list)), Some((cur_p95, ref c_list))) =
            (&prev_cpu_top, &cur_cpu_top)
        {
            let d_ms = cur_p95 - prev_p95;
            if d_ms >= 0.8 {
                pt.regressions.push(RegressionBlameItem {
                    domain: "CPU".to_string(),
                    summary: format!("P95 帧耗时退化 +{d_ms:.2} ms"),
                    top_contributors: diff_top_pairs(p_list, c_list, true),
                });
            }
        }

        if cur_mem_top.is_some() {
            prev_mem_top = cur_mem_top;
        }
        if cur_cpu_top.is_some() {
            prev_cpu_top = cur_cpu_top;
        }
        points.push(pt);
    }

    Ok(HistoricalTrendReport {
        filter: filter.clone(),
        points,
    })
}

/// Renders an inline Unicode sparkline (`▁▂▃▄▅▆▇█`) for terminal trend tables.
pub fn render_sparkline(values: &[f64]) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if values.is_empty() {
        return String::new();
    }
    let min_v = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max_v = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max_v - min_v).abs();
    values
        .iter()
        .map(|&v| {
            if span < 1e-9 {
                BARS[3]
            } else {
                let idx = (((v - min_v) / span) * 7.0).round() as usize;
                BARS[idx.min(7)]
            }
        })
        .collect()
}

// ============================================================================
// 4. Declarative Performance Budgets & CI Regression Gates (`ump gate`)
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PerformanceBudget {
    // `.snap` absolute budgets
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_committed_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_resident_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duplicate_waste_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_leaked_shells: Option<usize>,
    // `.omem` absolute budgets
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_omem_tracked_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_orphan_assets_mb: Option<f64>,
    // `.raw` CPU absolute budgets
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_avg_fps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_low_1pct_fps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_p95_frame_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_p99_frame_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_gc_alloc_per_frame_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_jank_per_10min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_big_jank_count: Option<usize>,
    // Relative regression thresholds (compared to a baseline capture)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_committed_growth_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_committed_growth_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_omem_growth_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_p95_regression_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_main_busy_regression_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_gc_per_frame_growth_bytes: Option<i64>,
}

impl PerformanceBudget {
    pub fn default_recommended() -> Self {
        Self {
            max_committed_mb: Some(2048.0),
            max_resident_mb: Some(800.0),
            max_duplicate_waste_mb: Some(15.0),
            max_leaked_shells: Some(0),
            max_omem_tracked_mb: None,
            max_orphan_assets_mb: Some(25.0),
            min_avg_fps: Some(55.0),
            min_low_1pct_fps: Some(40.0),
            max_p95_frame_ms: Some(20.0),
            max_p99_frame_ms: Some(28.0),
            max_gc_alloc_per_frame_bytes: Some(2048),
            max_jank_per_10min: Some(15.0),
            max_big_jank_count: Some(0),
            max_committed_growth_pct: Some(5.0),
            max_committed_growth_mb: Some(30.0),
            max_omem_growth_mb: None,
            max_p95_regression_ms: Some(1.5),
            max_main_busy_regression_ms: Some(1.0),
            max_gc_per_frame_growth_bytes: Some(512),
        }
    }

    pub fn default_for_format(format: &str) -> Self {
        match format.trim().to_lowercase().as_str() {
            "raw" => Self {
                min_avg_fps: Some(55.0),
                min_low_1pct_fps: Some(40.0),
                max_p95_frame_ms: Some(20.0),
                max_p99_frame_ms: Some(28.0),
                max_gc_alloc_per_frame_bytes: Some(2048),
                max_jank_per_10min: Some(15.0),
                max_big_jank_count: Some(0),
                max_p95_regression_ms: Some(1.5),
                max_main_busy_regression_ms: Some(1.0),
                max_gc_per_frame_growth_bytes: Some(512),
                ..Default::default()
            },
            "omem" => Self {
                max_omem_tracked_mb: Some(512.0),
                max_orphan_assets_mb: Some(20.0),
                max_duplicate_waste_mb: Some(10.0),
                max_omem_growth_mb: Some(20.0),
                ..Default::default()
            },
            "snap" => Self {
                max_committed_mb: Some(2048.0),
                max_resident_mb: Some(800.0),
                max_duplicate_waste_mb: Some(15.0),
                max_leaked_shells: Some(0),
                max_committed_growth_pct: Some(5.0),
                max_committed_growth_mb: Some(30.0),
                ..Default::default()
            },
            _ => Self::default_recommended(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateCheckRow {
    pub rule_name: String,
    pub actual: String,
    pub threshold: String,
    pub passed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateEvaluationReport {
    pub target_name: String,
    pub baseline_name: Option<String>,
    pub passed: bool,
    pub total_checks: usize,
    pub failed_checks: usize,
    pub checks: Vec<GateCheckRow>,
    pub blame_notes: Vec<String>,
}

impl GateEvaluationReport {
    /// Renders a GitHub / GitLab Merge Request comment-ready Markdown table!
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        let status_icon = if self.passed { "✅ PASSED" } else { "❌ FAILED" };
        let _ = writeln!(
            md,
            "## Unity Performance Gate: {status_icon} (`{}`)\n",
            self.target_name
        );
        if let Some(ref base) = self.baseline_name {
            let _ = writeln!(md, "- **Baseline**: `{base}`");
        }
        let _ = writeln!(
            md,
            "- **Checks**: {} passed / {} total ({} failed)\n",
            self.total_checks.saturating_sub(self.failed_checks),
            self.total_checks,
            self.failed_checks
        );
        let _ = writeln!(md, "| Status | Metric / Rule | Actual | Budget / Limit |");
        let _ = writeln!(md, "| :---: | :--- | :--- | :--- |");
        for c in &self.checks {
            let icon = if c.passed { "✅" } else { "❌" };
            let _ = writeln!(
                md,
                "| {icon} | `{}` | **{}** | `{}` |",
                c.rule_name, c.actual, c.threshold
            );
        }
        if !self.blame_notes.is_empty() {
            let _ = writeln!(md, "\n### Top Contributors / Blame");
            for b in &self.blame_notes {
                let _ = writeln!(md, "- {b}");
            }
        }
        md
    }
}

pub fn evaluate_budget_gate(
    summaries: &[ArtifactSummary],
    baseline_summaries: &[ArtifactSummary],
    budget: &PerformanceBudget,
    target_label: &str,
    baseline_label: Option<&str>,
) -> GateEvaluationReport {
    let mut checks: Vec<GateCheckRow> = Vec::new();
    let mut blame_notes: Vec<String> = Vec::new();

    let base_snap = baseline_summaries.iter().find_map(|s| match &s.payload {
        ArtifactSummaryPayload::Snap(m) => Some(m),
        _ => None,
    });
    let base_omem = baseline_summaries.iter().find_map(|s| match &s.payload {
        ArtifactSummaryPayload::Omem(o) => Some(o),
        _ => None,
    });
    let base_raw = baseline_summaries.iter().find_map(|s| match &s.payload {
        ArtifactSummaryPayload::Raw(r) => Some(r),
        _ => None,
    });

    for sum in summaries {
        match &sum.payload {
            ArtifactSummaryPayload::Snap(m) => {
                let comm_mb = m.committed_bytes as f64 / (1024.0 * 1024.0);
                let res_mb = m.resident_bytes as f64 / (1024.0 * 1024.0);
                let dup_mb = m.duplicate_waste_bytes as f64 / (1024.0 * 1024.0);

                if let Some(lim) = budget.max_committed_mb {
                    checks.push(GateCheckRow {
                        rule_name: "snap.committed_mb".to_string(),
                        actual: format!("{comm_mb:.2} MiB"),
                        threshold: format!("<= {lim:.2} MiB"),
                        passed: comm_mb <= lim,
                    });
                }
                if let Some(lim) = budget.max_resident_mb {
                    checks.push(GateCheckRow {
                        rule_name: "snap.resident_mb".to_string(),
                        actual: format!("{res_mb:.2} MiB"),
                        threshold: format!("<= {lim:.2} MiB"),
                        passed: res_mb <= lim,
                    });
                }
                if let Some(lim) = budget.max_duplicate_waste_mb {
                    let ok = dup_mb <= lim;
                    if !ok {
                        blame_notes.push(format!(
                            "Duplicate Native Assets waste {} (exceeds {lim:.1} MiB budget)",
                            format_bytes(m.duplicate_waste_bytes)
                        ));
                    }
                    checks.push(GateCheckRow {
                        rule_name: "snap.duplicate_waste_mb".to_string(),
                        actual: format!("{dup_mb:.2} MiB"),
                        threshold: format!("<= {lim:.2} MiB"),
                        passed: ok,
                    });
                }
                if let Some(lim) = budget.max_leaked_shells {
                    checks.push(GateCheckRow {
                        rule_name: "snap.leaked_shells".to_string(),
                        actual: format!("{}", m.leaked_shells_count),
                        threshold: format!("<= {lim}"),
                        passed: m.leaked_shells_count <= lim,
                    });
                }

                if let Some(bm) = base_snap {
                    let delta_b = m.committed_bytes as i64 - bm.committed_bytes as i64;
                    let delta_mb = delta_b as f64 / (1024.0 * 1024.0);
                    let delta_pct = (bm.committed_bytes > 0)
                        .then(|| delta_b as f64 / bm.committed_bytes as f64 * 100.0);
                    if let Some(lim_mb) = budget.max_committed_growth_mb {
                        let ok = delta_mb <= lim_mb;
                        if !ok {
                            for c in diff_top_pairs(&bm.top_types, &m.top_types, false) {
                                blame_notes.push(format!("Memory growth contributor: `{c}`"));
                            }
                        }
                        checks.push(GateCheckRow {
                            rule_name: "snap.delta_committed_mb".to_string(),
                            actual: format!("{delta_mb:+.2} MiB"),
                            threshold: format!("<= +{lim_mb:.2} MiB"),
                            passed: ok,
                        });
                    }
                    if let Some(lim_pct) = budget.max_committed_growth_pct {
                        checks.push(GateCheckRow {
                            rule_name: "snap.delta_committed_pct".to_string(),
                            actual: delta_pct.map(|p| format!("{p:+.2}%")).unwrap_or_else(|| "N/A (zero baseline)".into()),
                            threshold: format!("<= +{lim_pct:.2}%"),
                            passed: delta_pct.is_some_and(|p| p <= lim_pct),
                        });
                    }
                }
            }
            ArtifactSummaryPayload::Omem(o) => {
                let tracked_mb = o.total_tracked_bytes as f64 / (1024.0 * 1024.0);
                let dup_mb = o.duplicate_waste_bytes as f64 / (1024.0 * 1024.0);
                let orph_mb = o.orphan_native_bytes as f64 / (1024.0 * 1024.0);
                if let Some(lim) = budget.max_omem_tracked_mb {
                    checks.push(GateCheckRow {
                        rule_name: "omem.tracked_mb".to_string(),
                        actual: format!("{tracked_mb:.2} MiB"),
                        threshold: format!("<= {lim:.2} MiB"),
                        passed: tracked_mb <= lim,
                    });
                }
                if let Some(lim) = budget.max_duplicate_waste_mb {
                    checks.push(GateCheckRow {
                        rule_name: "omem.duplicate_waste_mb".to_string(),
                        actual: format!("{dup_mb:.2} MiB"),
                        threshold: format!("<= {lim:.2} MiB"),
                        passed: dup_mb <= lim,
                    });
                }
                if let Some(lim) = budget.max_orphan_assets_mb {
                    checks.push(GateCheckRow {
                        rule_name: "omem.orphan_native_assets_mb".to_string(),
                        actual: format!("{orph_mb:.2} MiB"),
                        threshold: format!("<= {lim:.2} MiB"),
                        passed: orph_mb <= lim,
                    });
                }
                if let Some(bo) = base_omem {
                    let delta_b = o.total_tracked_bytes as i64 - bo.total_tracked_bytes as i64;
                    let delta_mb = delta_b as f64 / (1024.0 * 1024.0);
                    if let Some(lim_mb) = budget.max_omem_growth_mb {
                        let ok = delta_mb <= lim_mb;
                        if !ok {
                            for c in diff_top_pairs(&bo.top_classes, &o.top_classes, false) {
                                blame_notes.push(format!("ObjectMemory growth contributor: `{c}`"));
                            }
                        }
                        checks.push(GateCheckRow {
                            rule_name: "omem.delta_tracked_mb".to_string(),
                            actual: format!("{delta_mb:+.2} MiB"),
                            threshold: format!("<= +{lim_mb:.2} MiB"),
                            passed: ok,
                        });
                    }
                }
            }
            ArtifactSummaryPayload::Raw(r) => {
                if let Some(lim) = budget.min_avg_fps {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.avg_fps".to_string(),
                        actual: format!("{:.1} FPS", r.avg_fps),
                        threshold: format!(">= {lim:.1} FPS"),
                        passed: r.avg_fps >= lim,
                    });
                }
                if let Some(lim) = budget.min_low_1pct_fps {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.low_1pct_fps".to_string(),
                        actual: format!("{:.1} FPS", r.low_1pct_fps),
                        threshold: format!(">= {lim:.1} FPS"),
                        passed: r.low_1pct_fps >= lim,
                    });
                }
                if let Some(lim) = budget.max_p95_frame_ms {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.p95_frame_ms".to_string(),
                        actual: format!("{:.2} ms", r.p95_frame_ms),
                        threshold: format!("<= {lim:.2} ms"),
                        passed: r.p95_frame_ms <= lim,
                    });
                }
                if let Some(lim) = budget.max_p99_frame_ms {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.p99_frame_ms".to_string(),
                        actual: format!("{:.2} ms", r.p99_frame_ms),
                        threshold: format!("<= {lim:.2} ms"),
                        passed: r.p99_frame_ms <= lim,
                    });
                }
                if let Some(lim) = budget.max_gc_alloc_per_frame_bytes {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.gc_alloc_per_frame".to_string(),
                        actual: format_bytes(r.gc_alloc_per_frame_bytes),
                        threshold: format!("<= {}", format_bytes(lim)),
                        passed: r.gc_alloc_per_frame_bytes <= lim,
                    });
                }
                if let Some(lim) = budget.max_jank_per_10min {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.jank_per_10min".to_string(),
                        actual: format!("{:.1}", r.jank_per_10min),
                        threshold: format!("<= {lim:.1}"),
                        passed: r.jank_per_10min <= lim,
                    });
                }
                if let Some(lim) = budget.max_big_jank_count {
                    checks.push(GateCheckRow {
                        rule_name: "cpu.big_jank_count".to_string(),
                        actual: format!("{}", r.big_jank_count),
                        threshold: format!("<= {lim}"),
                        passed: r.big_jank_count <= lim,
                    });
                }

                if let Some(br) = base_raw {
                    let d_p95 = r.p95_frame_ms - br.p95_frame_ms;
                    let d_busy = r.main_busy_ms - br.main_busy_ms;
                    let d_gc = r.gc_alloc_per_frame_bytes as i64 - br.gc_alloc_per_frame_bytes as i64;
                    if let Some(lim) = budget.max_p95_regression_ms {
                        let ok = d_p95 <= lim;
                        if !ok {
                            for c in diff_top_pairs(&br.top_markers_self_us, &r.top_markers_self_us, true) {
                                blame_notes.push(format!("CPU hotspot regression: `{c}`"));
                            }
                        }
                        checks.push(GateCheckRow {
                            rule_name: "cpu.delta_p95_ms".to_string(),
                            actual: format!("{d_p95:+.2} ms"),
                            threshold: format!("<= +{lim:.2} ms"),
                            passed: ok,
                        });
                    }
                    if let Some(lim) = budget.max_main_busy_regression_ms {
                        checks.push(GateCheckRow {
                            rule_name: "cpu.delta_main_busy_ms".to_string(),
                            actual: format!("{d_busy:+.2} ms"),
                            threshold: format!("<= +{lim:.2} ms"),
                            passed: d_busy <= lim,
                        });
                    }
                    if let Some(lim) = budget.max_gc_per_frame_growth_bytes {
                        checks.push(GateCheckRow {
                            rule_name: "cpu.delta_gc_per_frame".to_string(),
                            actual: format_signed_bytes(d_gc),
                            threshold: format!("<= +{} B", lim),
                            passed: d_gc <= lim,
                        });
                    }
                }
            }
        }
    }

    let total_checks = checks.len();
    let failed_checks = checks.iter().filter(|c| !c.passed).count();
    if checks.is_empty() {
        blame_notes.push("No applicable budget checks for this input".into());
    }
    let passed = total_checks > 0 && failed_checks == 0;

    GateEvaluationReport {
        target_name: target_label.to_string(),
        baseline_name: baseline_label.map(str::to_string),
        passed,
        total_checks,
        failed_checks,
        checks,
        blame_notes,
    }
}
