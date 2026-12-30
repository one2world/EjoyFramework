//! Project-specific CPU budget and persisted, RAW-independent summary evaluation.
use super::profiler::{is_marker_wait, is_profiler_overhead_name, CpuProfileSession, ProfilerFrame, ProfilerThread};
use crate::store::sha256_hex;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, fs, path::Path};

const ALGORITHM: &str = "exclusive-cpu-self-v3";
const MAX_DEFINITIONS: usize = 200;
pub const TIERS: [&str; 4] = ["extreme", "high", "medium", "low"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CpuBudgetConfig {
    pub projects: BTreeMap<String, ProjectConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectConfig {
    #[serde(flatten)]
    platforms: BTreeMap<String, BTreeMap<String, PlatformTier>>,
    #[serde(with = "model_rules", skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ModelRule>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hardware: Vec<HardwareRule>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tiers: BTreeMap<String, DeviceBudget>,
    pub metrics: Vec<ModuleMetric>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub record_devices: BTreeMap<String, RecordDevice>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PlatformTier {
    models: Vec<model_rules::Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_fps: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    limits: Vec<MetricLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    special: Option<SpecialBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<HealthWeights>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecordDevice {
    pub model: Option<String>,
    pub tier: Option<String>,
    pub soc: Option<String>,
    pub cpu: Option<String>,
    pub captured_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRule {
    pub platform: String,
    pub model: String,
    pub tier: String,
    pub budget: Option<DeviceBudget>,
}

// Keep the matcher on one normalized representation; read the former flat
// array as well as the editable platform → tier → model list format.
mod model_rules {
    use super::*;
    use serde::{Deserializer, Serializer};

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct Override {
        pub(super) model: String,
        pub(super) budget: DeviceBudget,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(untagged)]
    pub(super) enum Entry {
        Model(String),
        Override(Override),
    }

    impl Entry {
        pub(super) fn name(&self) -> &str {
            match self { Self::Model(name) => name, Self::Override(row) => &row.model }
        }
        pub(super) fn budget(&self) -> Option<&DeviceBudget> {
            match self { Self::Model(_) => None, Self::Override(row) => Some(&row.budget) }
        }
    }

    type Grouped = BTreeMap<String, BTreeMap<String, Vec<Entry>>>;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Input {
        Grouped(Grouped),
        Flat(Vec<ModelRule>),
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<ModelRule>, D::Error> {
        match Input::deserialize(deserializer)? {
            Input::Flat(rows) => Ok(rows),
            Input::Grouped(grouped) => {
                let mut rows = Vec::new();
                for (platform, tiers) in grouped {
                    if platform.trim().is_empty() {
                        return Err(serde::de::Error::custom("empty platform name in models"));
                    }
                    for (tier, models) in tiers {
                        if !TIERS.contains(&tier.as_str()) {
                            return Err(serde::de::Error::custom(format!("unknown device tier in models: {tier}")));
                        }
                        for entry in models {
                            let (model, budget) = match entry {
                                Entry::Model(model) => (model, None),
                                Entry::Override(row) => (row.model, Some(row.budget)),
                            };
                            rows.push(ModelRule { platform: platform.clone(), tier: tier.clone(), model, budget });
                        }
                    }
                }
                Ok(rows)
            }
        }
    }

    pub(super) fn serialize<S: Serializer>(rows: &[ModelRule], serializer: S) -> Result<S::Ok, S::Error> {
        let mut grouped = Grouped::new();
        for row in rows {
            let entry = match &row.budget {
                Some(budget) => Entry::Override(Override { model: row.model.clone(), budget: budget.clone() }),
                None => Entry::Model(row.model.clone()),
            };
            grouped.entry(row.platform.clone()).or_default().entry(row.tier.clone()).or_default().push(entry);
        }
        grouped.serialize(serializer)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareRule {
    pub platform: String,
    pub soc: Option<String>,
    pub cpu: Option<String>,
    pub tier: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeviceBudget {
    pub target_fps: Option<f64>,
    pub limits: Vec<MetricLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub special: Option<SpecialBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthWeights>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialBudgets {
    pub gc_alloc_bytes_per_frame: Option<f64>,
    pub jank: Option<JankBudget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JankBudget {
    pub max_frame_percent: f64,
    pub over_target_multiplier: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthWeights {
    pub fps: f64,
    pub modules: f64,
    pub gc_alloc: f64,
    pub jank: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus { Scored, NotEvaluated, InsufficientData }

#[derive(Debug, Serialize)]
pub struct HealthScore {
    pub status: HealthStatus,
    pub score: Option<f64>,
    pub components: Vec<HealthComponent>,
}

#[derive(Debug, Serialize)]
pub struct HealthComponent {
    pub metric: String,
    pub weight: f64,
    pub points: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricLimit {
    pub metric: String,
    #[serde(default = "mean_stat")]
    pub stat: Statistic,
    pub op: LimitOp,
    pub value: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Statistic { Min, Max, Mean, P95 }

fn mean_stat() -> Statistic { Statistic::Mean }

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitOp { Lte, Gte }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleMetric {
    pub id: String,
    pub label: String,
    pub markers: Vec<MarkerRule>,
    /// Opt in to measuring synchronization instead of execution self time.
    #[serde(default)]
    pub wait_only: bool,
    #[serde(default = "mean_stats")]
    pub stats: Vec<Statistic>,
}

fn mean_stats() -> Vec<Statistic> { vec![Statistic::Mean] }

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkerRule {
    pub name: String,
    pub thread: Option<String>,
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuBudgetSummary {
    pub identity: RawDeviceIdentity,
    pub modules: BTreeMap<String, StoredModule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub special: Option<StoredSpecial>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredSpecial {
    gc_mean: Option<f64>,
    jank_percent: Option<f64>,
    jank_cutoff_ms: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawDeviceIdentity {
    pub model: Option<String>,
    pub soc: Option<String>,
    pub cpu: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredModule {
    pub rule_version: String,
    pub values: ModuleStatistics,
    pub complete_frames: usize,
    pub frame_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleStatistics {
    min: Option<f64>,
    max: Option<f64>,
    mean: Option<f64>,
    p95: Option<f64>,
}

impl ModuleStatistics {
    fn from_values(mut values: Vec<f64>) -> Self {
        if values.is_empty() { return Self::default(); }
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        values.sort_by(f64::total_cmp);
        let rank = (values.len() - 1) as f64 * 0.95;
        let rank_lo = rank.floor() as usize;
        let rank_hi = rank.ceil() as usize;
        let p95 = values[rank_lo] + (values[rank_hi] - values[rank_lo]) * rank.fract();
        Self { min: values.first().copied(), max: values.last().copied(), mean: Some(mean), p95: Some(p95) }
    }

    pub fn get(&self, stat: Statistic) -> Option<f64> {
        match stat { Statistic::Min => self.min, Statistic::Max => self.max, Statistic::Mean => self.mean, Statistic::P95 => self.p95 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricStatus { Pass, Fail, NotEvaluated, InsufficientData, Pending }

#[derive(Debug, Clone, Serialize)]
pub struct BudgetMetric {
    pub id: String,
    pub label: String,
    pub unit: &'static str,
    pub stat: Statistic,
    pub value: Option<f64>,
    pub budget: Option<f64>,
    pub op: Option<LimitOp>,
    pub status: MetricStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_frames: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_frames: Option<usize>,
    /// Exploratory statistic over available frames, not eligible for a gate or trend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_value: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceMatch {
    pub platform: String,
    pub device_model: Option<String>,
    pub tier: Option<String>,
    pub match_source: &'static str,
    pub target_fps: Option<f64>,
    pub captured_at_utc: Option<DateTime<Utc>>,
    #[serde(skip)]
    limits: Vec<MetricLimit>,
    #[serde(skip)]
    special: Option<SpecialBudgets>,
    #[serde(skip)]
    health: Option<HealthWeights>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameMetricPoint {
    pub frame_index: u32,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleFrames {
    pub id: String,
    pub values: Vec<FrameMetricPoint>,
}

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct Accounting {
    pub attributed_ms: f64,
    pub wait_ms: f64,
    pub unattributed_ms: f64,
    pub conflict_ms: f64,
}

impl CpuBudgetConfig {
    pub fn load(repo_root: &Path) -> Result<Self> {
        let path = repo_root.join("cpu-budget.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
        };
        Self::from_bytes(&bytes).with_context(|| format!("invalid CPU budget config {}", path.display()))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let config: Self = serde_json::from_slice(bytes)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        for (project, rules) in &self.projects {
            if project.trim().is_empty() { bail!("empty project name"); }
            if rules.metrics.len() > MAX_DEFINITIONS { bail!("{project}: too many metric definitions"); }
            let mut known = BTreeSet::from(["fps", "frame_time", "gc_alloc", "jank", "module_budget"]);
            for module in &rules.metrics {
                if module.id.is_empty() || !known.insert(module.id.as_str()) || module.label.trim().is_empty() ||
                    !module.id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) {
                    bail!("{project}: invalid or duplicate metric ID {}", module.id);
                }
                if module.markers.is_empty() || module.stats.is_empty() || module.markers.iter().any(|r| r.name.trim().is_empty()) {
                    bail!("{project}: {} must specify markers and statistics", module.id);
                }
                if module.wait_only && module.markers.iter().any(|r| r.thread.as_deref().is_none_or(|thread| thread.trim().is_empty())
                    || matches!(r.name.as_str(), "WaitForTargetFPS" | "Idle" | "Sleep" | "Semaphore.WaitForSignal"
                        | "Gfx.WaitForPresentOnGfxThread" | "Gfx.WaitForPresent" | "Gfx.WaitForRenderThread"
                        | "Gfx.WaitForCommands" | "Gfx.WaitForGfxCommandsFromMainThread")) {
                    bail!("{project}: {} requires an explicit thread and synchronization marker, not pacing, present or a generic wait", module.id);
                }
                if module.stats.iter().collect::<BTreeSet<_>>().len() != module.stats.len() {
                    bail!("{project}: {} repeats a statistic", module.id);
                }
            }
            let valid_tier = |t: &str| TIERS.contains(&t);
            if rules.tiers.keys().any(|t| !valid_tier(t))
                || rules.models.iter().any(|m| !valid_tier(&m.tier) || m.model.trim().is_empty() || m.platform.trim().is_empty())
                || rules.hardware.iter().any(|h| !valid_tier(&h.tier)
                    || !matches!((normal_platform(&h.platform).as_str(), h.soc.as_deref(), h.cpu.as_deref()),
                        ("Android", Some(_), None) | ("Windows", None, Some(_))))
                || rules.record_devices.values().any(|m| m.tier.as_deref().is_some_and(|t| !valid_tier(t))) {
                bail!("{project}: invalid tier or hardware matcher");
            }
            if !rules.platforms.is_empty() && (!rules.models.is_empty() || !rules.tiers.is_empty()) {
                bail!("{project}: use platform blocks or legacy project-level models/tiers, not both");
            }
            let mut platform_keys = BTreeSet::new();
            for (platform, tiers) in &rules.platforms {
                let normalized = normal_platform(platform);
                if !matches!(normalized.as_str(), "iOS" | "Android" | "Windows" | "macOS" | "Linux" | "WebGL" | "tvOS" | "visionOS")
                    || !platform_keys.insert(normalized) {
                    bail!("{project}: invalid or duplicate platform block {platform}");
                }
                if tiers.iter().any(|(tier, spec)| !valid_tier(tier)
                    || spec.models.iter().any(|m| m.name().trim().is_empty())) {
                    bail!("{project}: invalid tier or model in platform {platform}");
                }
            }
            let legacy = rules.tiers.values().chain(rules.models.iter().filter_map(|m| m.budget.as_ref()))
                .map(|b| (b.target_fps, b.limits.as_slice(), b.special.as_ref(), b.health.as_ref()));
            let platform_tiers = rules.platforms.values().flat_map(|tiers| tiers.values());
            let tier_budgets = platform_tiers.clone().map(|b| (b.target_fps, b.limits.as_slice(), b.special.as_ref(), b.health.as_ref()));
            let overrides = platform_tiers.flat_map(|t| t.models.iter().filter_map(model_rules::Entry::budget))
                .map(|b| (b.target_fps, b.limits.as_slice(), b.special.as_ref(), b.health.as_ref()));
            for (target_fps, limits, special, health) in legacy.chain(tier_budgets).chain(overrides) {
                if target_fps.is_some_and(|x| !x.is_finite() || x <= 0.0) {
                    bail!("{project}: target_fps must be positive");
                }
                if let Some(spec) = special {
                    if spec.gc_alloc_bytes_per_frame.is_some_and(|v| !v.is_finite() || v < 0.0)
                        || spec.jank.as_ref().is_some_and(|j| !j.max_frame_percent.is_finite()
                            || !(0.0..=100.0).contains(&j.max_frame_percent)
                            || !j.over_target_multiplier.is_finite() || j.over_target_multiplier <= 1.0) {
                        bail!("{project}: invalid special budget");
                    }
                }
                if let Some(w) = health {
                    let weights = [w.fps, w.modules, w.gc_alloc, w.jank];
                    if weights.iter().any(|v| !v.is_finite() || *v < 0.0)
                        || (weights.iter().sum::<f64>() - 100.0).abs() > 1e-8
                        || w.fps <= w.modules.max(w.gc_alloc).max(w.jank) {
                        bail!("{project}: health weights must total 100, with FPS largest");
                    }
                }
                let mut seen = BTreeSet::new();
                for limit in limits {
                    if limit.stat != Statistic::Mean {
                        bail!("{project}: only per-frame mean is budgetable for {}; remove the non-mean limit rather than reusing its threshold", limit.metric);
                    }
                    if matches!(limit.metric.as_str(), "gc_alloc" | "jank" | "module_budget") || !known.contains(limit.metric.as_str()) || !limit.value.is_finite() || limit.value < 0.0
                        || !seen.insert(&limit.metric) {
                        bail!("{project}: invalid or repeated limit for {}", limit.metric);
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn normal_platform(s: &str) -> String {
    match s {
        "IPhonePlayer" | "iOS" | "ios" => "iOS".into(),
        "Android" | "android" => "Android".into(),
        "WindowsPlayer" | "WindowsEditor" | "Windows" | "windows" => "Windows".into(),
        "OSXEditor" | "OSXPlayer" | "macOS" => "macOS".into(),
        _ => s.into(),
    }
}

pub fn resolve_device(project: Option<&ProjectConfig>, platform: &str, artifact: &str, identity: Option<&RawDeviceIdentity>) -> DeviceMatch {
    let platform = normal_platform(platform);
    let record = project.and_then(|p| p.record_devices.get(artifact));
    let raw_model = identity.and_then(|id| id.model.as_deref());
    let model = raw_model.or_else(|| record.and_then(|r| r.model.as_deref()));
    let mut result = DeviceMatch {
        platform: platform.clone(),
        device_model: model.map(str::to_owned),
        tier: None,
        match_source: "unclassified",
        target_fps: None,
        captured_at_utc: record.and_then(|r| r.captured_at_utc),
        limits: vec![],
        special: None,
        health: None,
    };
    let Some(project) = project else { return result; };
    let platform_rules = project.platforms.iter()
        .find(|(name, _)| normal_platform(name) == platform).map(|(_, tiers)| tiers);
    let mut device_override = None;
    if let Some(tier) = record.and_then(|r| r.tier.as_ref()) {
        result.tier = Some(tier.clone());
        result.match_source = "manual_tier";
    } else {
        let mut exact = Vec::new();
        if let Some(name) = model {
            if let Some(tiers) = platform_rules {
                for (tier, spec) in tiers {
                    exact.extend(spec.models.iter().filter(|m| m.name() == name)
                        .map(|m| (tier, m.budget())));
                }
            } else {
                exact.extend(project.models.iter().filter(|m| m.model == name && normal_platform(&m.platform) == platform)
                    .map(|m| (&m.tier, m.budget.as_ref())));
            }
        }
        if exact.len() > 1 { result.match_source = "conflict"; return result; }
        if let Some(&(tier, budget)) = exact.first() {
            result.tier = Some(tier.clone());
            result.match_source = if raw_model.is_some() { "exact_model" } else { "manual_model" };
            device_override = budget;
        } else {
            let soc = identity.and_then(|id| id.soc.as_deref()).or_else(|| record.and_then(|r| r.soc.as_deref()));
            let cpu = identity.and_then(|id| id.cpu.as_deref()).or_else(|| record.and_then(|r| r.cpu.as_deref()));
            let hardware = project.hardware.iter().filter(|r| normal_platform(&r.platform) == platform && (
                platform == "Android" && r.soc.as_deref().is_some_and(|s| Some(s) == soc) ||
                platform == "Windows" && r.cpu.as_deref().is_some_and(|s| Some(s) == cpu)
            )).collect::<Vec<_>>();
            if hardware.len() > 1 { result.match_source = "conflict"; return result; }
            if let Some(rule) = hardware.first() {
                result.tier = Some(rule.tier.clone());
                result.match_source = if platform == "Android" {
                    if identity.and_then(|id| id.soc.as_ref()).is_some() { "soc" } else { "manual_soc" }
                } else if identity.and_then(|id| id.cpu.as_ref()).is_some() { "cpu" } else { "manual_cpu" };
            }
        }
    }
    let tier_budget = result.tier.as_ref().and_then(|tier| {
        if !project.platforms.is_empty() {
            platform_rules?.get(tier).map(|b| (b.target_fps, b.limits.as_slice(), b.special.as_ref(), b.health.as_ref()))
        } else {
            project.tiers.get(tier).map(|b| (b.target_fps, b.limits.as_slice(), b.special.as_ref(), b.health.as_ref()))
        }
    });
    for (target_fps, limits, special, health) in tier_budget.into_iter()
        .chain(device_override.map(|b| (b.target_fps, b.limits.as_slice(), b.special.as_ref(), b.health.as_ref()))) {
        if target_fps.is_some() { result.target_fps = target_fps; }
        if let Some(special) = special {
            let out = result.special.get_or_insert(SpecialBudgets { gc_alloc_bytes_per_frame: None, jank: None });
            if special.gc_alloc_bytes_per_frame.is_some() { out.gc_alloc_bytes_per_frame = special.gc_alloc_bytes_per_frame; }
            if special.jank.is_some() { out.jank.clone_from(&special.jank); }
        }
        if let Some(health) = health { result.health = Some(health.clone()); }
        for l in limits {
            result.limits.retain(|old| old.metric != l.metric || old.stat != l.stat);
            result.limits.push(l.clone());
        }
    }
    result
}

/// Exact frame counter only: an unobserved counter is not evidence of zero allocation.
pub fn measured_gc_mean(session:&CpuProfileSession, frames:&[&ProfilerFrame]) -> Option<f64> {
    let frame_count = frames.len();
    if frame_count==0 || frames.iter().any(|f| f.duration_ns==0) { return None; }
        let mut ids = session.markers.values().filter(|m| m.name == "GC Allocated In Frame").map(|m| m.id);
        ids.next().filter(|_| ids.next().is_none()).and_then(|id| frames.iter().try_fold(0.0, |sum, f| {
            f.counters.get(&id).copied().filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| sum + v).filter(|sum| sum.is_finite())
        })).map(|sum| sum / frame_count as f64)
}

impl DeviceMatch {
    fn jank_cutoff_ms(&self) -> Option<f64> {
        let fps = self.target_fps?;
        self.special.as_ref()?.jank.as_ref().map(|j| 1000.0 / fps * j.over_target_multiplier)
    }

    fn measure_special(&self, session: &CpuProfileSession, frames: &[&ProfilerFrame]) -> StoredSpecial {
        // A capture-wide counter with explicit zero is evidence; absence of an
        // allocation event alone does not certify coverage of that frame.
        let frame_count = frames.len();
        let jank_cutoff_ms = self.jank_cutoff_ms();
        if frame_count == 0 || frames.iter().any(|f| f.duration_ns == 0) {
            return StoredSpecial {jank_cutoff_ms, ..Default::default()};
        }
        let gc_mean = measured_gc_mean(session,frames);
        let jank_percent = jank_cutoff_ms.map(|cutoff|
            100.0 * frames.iter().filter(|f| f.frame_ms() > cutoff).count() as f64 / frame_count as f64);
        StoredSpecial {gc_mean, jank_percent, jank_cutoff_ms}
    }

    pub fn special_metrics(&self, session: &CpuProfileSession, frames: &[&ProfilerFrame]) -> Vec<BudgetMetric> {
        if self.special.is_none() { return vec![]; }
        self.stored_special_metrics(Some(&self.measure_special(session, frames)))
    }

    pub fn stored_special_metrics(&self, stored: Option<&StoredSpecial>) -> Vec<BudgetMetric> {
        let Some(spec) = &self.special else { return vec![]; };
        let mut metrics = Vec::new();
        if spec.gc_alloc_bytes_per_frame.is_some() {
            metrics.push(self.metric("gc_alloc", "GC.Alloc", "B/frame", Statistic::Mean, stored.and_then(|s| s.gc_mean), stored.is_none()));
        }
        if spec.jank.is_some() {
            let cutoff = self.jank_cutoff_ms();
            let compatible = stored.filter(|s| s.jank_cutoff_ms == cutoff);
            metrics.push(self.metric("jank", "Jank", "%", Statistic::Mean,
                compatible.and_then(|s| s.jank_percent), cutoff.is_some() && compatible.is_none()));
        }
        metrics
    }

    pub fn trend_versions(&self, module_version: &str) -> BTreeMap<&'static str, String> {
        let mut versions = BTreeMap::new();
        if let Some(cutoff) = self.jank_cutoff_ms() {
            versions.insert("jank", format!("target-interval-v1:{:x}", cutoff.to_bits()));
        }
        if self.health.is_some() {
            let mut limits: Vec<_> = self.limits.iter().collect();
            limits.sort_by_key(|l| &l.metric);
            let spec = serde_json::to_vec(&(module_version, self.target_fps, &self.special, &self.health, limits))
                .expect("validated CPU score rules serialize");
            versions.insert("health", format!("cpu-health-v1:{}", sha256_hex(&spec)));
        }
        versions
    }

    pub fn score_health(&self, config: Option<&ProjectConfig>, metrics: &[BudgetMetric]) -> HealthScore {
        let Some(w) = &self.health else {
            return HealthScore { status: HealthStatus::NotEvaluated, score: None, components: vec![] };
        };
        // Above the limit, lose the same fraction as the relative overrun.
        // A zero tolerance is binary; division by zero never enters the calculation.
        let quality = |actual: Option<f64>, limit: Option<f64>| -> Option<f64> {
            let (a, b) = (actual?, limit?);
            Some(if a <= b { 1.0 } else if b == 0.0 { 0.0 } else { (2.0 - a / b).max(0.0) })
        };
        let find = |id| metrics.iter().find(|m| m.id == id && m.stat == Statistic::Mean);
        let mut components = Vec::new();
        let mut push = |metric: &str, weight: f64, quality: Option<f64>| {
            if weight > 0.0 {
                components.push(HealthComponent { metric: metric.into(), weight, points: quality.map(|q| q * weight) });
            }
        };
        push("fps", w.fps, quality(find("frame_time").and_then(|m| m.value), self.target_fps.map(|x| 1000.0 / x)));
        if w.modules > 0.0 {
            let modules: Vec<_> = self.limits.iter().filter(|l| matches!(l.op, LimitOp::Lte)
                && config.is_some_and(|c| c.metrics.iter().any(|m| m.id == l.metric && !m.wait_only))).collect();
            let total = modules.iter().map(|l| l.value).sum::<f64>();
            if total <= 0.0 {
                push("module_budget", w.modules, None);
            } else {
                for l in modules {
                    push(&l.metric, w.modules * l.value / total,
                        quality(find(l.metric.as_str()).and_then(|m| m.value), Some(l.value)));
                }
            }
        }
        for (id, weight) in [("gc_alloc", w.gc_alloc), ("jank", w.jank)] {
            push(id, weight, find(id).and_then(|m| quality(m.value, m.budget)));
        }
        let score = components.iter().map(|c| c.points).sum::<Option<f64>>().map(|x| x.clamp(0.0, 100.0));
        HealthScore { status: if score.is_some() { HealthStatus::Scored } else { HealthStatus::InsufficientData }, score, components }
    }

    pub fn metric(&self, id: &str, label: &str, unit: &'static str, stat: Statistic, value: Option<f64>, pending: bool) -> BudgetMetric {
        let limit = if stat == Statistic::Mean {
            self.limits.iter().find(|l| l.metric == id && l.stat == stat).map(|l| (l.op, l.value))
                .or_else(|| match id {
                    "fps" => self.target_fps.map(|v| (LimitOp::Gte, v)),
                    "frame_time" => self.target_fps.map(|v| (LimitOp::Lte, 1000.0 / v)),
                    "gc_alloc" => self.special.as_ref().and_then(|s| s.gc_alloc_bytes_per_frame).map(|v| (LimitOp::Lte, v)),
                    "jank" => self.special.as_ref().and_then(|s| s.jank.as_ref()).map(|j| (LimitOp::Lte, j.max_frame_percent)),
                    _ => None,
                })
        } else {
            None
        };
        let status = match (pending, value, limit) {
            (true, _, _) => MetricStatus::Pending,
            (_, None, _) => MetricStatus::InsufficientData,
            (_, Some(_), None) => MetricStatus::NotEvaluated,
            (_, Some(v), Some((LimitOp::Lte, n))) if v <= n => MetricStatus::Pass,
            (_, Some(v), Some((LimitOp::Gte, n))) if v >= n => MetricStatus::Pass,
            _ => MetricStatus::Fail,
        };
        BudgetMetric { id: id.into(), label: label.into(), unit, stat, value, budget: limit.map(|l| l.1), op: limit.map(|l| l.0), status, covered_frames: None, expected_frames: None, observed_value: None }
    }
}

/// Partitioning of self time depends on every module's membership rules, not just its own.
/// Labels, selected statistics, and thresholds deliberately do not affect this version.
pub fn rule_version(config: Option<&ProjectConfig>) -> String {
    let rules: BTreeMap<_, _> = config.into_iter().flat_map(|p| p.metrics.iter()).map(|m| {
        let normalized: BTreeSet<_> = m.markers.iter().cloned().collect();
        (&m.id, (m.wait_only, normalized))
    }).collect();
    let mut data = ALGORITHM.as_bytes().to_vec();
    data.extend(serde_json::to_vec(&rules).expect("serializing strings is infallible"));
    format!("{ALGORITHM}:{}", sha256_hex(&data))
}

fn thread_matches(scope: Option<&str>, tid: u64, thread: Option<&ProfilerThread>, main: u64) -> bool {
    match scope {
        None => true,
        Some("main") => tid == main,
        Some("render") => tid != main && thread.is_some_and(|t| {
            matches!(t.group.as_str(), "RenderThread" | "Render Thread" | "Graphics" | "GfxDevice")
                || matches!(t.name.as_str(), "UnityGfxDeviceWorker" | "RenderThread" | "Render Thread" | "GfxDeviceWorker")
        }),
        Some(name) => thread.is_some_and(|t| t.full_name() == name || t.name == name),
    }
}

/// Single pass over the selected frames, de-duplicating nested attribution by sample occurrence.
/// Coverage is conservative: missing target lanes and malformed ancestry do not become zero.
pub fn calculate_modules(
    session: &CpuProfileSession,
    frames: &[&ProfilerFrame],
    config: Option<&ProjectConfig>,
    include_series: bool,
) -> (BTreeMap<String, StoredModule>, Vec<ModuleFrames>, Accounting) {
    let Some(config) = config.filter(|p| !p.metrics.is_empty()) else { return (BTreeMap::new(), vec![], Accounting::default()); };
    let modules = &config.metrics;
    let mut rules: HashMap<&str, Vec<(usize, &MarkerRule)>> = HashMap::new();
    for (i, m) in modules.iter().enumerate() {
        for r in &m.markers {
            rules.entry(&r.name).or_default().push((i, r));
        }
    }
    let rule_epoch = rule_version(Some(config));
    let marker_known: BTreeSet<&str> = session.markers.values().map(|m| m.name.as_str()).collect();
    let mut definitions_observed: Vec<bool> = modules.iter().map(|m| {
        !m.wait_only && m.markers.iter().any(|r| marker_known.contains(r.name.as_str()))
    }).collect();
    let mut values = vec![Vec::new(); modules.len()];
    let mut series = if include_series { modules.iter().map(|m| ModuleFrames {id:m.id.clone(),values:Vec::with_capacity(frames.len())}).collect() } else { Vec::<ModuleFrames>::new() };
    let mut accounts = [0u64; 4]; // attributed / wait / unclassified / ambiguous
    let main = session.header.main_thread_id;
    let unscoped = modules.iter().map(|m| m.markers.iter().any(|r| r.thread.is_none())).collect::<Vec<_>>();
    // An unscoped rule considers every lane where it was actually observed
    // in this recording. An unrelated auxiliary stream cannot make that
    // metric incomplete just because it starts mid-sample.
    let mut observed_lanes = vec![BTreeSet::<u64>::new(); modules.len()];
    if unscoped.iter().any(|x| *x) || modules.iter().any(|m| m.wait_only) {
        for frame in &session.frames {
            for (&tid, lane) in &frame.threads {
                for sample in &lane.samples {
                    let Some(marker) = session.markers.get(&sample.marker_id) else { continue; };
                    let parent = sample.parent_marker_id.and_then(|id| session.markers.get(&id)).map(|m| m.name.as_str());
                    for &(i, rule) in rules.get(marker.name.as_str()).into_iter().flatten() {
                        if rule.parent.as_deref().is_none_or(|p| Some(p) == parent) {
                            if rule.thread.is_none() { observed_lanes[i].insert(tid); }
                            if modules[i].wait_only && thread_matches(rule.thread.as_deref(), tid, session.threads.get(&tid), main) {
                                definitions_observed[i] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    let relevant = |i: usize, tid: u64, th: Option<&ProfilerThread>| {
        observed_lanes[i].contains(&tid) || modules[i].markers.iter().any(|r| {
            r.thread.is_some() && thread_matches(r.thread.as_deref(), tid, th, main)
        })
    };

    for frame in frames {
        let mut sums = vec![0u64; modules.len()];
        let covered = modules.iter().enumerate().map(|(i,m)| {
            let lane_available = |tid: &u64| frame.threads.get(tid).is_some_and(|l| !l.samples.is_empty());
            // Each explicit scope must be represented, along with the measured
            // lanes for unscoped rules. Unknown coverage cannot become zero.
            (!unscoped[i] || !observed_lanes[i].is_empty())
                && observed_lanes[i].iter().all(lane_available)
                && m.markers.iter().filter(|r| r.thread.is_some()).all(|rule| {
                    frame.threads.iter().any(|(&tid, lane)| !lane.samples.is_empty()
                        && thread_matches(rule.thread.as_deref(), tid, session.threads.get(&tid), main))
                })
        }).collect::<Vec<_>>();
        let mut ambiguous = vec![false; modules.len()];
        for (&tid, lane) in &frame.threads {
            if lane.samples.is_empty() { continue; }
            let th = session.threads.get(&tid);
            // Same-start siblings/children: shallow samples are visited first. Actual
            // parent ID + nesting/time protect against a prior sibling at the same depth.
            let mut samples: Vec<_> = lane.samples.iter().collect();
            // An instantaneous sibling at the same tick cannot contain the next span.
            samples.sort_by_key(|s| (s.start_ns, s.depth, s.duration_ns != 0));
            #[derive(Clone, Copy)]
            enum Owner { Module(usize), BudgetedWait(usize), None, Conflict, Wait, Pacing, Overhead }
            let mut stack = Vec::<(_, Owner)>::new();
            for sample in samples {
                while stack.last().is_some_and(|(p, _): &(&super::profiler::CompletedSample, Owner)| p.depth >= sample.depth) {
                    stack.pop();
                }
                let marker = session.markers.get(&sample.marker_id);
                let parent_name = sample.parent_marker_id.and_then(|id| session.markers.get(&id)).map(|m| m.name.as_str());
                let valid_parent = stack.last().is_some_and(|(p, _): &(&super::profiler::CompletedSample, Owner)| {
                    p.depth.checked_add(1) == Some(sample.depth) && Some(p.marker_id) == sample.parent_marker_id
                        && p.start_ns.saturating_add(p.duration_ns) >= sample.start_ns.saturating_add(sample.duration_ns)
                });
                let inherited = if sample.depth > 0 && valid_parent { stack.last().map(|(_, o)| *o).unwrap_or(Owner::None) } else { Owner::None };
                if (sample.depth > 0 && !valid_parent) || marker.is_none() {
                    for (i, incomplete) in ambiguous.iter_mut().enumerate() {
                        if relevant(i, tid, th) { *incomplete = true; }
                    }
                    // Reset incomplete ancestry so subsequent correctly nested slices can
                    // still supply evidence, but cannot turn this frame into a clean total.
                    stack.clear();
                }
                let matches: BTreeSet<_> = marker.and_then(|m| rules.get(m.name.as_str())).into_iter().flatten()
                    .filter(|(_, r)| thread_matches(r.thread.as_deref(), tid, th, main) && r.parent.as_deref().is_none_or(|p| Some(p) == parent_name))
                    .map(|(i, _)| *i).collect();
                let waits: Vec<_> = matches.iter().copied().filter(|&i| modules[i].wait_only).collect();
                let owner = if matches!(inherited, Owner::Overhead)
                    || marker.is_some_and(|m| is_profiler_overhead_name(&m.name)) { Owner::Overhead }
                    else if matches!(inherited, Owner::Pacing)
                        || marker.is_some_and(|m| matches!(m.name.as_str(), "WaitForTargetFPS" | "Idle" | "Sleep")) { Owner::Pacing }
                    else if !waits.is_empty() && matches.len() > 1 {
                        for &i in &matches { ambiguous[i] = true; }
                        if let Owner::BudgetedWait(i) = inherited { ambiguous[i] = true; }
                        Owner::Conflict
                    } else if let Some(&i) = waits.first() { Owner::BudgetedWait(i) }
                    else if marker.is_some_and(|m| matches!(m.name.as_str(), "Semaphore.WaitForSignal" | "WaitForCompleted"))
                        && matches!(inherited, Owner::BudgetedWait(_)) {
                        // Generic blocking children are attributable only on a
                        // contiguous, identified wait branch, never standalone.
                        inherited
                    }
                    else if is_marker_wait(marker, &session.categories) { Owner::Wait }
                    else if matches.len() > 1 {
                        for &i in &matches { ambiguous[i] = true; }
                        if let Owner::Module(i) = inherited { ambiguous[i] = true; }
                        Owner::Conflict
                    } else if let Some(i) = matches.first() {
                        Owner::Module(*i)
                    } else if matches!(inherited, Owner::BudgetedWait(_)) {
                        // A job executed inline while completing a fence is work,
                        // not wait. Only an explicit module can claim it.
                        Owner::None
                    } else { inherited };
                stack.push((sample, owner));
                let weight = sample.self_ns();
                match owner {
                    Owner::Module(i) => { sums[i] = sums[i].saturating_add(weight); accounts[0] = accounts[0].saturating_add(weight); }
                    Owner::BudgetedWait(i) => {
                        sums[i] = sums[i].saturating_add(weight);
                        accounts[1] = accounts[1].saturating_add(weight);
                    }
                    Owner::Wait | Owner::Pacing => accounts[1] = accounts[1].saturating_add(weight),
                    Owner::None => accounts[2] = accounts[2].saturating_add(weight),
                    Owner::Conflict => accounts[3] = accounts[3].saturating_add(weight),
                    Owner::Overhead => {}
                }
            }
        }
        for i in 0..modules.len() {
            let point = (definitions_observed[i] && covered[i] && !ambiguous[i]).then_some(sums[i] as f64 / 1e6);
            if let Some(v) = point { values[i].push(v); }
            if include_series { series[i].values.push(FrameMetricPoint {frame_index: frame.frame_index,value:point}); }
        }
    }

    let summaries = modules.iter().zip(values).map(|(m, v)| (m.id.clone(), StoredModule {
        rule_version: rule_epoch.clone(), complete_frames: v.len(), frame_count: frames.len(), values: ModuleStatistics::from_values(v)
    })).collect();
    let accounting = Accounting { attributed_ms: accounts[0] as f64 / 1e6, wait_ms: accounts[1] as f64 / 1e6,
        unattributed_ms: accounts[2] as f64 / 1e6, conflict_ms: accounts[3] as f64 / 1e6 };
    (summaries, series, accounting)
}

pub fn render_module_metrics(project: Option<&ProjectConfig>, device: &DeviceMatch, records: Option<&BTreeMap<String, StoredModule>>) -> Vec<BudgetMetric> {
    let Some(project) = project else { return vec![]; };
    let epoch = rule_version(Some(project));
    project.metrics.iter().flat_map(|m| {
        let stored = records.and_then(|r| r.get(&m.id)).filter(|s| s.rule_version == epoch);
        let stats = std::iter::once(Statistic::Mean)
            .chain(m.stats.iter().copied().filter(|&stat| stat != Statistic::Mean));
        stats.map(move |stat| {
            let value = stored.filter(|s| s.complete_frames == s.frame_count).and_then(|s| s.values.get(stat));
            let mut metric = device.metric(&m.id, &m.label, "ms", stat, value, stored.is_none());
            if let Some(s) = stored {
                metric.covered_frames = Some(s.complete_frames);
                metric.expected_frames = Some(s.frame_count);
                if value.is_none() {
                    metric.observed_value = s.values.get(stat);
                }
            }
            metric
        })
    }).collect()
}

/// In verified iOS Player captures, Unity's Profiler.SessionMetadata record
/// has (Id: blob UUID, Tag: int, Data: blob); platform metadata UUID tag 15
/// carries the device model. Only the typed record is read, not arbitrary text.
pub fn raw_device_identity(session: &CpuProfileSession) -> RawDeviceIdentity {
    use super::profiler::{SampleMetadataPhase, SampleMetadataValue};
    const PLAYER_INFO: [u8; 16] = [0xf2,0x22,0x71,0xf2,0x13,0x56,0xb7,0x4f,0xb1,0x38,0xb5,0x36,0x27,0x6a,0x22,0xd1];
    let mut result = RawDeviceIdentity::default();
    if session.header.platform_id != 8 { return result; }
    let marker_ids: BTreeSet<_> = session.markers.iter().filter(|(_, marker)| {
        marker.name == "Profiler.SessionMetadata" && marker.metadata_descs.len() == 3
            && marker.metadata_descs.iter().map(|m| m.name.as_str()).eq(["Id", "Tag", "Data"])
    }).map(|(&id, _)| id).collect();
    for sample in session.frames.iter().flat_map(|f| f.threads.values()).flat_map(|lane| &lane.samples) {
        if !marker_ids.contains(&sample.marker_id) { continue; }
        let get = |slot, tag| sample.metadata.iter().find(|m| m.slot == slot && m.tag == tag && m.phase == SampleMetadataPhase::Begin).map(|m| &m.value);
        if !matches!(get(0,11), Some(SampleMetadataValue::Bytes(id)) if id.as_slice() == PLAYER_INFO)
            || !matches!(get(1, 2), Some(SampleMetadataValue::Int64(15))) { continue; }
        let Some(SampleMetadataValue::Bytes(data)) = get(2,11) else { continue; };
        let Ok(model) = std::str::from_utf8(data) else { continue; };
        if !valid_ios_model(model) { continue; }
        match result.model.as_deref() {
            Some(prior) if prior != model => return RawDeviceIdentity::default(),
            Some(_) => {},
            None => result.model = Some(model.to_owned()),
        }
    }
    result
}

fn valid_ios_model(model: &str) -> bool {
    let no_prefix = ["iPhone", "iPad", "iPod"].into_iter().find_map(|s| model.strip_prefix(s));
    no_prefix.and_then(|s| s.split_once(',')).is_some_and(|(a,b)| {
        !a.is_empty() && !b.is_empty() && a.len() <= 3 && b.len() <= 3
            && a.bytes().all(|x| x.is_ascii_digit()) && b.bytes().all(|x| x.is_ascii_digit())
    })
}

impl CpuBudgetSummary {
    pub fn from_session(session: &CpuProfileSession, project: Option<&ProjectConfig>, artifact_id: &str) -> Self {
        let frames = session.frames.iter().collect::<Vec<_>>();
        let (modules, _, _) = calculate_modules(session, &frames, project, false);
        let identity = raw_device_identity(session);
        let device = resolve_device(project, &session.header.platform_name, artifact_id, Some(&identity));
        let special = Some(device.measure_special(session, &frames));
        Self { identity, modules, special }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::profiler::{CompletedSample, MarkerMetadataDesc, Pd3uStreamHeader, ProfilerMarker,
        SampleMetadataEntry, SampleMetadataPhase, SampleMetadataValue, ThreadFrameSlice};

    fn config(text: &str) -> CpuBudgetConfig {
        CpuBudgetConfig::from_bytes(text.as_bytes()).unwrap()
    }

    fn base_config() -> CpuBudgetConfig {
        config(r#"{"projects":{"Game":{
            "models":[{"platform":"iOS","model":"iPhone10,3","tier":"low","budget":{"target_fps":30}},
                {"platform":"Android","model":"X","tier":"high"}],
            "hardware":[{"platform":"Android","soc":"chip","tier":"medium"},{"platform":"Windows","cpu":"desktop","tier":"high"}],
            "record_devices":{"manual":{"model":"X","soc":"chip"},"soc":{"soc":"chip"},"win":{"cpu":"desktop"},"override":{"tier":"extreme"}},
            "tiers":{"low":{"target_fps":60,"limits":[{"metric":"frame_time","op":"lte","value":34}]}},
            "metrics":[{"id":"a","label":"Module A","markers":[{"name":"A","thread":"main"}]},
                {"id":"b","label":"Module B","markers":[{"name":"B","thread":"main"}]}]
        }}}"#)
    }

    fn sample(marker_id: u32, parent_marker_id: Option<u32>, depth: u16, start_ms: u64, total_ms: u64, child_ms: u64) -> CompletedSample {
        CompletedSample {marker_id, parent_marker_id, depth, start_ns:start_ms*1_000_000,duration_ns:total_ms*1_000_000,
            children_ns:child_ms*1_000_000, instance_id:None, gc_alloc_bytes:0, metadata:vec![] }
    }

    fn frame(index: u32, samples: Vec<CompletedSample>) -> ProfilerFrame {
        let threads = if samples.is_empty() { BTreeMap::new() } else {
            BTreeMap::from([(1,ThreadFrameSlice {thread_id:1,samples,..Default::default()})])
        };
        ProfilerFrame {
            frame_index:index, session_start_ns:Some(0),session_end_ns:Some(16_000_000), duration_ns:16_000_000,
            main_thread_busy_ns:0,main_thread_wait_ns:0,render_thread_busy_ns:0,worker_threads_busy_ns:0,
            gc_alloc_bytes:0,gc_alloc_count:0, threads, counters:HashMap::new()
        }
    }

    fn session(frames: Vec<ProfilerFrame>) -> CpuProfileSession {
        CpuProfileSession {
            source_name:"synthetic".into(), raw_byte_len:0, header:Pd3uStreamHeader {
                is_little_endian:true,platform_id:8,platform_name:"IPhonePlayer".into(),data_version:0x2026_0108,
                tick_numer:1,tick_denom:1,main_thread_id:1,unity_version:None,
            },
            categories:HashMap::new(), markers:[(1,"A"),(2,"B"),(3,"Unassigned"),(4,"WaitForTargetFPS")]
                .into_iter().map(|(id,name)|(id,ProfilerMarker {id,name:name.into(),flags:0,category_id:0,metadata_descs:vec![]})).collect(),
            threads:BTreeMap::new(),native_types:HashMap::new(),unity_objects:HashMap::new(),frames,total_blocks:0,
        }
    }

    #[test]
    fn health_is_weighted_by_budget_and_strict_about_gc_coverage() {
        let c = config(r#"{"projects":{"Game":{"iOS":{"low":{
            "models":["iPhone10,3"],"target_fps":60,
            "health":{"fps":60,"modules":25,"gc_alloc":5,"jank":10},
            "special":{"gc_alloc_bytes_per_frame":200,"jank":{"max_frame_percent":25,"over_target_multiplier":1.5}},
            "limits":[{"metric":"a","op":"lte","value":1},{"metric":"b","op":"lte","value":4},
                {"metric":"wait","op":"lte","value":5}]
        }},"metrics":[{"id":"a","label":"A","markers":[{"name":"A"}]},
            {"id":"b","label":"B","markers":[{"name":"B"}]},
            {"id":"wait","label":"Wait","wait_only":true,"markers":[{"name":"Sync","thread":"main"}]}]}}}"#);
        let project = c.projects.get("Game");
        let device = resolve_device(project, "iOS", "id", Some(&RawDeviceIdentity {
            model: Some("iPhone10,3".into()), ..Default::default()
        }));
        let mut s = session((0..4).map(|i| frame(i, vec![])).collect());
        s.markers.insert(9, ProfilerMarker { id:9, name:"GC Allocated In Frame".into(), flags:0, category_id:0, metadata_descs:vec![] });
        for f in &mut s.frames { f.counters.insert(9, 0.0); }
        s.frames[2].duration_ns = 26_000_000;
        s.frames[2].counters.insert(9, 800.0);
        let mut data = vec![
            device.metric("frame_time", "Frame", "ms", Statistic::Mean, Some(20.0), false),
            device.metric("a", "A", "ms", Statistic::Mean, Some(1.5), false),
            device.metric("b", "B", "ms", Statistic::Mean, Some(0.0), false),
        ];
        let special = device.special_metrics(&s, &s.frames.iter().collect::<Vec<_>>());
        assert_eq!((special[0].value, special[1].value), (Some(200.0), Some(25.0)));
        data.extend(special);
        let score = device.score_health(project, &data);
        assert!((score.score.unwrap() - 85.5).abs() < 1e-8);
        assert_eq!(score.components.iter().map(|c| (c.metric.as_str(), c.weight)).collect::<Vec<_>>(),
            vec![("fps", 60.0), ("a", 5.0), ("b", 20.0), ("gc_alloc", 5.0), ("jank", 10.0)]);
        s.frames[0].counters.clear();
        data.truncate(3);
        data.extend(device.special_metrics(&s, &s.frames.iter().collect::<Vec<_>>()));
        let observations = device.measure_special(&s, &s.frames.iter().collect::<Vec<_>>());
        let serialized = serde_json::to_vec(&observations).unwrap();
        let restored: StoredSpecial = serde_json::from_slice(&serialized).unwrap();
        let historical = device.stored_special_metrics(Some(&restored));
        assert_eq!((historical[0].value,historical[1].value),(None,Some(25.0)));
        let mut changed = device.clone();
        changed.target_fps = Some(30.0);
        let mismatched = changed.stored_special_metrics(Some(&restored));
        assert_eq!(mismatched[1].status, MetricStatus::Pending);
        assert_ne!(changed.trend_versions("markers"), device.trend_versions("markers"));
        assert_eq!(data[3].value, None);
        assert_eq!(device.score_health(project, &data).score, None);
        assert_eq!(device.special_metrics(&s, &[&s.frames[1]])[0].value, Some(0.0));
        assert_eq!(resolve_device(project, "iOS", "id", None).score_health(project, &data).score, None);
    }

    #[test]
    fn nested_a_b_a_and_sibling_b_conserve_self_time() {
        let s = session(vec![frame(7, vec![
            sample(1,Some(2),2,2,2,0), sample(2,Some(1),1,1,6,2), sample(1,None,0,0,10,6),
            sample(2,None,0,10,3,0), sample(4,None,0,13,2,0), sample(3,None,0,15,1,0),
        ])]);
        let c = base_config();
        let (m, _, totals) = calculate_modules(&s, &[&s.frames[0]], c.projects.get("Game"), false);
        assert_eq!(m["a"].values.get(Statistic::Mean), Some(6.0));
        assert_eq!(m["b"].values.get(Statistic::Mean), Some(7.0));
        assert_eq!((totals.attributed_ms,totals.wait_ms,totals.unattributed_ms,totals.conflict_ms),(13.0,2.0,1.0,0.0));
    }

    #[test]
    fn wait_budgets_exclude_pacing_and_inline_work_and_require_observation() {
        let mut s = session(vec![frame(1, vec![
            sample(1,None,0,0,16,12),
            sample(5,Some(1),1,1,6,4), sample(6,Some(5),2,2,2,0), sample(3,Some(5),2,4,2,0),
            sample(7,Some(1),1,7,3,1), sample(6,Some(7),2,8,1,0),
            sample(4,Some(1),1,10,3,0),
        ]),frame(2,vec![sample(1,None,0,0,16,0)])]);
        for (id,name) in [(5,"WaitForJobGroupID"),(6,"Semaphore.WaitForSignal"),(7,"GPU.ExplicitWait"),(8,"GPU.Unobserved")] {
            s.markers.insert(id,ProfilerMarker {id,name:name.into(),flags:0,category_id:0,metadata_descs:vec![]});
        }
        let c = config(r#"{"projects":{"Game":{"metrics":[
            {"id":"exec","label":"Execution","markers":[{"name":"A","thread":"main"}]},
            {"id":"jobs","label":"Job Wait","wait_only":true,"markers":[{"name":"WaitForJobGroupID","thread":"main"}]},
            {"id":"gpu","label":"GPU Wait","wait_only":true,"markers":[{"name":"GPU.ExplicitWait","thread":"main"}]},
            {"id":"unknown","label":"Unobserved GPU wait","wait_only":true,"markers":[{"name":"GPU.Unobserved","thread":"main"}]}
        ]}}}"#);
        let (m, series, acc) = calculate_modules(&s,&s.frames.iter().collect::<Vec<_>>(),c.projects.get("Game"),true);
        assert_eq!(series[1].values[0].value,Some(4.0));
        assert_eq!(series[1].values[1].value,Some(0.0));
        assert_eq!(m["jobs"].values.get(Statistic::Mean),Some(2.0));
        assert_eq!(m["gpu"].values.get(Statistic::Mean),Some(1.5));
        assert_eq!(m["unknown"].complete_frames,0);
        assert_eq!((acc.attributed_ms,acc.wait_ms,acc.unattributed_ms),(20.0,10.0,2.0));
    }

    #[test]
    fn inline_work_without_wait_budget_and_simultaneous_siblings() {
        let mut s = session(vec![frame(1,vec![
            sample(1,None,0,0,16,6), sample(5,Some(1),1,1,6,2),
            sample(4,Some(1),1,1,0,0), sample(2,Some(5),2,2,2,0)
        ])]);
        s.markers.insert(5,ProfilerMarker{id:5,name:"WaitForJobGroupID".into(),flags:0,category_id:0,metadata_descs:vec![]});
        let c = config(r#"{"projects":{"Game":{"metrics":[{"id":"job","label":"Job","markers":[{"name":"B","thread":"main"}]}]}}}"#);
        let (_, series, _) = calculate_modules(&s,&s.frames.iter().collect::<Vec<_>>(),c.projects.get("Game"),true);
        assert_eq!(series[0].values[0].value,Some(2.0));
    }

    #[test]
    fn execution_and_wait_budgets_follow_the_configured_thread() {
        let mut f = frame(1, vec![sample(1,None,0,0,2,0),sample(5,None,0,2,3,0)]);
        for (tid, work, wait) in [(2,4,5),(3,6,7)] {
            f.threads.insert(tid,ThreadFrameSlice {thread_id:tid,
                samples:vec![sample(1,None,0,0,work,0),sample(5,None,0,work,wait,0)], ..Default::default()});
        }
        let mut s = session(vec![f]);
        s.markers.insert(5,ProfilerMarker {id:5,name:"WaitForJobGroupID".into(),flags:0,category_id:0,metadata_descs:vec![]});
        for (tid,name,group) in [(2,"Render Thread",""),(3,"Worker 0","Job")] {
            s.threads.insert(tid,ProfilerThread {thread_id:tid,os_thread_id:tid,index:tid as u32,name:name.into(),group:group.into()});
        }
        let c = config(r#"{"projects":{"Game":{"metrics":[
            {"id":"main_execution","label":"Main execution","markers":[{"name":"A","thread":"main"}]},
            {"id":"render_execution","label":"Render execution","markers":[{"name":"A","thread":"render"}]},
            {"id":"worker_execution","label":"Worker execution","markers":[{"name":"A","thread":"Job.Worker 0"}]},
            {"id":"main_wait","label":"Main wait","wait_only":true,"markers":[{"name":"WaitForJobGroupID","thread":"main"}]},
            {"id":"render_wait","label":"Render wait","wait_only":true,"markers":[{"name":"WaitForJobGroupID","thread":"render"}]},
            {"id":"worker_wait","label":"Worker wait","wait_only":true,"markers":[{"name":"WaitForJobGroupID","thread":"Job.Worker 0"}]}
        ]}}}"#);
        let p = c.projects.get("Game");
        let (m, _, totals) = calculate_modules(&s,&[&s.frames[0]],p,false);
        for (id,expected) in [("main_execution",2.0),("render_execution",4.0),("worker_execution",6.0),
            ("main_wait",3.0),("render_wait",5.0),("worker_wait",7.0)] {
            assert_eq!(m[id].values.get(Statistic::Mean),Some(expected),"{id}");
        }
        assert_eq!((totals.attributed_ms,totals.wait_ms,totals.conflict_ms),(12.0,15.0,0.0));
        s.frames[0].threads.remove(&2);
        let (m, _, _) = calculate_modules(&s,&[&s.frames[0]],p,false);
        assert_eq!(m["render_wait"].complete_frames,0);
        assert_eq!(m["main_wait"].values.get(Statistic::Mean),Some(3.0));
    }

    #[test]
    fn ambiguous_present_is_not_configurable_as_a_wait_root() {
        let json = br#"{"projects":{"Game":{"metrics":[{"id":"gpu","label":"GPU","wait_only":true,
          "markers":[{"name":"Gfx.WaitForPresentOnGfxThread","thread":"main"}]}]}}}"#;
        assert!(CpuBudgetConfig::from_bytes(json).is_err());
    }

    #[test]
    fn absence_is_zero_only_in_covered_frame() {
        let s = session(vec![frame(1,vec![sample(1,None,0,0,2,0)]),frame(3,vec![])]);
        let c = base_config();
        let p = c.projects.get("Game");
        let (m, series, _) = calculate_modules(&s, &s.frames.iter().collect::<Vec<_>>(), p, true);
        assert_eq!(series[1].values[0].value,Some(0.0));
        assert_eq!(series[1].values[1].value,None);
        assert_eq!(m["b"].complete_frames,1);
        let device = resolve_device(p,"iOS","none",None);
        assert!(render_module_metrics(p,&device,Some(&m)).iter().all(|m| m.status==MetricStatus::InsufficientData && m.value.is_none()));
    }

    #[test]
    fn unscoped_marker_ignores_unrelated_incomplete_lane() {
        let mut s = session(vec![frame(1, vec![sample(1, None, 0, 0, 2, 0)])]);
        s.frames[0].threads.insert(17, ThreadFrameSlice {
            thread_id: 17, samples: vec![sample(3,Some(3),1,0,1,0)], ..Default::default()
        });
        let mut c = base_config();
        let p = c.projects.get_mut("Game").unwrap();
        p.metrics[0].markers[0].thread = None;
        let (m, _, _) = calculate_modules(&s,&[&s.frames[0]],Some(p),false);
        assert_eq!(m["a"].complete_frames, 1);
        assert_eq!(m["a"].values.get(Statistic::Mean), Some(2.0));
    }

    #[test]
    fn conflict_is_not_a_budget_pass_and_canonical_reordering_is_stable() {
        let mut c = base_config();
        let p = c.projects.get_mut("Game").unwrap();
        let v = rule_version(Some(p));
        p.metrics.reverse();
        p.metrics[0].label="new name".into();
        assert_eq!(v,rule_version(Some(p)));
        p.metrics[0].markers.push(MarkerRule {name:"A".into(),thread:Some("main".into()),parent:None});
        assert_ne!(v,rule_version(Some(p)));
        let s = session(vec![frame(1,vec![sample(1,None,0,0,2,0)])]);
        let (m,_,acc) = calculate_modules(&s,&[&s.frames[0]],Some(p),false);
        assert_eq!(acc.conflict_ms,2.0);
        assert_eq!(m["a"].complete_frames,0);
        assert_eq!(m["b"].complete_frames,0);
    }

    #[test]
    fn device_precedence_and_limit_direction() {
        let mut c = base_config();
        let p = c.projects.get_mut("Game").unwrap();
        let raw = RawDeviceIdentity {model:Some("iPhone10,3".into()),..Default::default()};
        let d = resolve_device(Some(p),"IPhonePlayer","none",Some(&raw));
        assert_eq!((d.tier.as_deref(),d.match_source,d.target_fps),(Some("low"),"exact_model",Some(30.0)));
        assert_eq!(d.metric("fps","FPS","fps",Statistic::Mean,Some(30.0),false).status, MetricStatus::Pass);
        assert_eq!(d.metric("frame_time","Frame Time","ms",Statistic::Mean,Some(35.0),false).status, MetricStatus::Fail);
        let p95 = d.metric("frame_time","Frame Time","ms",Statistic::P95,Some(100.0),false);
        assert_eq!(p95.status, MetricStatus::NotEvaluated);
        assert_eq!(p95.budget, None);
        assert_eq!(resolve_device(Some(p),"Android","manual",None).tier.as_deref(),Some("high"));
        assert_eq!(resolve_device(Some(p),"Android","soc",None).tier.as_deref(),Some("medium"));
        assert_eq!(resolve_device(Some(p),"WindowsPlayer","win",None).tier.as_deref(),Some("high"));
        assert_eq!(resolve_device(Some(p),"Android","win",None).tier,None);
        assert_eq!(resolve_device(Some(p),"WindowsPlayer","override",None).match_source,"manual_tier");
        let duplicate = p.models[0].clone();
        p.models.push(duplicate);
        assert_eq!(resolve_device(Some(p),"iOS","none",Some(&raw)).match_source,"conflict");
    }

    #[test]
    fn grouped_model_lists_preserve_legacy_matching_and_overrides() {
        let flat = base_config();
        let normalized = serde_json::to_value(&flat).unwrap();
        assert_eq!(normalized["projects"]["Game"]["models"]["Android"]["high"][0], "X");
        assert_eq!(normalized["projects"]["Game"]["models"]["iOS"]["low"][0]["model"], "iPhone10,3");
        let grouped = CpuBudgetConfig::from_bytes(&serde_json::to_vec(&normalized).unwrap()).unwrap();
        let raw = RawDeviceIdentity { model: Some("iPhone10,3".into()), ..Default::default() };
        for config in [&flat, &grouped] {
            let p = config.projects.get("Game");
            let d = resolve_device(p, "IPhonePlayer", "none", Some(&raw));
            assert_eq!((d.tier.as_deref(), d.target_fps), (Some("low"), Some(30.0)));
            assert_eq!(resolve_device(p, "Android", "manual", None).tier.as_deref(), Some("high"));
            assert!(resolve_device(p, "Android", "unmatched", Some(&raw)).tier.is_none());
        }
        assert_eq!(rule_version(flat.projects.get("Game")), rule_version(grouped.projects.get("Game")));
    }

    #[test]
    fn platform_blocks_keep_same_tier_budgets_independent() {
        let c = config(r#"{"projects":{"Game":{
            "iOS":{"low":{"models":["Phone",{"model":"FastPhone","budget":{"target_fps":60}}],
                "target_fps":30,"limits":[{"metric":"frame_time","op":"lte","value":32}]}},
            "Android":{"low":{"models":["Phone"],"target_fps":45}},
            "hardware":[{"platform":"Android","soc":"chip","tier":"low"}],
            "record_devices":{"manual":{"tier":"low"}}
        }}}"#);
        let p = c.projects.get("Game");
        let phone = |name: &str| RawDeviceIdentity { model: Some(name.into()), ..Default::default() };
        assert_eq!(resolve_device(p,"IPhonePlayer","capture",Some(&phone("Phone"))).target_fps,Some(30.0));
        assert_eq!(resolve_device(p,"Android","capture",Some(&phone("Phone"))).target_fps,Some(45.0));
        let fast = resolve_device(p,"iOS","capture",Some(&phone("FastPhone")));
        assert_eq!(fast.target_fps,Some(60.0));
        assert_eq!(fast.metric("frame_time","Frame","ms",Statistic::Mean,Some(30.0),false).budget,Some(32.0));
        assert_eq!(resolve_device(p,"Windows","manual",None).target_fps,None);
        let android_hardware = RawDeviceIdentity { soc: Some("chip".into()), ..Default::default() };
        assert_eq!(resolve_device(p,"Android","capture",Some(&android_hardware)).target_fps,Some(45.0));
        let serialized = serde_json::to_value(&c).unwrap();
        let project = &serialized["projects"]["Game"];
        assert_eq!(project["iOS"]["low"]["models"][0],"Phone");
        assert!(project.get("models").is_none() && project.get("tiers").is_none());
        let bytes = serde_json::to_vec(&c).unwrap();
        assert!(CpuBudgetConfig::from_bytes(&bytes).is_ok());
    }

    #[test]
    fn platform_blocks_reject_alias_duplicates_typos_and_mixed_styles() {
        for json in [
            r#"{"projects":{"Game":{"iOS":{},"ios":{}}}}"#,
            r#"{"projects":{"Game":{"typo":{}}}}"#,
            r#"{"projects":{"Game":{"iOS":{"low":{"model":[]}}}}}"#,
            r#"{"projects":{"Game":{"iOS":{},"tiers":{"low":{"target_fps":30}}}}}"#,
        ] {
            assert!(CpuBudgetConfig::from_bytes(json.as_bytes()).is_err(),"{json}");
        }
    }

    #[test]
    fn grouped_models_reject_invalid_tiers_and_preserve_duplicate_conflicts() {
        assert!(CpuBudgetConfig::from_bytes(br#"{"projects":{"Game":{"models":{"iOS":{"invalid":[]}}}}}"#).is_err());
        let config = config(r#"{"projects":{"Game":{"models":{"iOS":{"low":["Phone"],"high":["Phone"]}}}}}"#);
        let raw = RawDeviceIdentity { model: Some("Phone".into()), ..Default::default() };
        assert_eq!(resolve_device(config.projects.get("Game"), "iOS", "none", Some(&raw)).match_source, "conflict");
    }

    #[test]
    fn non_mean_limits_are_rejected_instead_of_converting_their_thresholds() {
        for stat in ["min", "max", "p95", "median"] {
            let rules = serde_json::json!({"projects":{"Game":{"tiers":{"low":{
                "limits":[{"metric":"frame_time","stat":stat,"op":"lte","value":34}]
            }}}}});
            assert!(CpuBudgetConfig::from_bytes(rules.to_string().as_bytes()).is_err(), "{stat}");
        }
    }

    #[test]
    fn target_fps_supplies_one_average_frame_time_threshold() {
        let c = config(r#"{"projects":{"Game":{"models":[{"platform":"iOS","model":"Phone","tier":"low"}],
            "tiers":{"low":{"target_fps":30}}}}}"#);
        let d = resolve_device(c.projects.get("Game"), "iOS", "none",
            Some(&RawDeviceIdentity { model: Some("Phone".into()), ..Default::default() }));
        let mean = d.metric("frame_time", "Frame Time", "ms", Statistic::Mean, Some(33.26), false);
        assert_eq!(mean.budget, Some(1000.0/30.0));
        assert_eq!(mean.status, MetricStatus::Pass);
        for stat in [Statistic::P95, Statistic::Min, Statistic::Max] {
            let observed = d.metric("frame_time", "Frame Time", "ms", stat, Some(1000.0), false);
            assert_eq!(observed.value, Some(1000.0));
            assert_eq!(observed.budget, None);
            assert_eq!(observed.status, MetricStatus::NotEvaluated);
        }
    }

    #[test]
    fn verifies_player_identity_schema_not_free_text_and_rejects_conflict() {
        fn metadata(slot: usize, tag: u8, value: SampleMetadataValue) -> SampleMetadataEntry {
            SampleMetadataEntry {slot,tag,phase:SampleMetadataPhase::Begin,value}
        }
        let packet = |model: &str| {
            let mut x=sample(9,None,0,0,0,0);
            x.metadata=vec![
                metadata(0,11,SampleMetadataValue::Bytes(vec![0xf2,0x22,0x71,0xf2,0x13,0x56,0xb7,0x4f,0xb1,0x38,0xb5,0x36,0x27,0x6a,0x22,0xd1])),
                metadata(1,2,SampleMetadataValue::Int64(15)),
                metadata(2,11,SampleMetadataValue::Bytes(model.as_bytes().to_vec()))];
            x
        };
        let mut s = session(vec![frame(1,vec![packet("iPhone10,3")])]);
        assert_eq!(raw_device_identity(&s).model, None);
        s.markers.insert(9,ProfilerMarker {id:9,flags:0,category_id:24,name:"Profiler.SessionMetadata".into(),
            metadata_descs:[("Id",11),("Tag",2),("Data",11)].into_iter().map(|(name,data_type)|MarkerMetadataDesc{name:name.into(),data_type,unit:0}).collect()});
        assert_eq!(raw_device_identity(&s).model.as_deref(), Some("iPhone10,3"));
        s.frames.push(frame(2,vec![packet("iPhone11,2")]));
        assert_eq!(raw_device_identity(&s).model, None);
    }
}
