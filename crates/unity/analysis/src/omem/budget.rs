//! Object Memory budget based on declared device and full immutable capture inventory.
use super::object_memory::{runtime_summary_key,ObjectEntryKind,ObjectMemorySnapshot};
use anyhow::{bail, Context, Result};
use chrono::{DateTime,Utc};
use serde::{Deserialize,Serialize};
use std::{collections::{BTreeMap, BTreeSet},fs,path::Path};

const TIERS: [&str;4] = ["extreme","high","medium","low"];
pub const RULE_VERSION: &str = "omem-workbench-accounting-v1";
const TOTAL_SCOPE: &str = "omem_total_tracked";

#[derive(Default,Debug,Clone,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct SnapshotValues {
    pub class_bytes: BTreeMap<String,u64>,
    pub native_area_bytes: BTreeMap<String,u64>,
    pub managed_heap_used: Option<u64>,
    pub managed_heap_reserved_unused: Option<u64>,
    pub executables: Option<u64>,
    pub serialized_files: Option<u64>,
}
fn sum(slot: &mut Option<u64>, bytes: u64) -> Result<()> {
    *slot = Some(slot.unwrap_or(0).checked_add(bytes).context("Object Memory byte total overflow")?);
    Ok(())
}
fn add(map: &mut BTreeMap<String,u64>, key: &str, bytes:u64) -> Result<()> {
    let old = map.entry(key.to_owned()).or_default();
    *old = old.checked_add(bytes).context("Object Memory byte total overflow")?;
    Ok(())
}
impl SnapshotValues {
    pub fn from_capture(snap: &ObjectMemorySnapshot) -> Result<Self> {
        let mut values = Self::default();
        for e in &snap.entries {
            let bytes = e.byte_size();
            match e.kind {
                ObjectEntryKind::UnityObject => add(&mut values.class_bytes,e.display_class(),bytes)?,
                ObjectEntryKind::RuntimeSummary => match runtime_summary_key(&e.name,&e.class_name) {
                    Some("ManagedHeap.UsedSize") => sum(&mut values.managed_heap_used,bytes)?,
                    Some("ManagedHeap.ReservedUnusedSize") => sum(&mut values.managed_heap_reserved_unused,bytes)?,
                    Some("System.ExecutableAndDlls") => sum(&mut values.executables,bytes)?,
                    _ => add(&mut values.native_area_bytes,&e.class_name,bytes)?,
                },
                ObjectEntryKind::NativeSubsystemAllocation => {
                    // Class/name markers classify each item into a single subsystem bucket.
                    // AssetBundle wrappers are Unity objects and never counted as SerializedFile headers.
                    if e.class_name == "SerializedFile" || e.name.starts_with("archive:/") {
                        sum(&mut values.serialized_files,bytes)?;
                    } else {
                        let name = if e.class_name.is_empty() { "Native" } else { &e.class_name };
                        add(&mut values.native_area_bytes,name,bytes)?;
                    }
                }
                ObjectEntryKind::GcRootReference => {}
            }
        }
        Ok(values)
    }
}

#[derive(Default,Debug,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Config { pub projects: BTreeMap<String,Project> }
#[derive(Default,Debug,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Project {
    pub platforms: BTreeMap<String,BTreeMap<String,Tier>>,
    pub record_devices: BTreeMap<String,ManualDevice>,
}
#[derive(Default,Debug,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct ManualDevice {
    pub platform: Option<String>,
    pub model: Option<String>,
    pub tier: Option<String>,
    pub captured_at_utc: Option<DateTime<Utc>>,
}
#[derive(Default,Debug,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Tier {
    pub models: Vec<Model>,
    #[serde(flatten)]
    pub budget: Budget,
}
#[derive(Debug,Serialize,Deserialize)]
#[serde(untagged)]
pub enum Model { Name(String), Override { model: String, budget: Budget } }
impl Model {
    fn name(&self) -> &str { match self { Model::Name(s) => s, Model::Override{model,..} => model } }
    fn budget(&self) -> Option<&Budget> { if let Model::Override{budget,..} = self { Some(budget) } else { None } }
}
#[derive(Default,Debug,Clone,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Budget {
    pub total_bytes: Option<u64>,
    pub oom_reference: Option<OomReference>,
    pub limits: Vec<Limit>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OomReference { pub scope: String, pub bytes:u64 }
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub id: String,
    pub label: String,
    pub bytes: u64,
    pub source: Source,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,PartialOrd,Ord)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum Source {
    ObjectClass { class_name:String },
    NativeArea { name:String },
    ManagedHeapUsed,
    ManagedHeapReservedUnused,
    Executables,
    SerializedFiles,
}
impl Config {
    pub fn load(root:&Path) -> Result<Self> {
        let path = root.join("omem-budget.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind()==std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err).with_context(|| format!("read {}",path.display())),
        };
        Self::from_bytes(&bytes).with_context(|| format!("invalid Object Memory budget config {}",path.display()))
    }
    pub fn from_bytes(bytes:&[u8]) -> Result<Self> {
        let config: Self = serde_json::from_slice(bytes)?;
        for (name, project) in &config.projects {
            if name.trim().is_empty() { bail!("empty project name"); }
            let mut platforms = BTreeSet::new();
            let mut sources_by_id = BTreeMap::new();
            for (platform,tiers) in &project.platforms {
                if !known_platform(platform) || !platforms.insert(platform_key(platform)) {
                    bail!("{name}: unsupported or duplicate platform {platform}");
                }
                let mut model_names = BTreeSet::new();
                for (tier,spec) in tiers {
                    if !TIERS.contains(&tier.as_str()) { bail!("{name}: unknown tier {tier}"); }
                    spec.budget.validate()?;
                    for m in &spec.models {
                        if m.name().trim().is_empty() || !model_names.insert(m.name()) {
                            bail!("{name}: empty or duplicate model {} in {platform}",m.name());
                        }
                        if let Some(overrides) = m.budget() { overrides.validate()?; }
                        let effective = spec.budget.merge(m.budget());
                        effective.validate()?;
                        register_sources(&mut sources_by_id, &effective.limits)?;
                    }
                    register_sources(&mut sources_by_id, &spec.budget.limits)?;
                }
            }
            for row in project.record_devices.values() {
                if row.tier.as_deref().is_some_and(|t| !TIERS.contains(&t)) || row.platform.as_deref().is_some_and(|p| !known_platform(p)) {
                    bail!("{name}: invalid record tier/platform");
                }
            }
        }
        Ok(config)
    }
}
fn register_sources(out: &mut BTreeMap<String,Source>, limits:&[Limit]) -> Result<()> {
    for m in limits {
        if out.get(&m.id).is_some_and(|source| *source != m.source) {
            bail!("budget metric {} changes its measurement source between device budgets",m.id);
        }
        out.insert(m.id.clone(),m.source.clone());
    }
    Ok(())
}
impl Budget {
    fn merge(&self, override_budget: Option<&Budget>) -> Budget {
        let mut out = self.clone();
        if let Some(extra) = override_budget {
            out.total_bytes = extra.total_bytes.or(out.total_bytes);
            out.oom_reference = extra.oom_reference.clone().or(out.oom_reference);
            for m in &extra.limits {
                if let Some(j) = out.limits.iter().position(|l| l.id==m.id) { out.limits[j] = m.clone(); }
                else { out.limits.push(m.clone()); }
            }
        }
        out
    }
    fn validate(&self) -> Result<()> {
        if self.total_bytes == Some(0) { bail!("total_bytes must be positive"); }
        if let Some(oom) = &self.oom_reference {
            if oom.scope != TOTAL_SCOPE || oom.bytes == 0 { bail!("OOM reference must be positive and use {TOTAL_SCOPE}"); }
            if self.total_bytes.is_some_and(|total| total >= oom.bytes) { bail!("total target must be strictly lower than the same-scope OOM reference"); }
        }
        let mut ids = BTreeSet::from(["total_tracked","unity_objects","health"]);
        let mut sources = BTreeSet::new();
        for m in &self.limits {
            if m.bytes == 0 || m.id.trim().is_empty() || m.label.trim().is_empty() || !ids.insert(&m.id) || !sources.insert(&m.source)
                || matches!(&m.source, Source::ObjectClass{class_name} if class_name.trim().is_empty())
                || matches!(&m.source, Source::NativeArea{name} if name.trim().is_empty() || name == "SerializedFile") {
                bail!("invalid or overlapping metric {}",m.id);
            }
        }
        Ok(())
    }
}
fn platform_key(platform:&str) -> String { crate::cpu::budget::normal_platform(platform) }
fn known_platform(platform:&str) -> bool {
    matches!(platform_key(platform).as_str(),"iOS"|"Android"|"Windows"|"macOS"|"Linux"|"WebGL"|"tvOS"|"visionOS")
}
#[derive(Debug,Serialize)]
pub struct Device {
    pub platform: String,
    pub device_model: Option<String>,
    pub tier: Option<String>,
    pub match_source: &'static str,
    pub captured_at_utc: Option<DateTime<Utc>>,
    pub oom_validated: bool,
    #[serde(skip)]
    pub budget: Budget,
}
pub fn resolve(project:Option<&Project>, platform:&str, model:&str,id:&str,captured_at:Option<DateTime<Utc>>) -> Device {
    let manual = project.and_then(|p| p.record_devices.get(id));
    let supplied_platform = manual.and_then(|m|m.platform.as_deref()).or_else(|| known_platform(platform).then_some(platform));
    let model = manual.and_then(|m| m.model.as_deref()).or_else(|| {
        (!model.trim().is_empty() && !matches!(model,"LittleEndianPlayer"|"BigEndianPlayer"|"Unknown") && model!=platform).then_some(model)
    });
    let mut result = Device {
        platform: supplied_platform.map_or_else(|| "Unknown".into(),platform_key),
        device_model: model.map(str::to_owned), tier: None, match_source:"unclassified",
        captured_at_utc: captured_at.or_else(||manual.and_then(|m|m.captured_at_utc)),
        oom_validated:false,budget:Budget::default(),
    };
    let Some(project) = project else { return result; };
    let mut hits = Vec::<(&str,&str,&Tier,Option<&Model>)>::new();
    for (name, tiers) in &project.platforms {
        if supplied_platform.is_some_and(|platform| platform_key(platform)!=platform_key(name)) { continue; }
        for (label,tier) in tiers {
            if let Some(override_tier) = manual.and_then(|m|m.tier.as_deref()) {
                if label==override_tier && supplied_platform.is_some() { hits.push((name,label,tier,tier.models.iter().find(|m|Some(m.name())==model))); }
            } else if let Some(m) = tier.models.iter().find(|m|Some(m.name())==model) {
                hits.push((name,label,tier,Some(m)));
            }
        }
    }
    if hits.len()>1 { result.match_source = "conflict"; return result; }
    if let Some((platform,tier,spec, model)) = hits.pop() {
        result.platform=platform_key(platform);
        result.tier=Some(tier.into());
        let extra=model.and_then(Model::budget);
        result.match_source=if extra.is_some() { "model_override" } else if manual.and_then(|m|m.tier.as_ref()).is_some() { "manual_tier" } else { "exact_model" };
        result.budget=spec.budget.merge(extra);
        result.oom_validated=result.budget.oom_reference.is_some() && result.budget.total_bytes.is_some();
    }
    result
}

#[derive(Debug,Serialize)]
pub struct Metric {
    pub id:String,
    pub label:String,
    pub unit:&'static str,
    pub stat:&'static str,
    pub value:Option<u64>,
    pub budget:Option<u64>,
    pub op:&'static str,
    pub status:&'static str,
}
fn metric(id:&str,label:&str,value:Option<u64>,budget:Option<u64>) -> Metric {
    Metric { id:id.into(),label:label.into(),unit:"bytes",stat:"snapshot",value,budget,op:"lte",
        status:match (value,budget) { (_,None) => "not_evaluated", (None,Some(_)) => "insufficient_data",
            (Some(v),Some(b)) if v<=b => "pass", _ => "fail" } }
}
pub fn metrics(device:&Device,total:u64,objects:u64,inventory:Option<&SnapshotValues>,legacy_classes:&[(String,u64)]) -> Vec<Metric> {
    let mut out = vec![metric("total_tracked","总追踪内存",Some(total),device.budget.total_bytes),metric("unity_objects","Unity Objects",Some(objects),None)];
    for m in &device.budget.limits {
        let value = match &m.source {
            Source::ObjectClass { class_name } => inventory.map(|v| v.class_bytes.get(class_name).copied().unwrap_or(0))
                .or_else(|| legacy_classes.iter().find(|(c,_)| c==class_name).map(|(_,v)|*v)),
            Source::NativeArea { name } => inventory.and_then(|v| v.native_area_bytes.get(name).copied()),
            Source::ManagedHeapUsed => inventory.and_then(|v|v.managed_heap_used),
            Source::ManagedHeapReservedUnused => inventory.and_then(|v|v.managed_heap_reserved_unused),
            Source::Executables => inventory.and_then(|v|v.executables),
            Source::SerializedFiles => inventory.and_then(|v|v.serialized_files),
        };
        out.push(metric(&m.id,&m.label,value,Some(m.bytes)));
    }
    out
}
#[derive(Debug,Serialize)]
pub struct Health { pub score:Option<f64>,pub status:&'static str,pub components:Vec<Component>,pub total_gate:&'static str }
#[derive(Debug,Serialize)]
pub struct Component { pub metric:String,pub weight:f64,pub points:Option<f64> }
fn attainment(v:u64,b:u64)->f64 {
    if v<=b { 1.0 } else { (1.0 - (v-b) as f64 / b as f64).max(0.0) }
}
pub fn score(metrics:&[Metric])->Health {
    let Some(total) = metrics.first() else { return Health {score:None,status:"insufficient_data",components:vec![],total_gate:"insufficient_data"}; };
    let Some(total_budget)=total.budget else { return Health {score:None,status:"not_evaluated",components:vec![],total_gate:total.status}; };
    let mut components=vec![Component {metric:total.id.clone(), weight:80.0, points: total.value.map(|v|80.0*attainment(v,total_budget))}];
    let sum: f64=metrics[1..].iter().filter_map(|m|m.budget).map(|b|b as f64).sum();
    if sum==0.0 {
        // An intentionally total-only budget can still be assessed independently.
        components[0].weight=100.0;
        components[0].points=total.value.map(|v|100.0*attainment(v,total_budget));
    } else {
        for m in &metrics[1..] {
            if let Some(b)=m.budget {
                let weight=20.0*(b as f64)/sum;
                components.push(Component {metric:m.id.clone(),weight,points:m.value.map(|v|weight*attainment(v,b))});
            }
        }
    }
    let score=components.iter().map(|c|c.points).sum::<Option<f64>>().map(|v|v.clamp(0.0,if total.status=="fail" { 59.0 } else {100.0}));
    Health { score,status:if score.is_some() { "scored" } else { "insufficient_data" },components,total_gate:total.status }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(oom:u64) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"projects":{"Game":{"platforms":{"iOS":{"low":{
            "models":["iPhone10,3",{"model":"Special","budget":{"total_bytes":570}}],
            "total_bytes":600,"oom_reference":{"scope":"omem_total_tracked","bytes":oom},
            "limits":[
                {"id":"tex","label":"Texture","bytes":100,"source":{"kind":"object_class","class_name":"Texture2D"}},
                {"id":"engine","label":"Engine","bytes":300,"source":{"kind":"native_area","name":"Gfx"}}
            ]
        }}}}}})).unwrap()
    }

    #[test]
    fn empty_metrics_and_repeated_override() {
        assert_eq!(score(&[]).status, "insufficient_data");
        let mut doc: serde_json::Value = serde_json::from_slice(&config(650)).unwrap();
        let tier = &mut doc["projects"]["Game"]["platforms"]["iOS"]["low"];
        let limit = tier["limits"][0].clone();
        tier["models"][1]["budget"]["limits"] = serde_json::json!([limit,limit]);
        assert!(Config::from_bytes(&serde_json::to_vec(&doc).unwrap()).is_err());
    }

    #[test]
    fn tier_model_override_single_threshold_real_oom_scope_and_caps() {
        let c=Config::from_bytes(&config(650)).unwrap();
        assert!(Config::from_bytes(&config(600)).is_err());
        let p=c.projects.get("Game");
        let d=resolve(p,"LittleEndianPlayer","iPhone10,3","a",None);
        assert_eq!(d.platform,"iOS");
        assert_eq!(d.budget.total_bytes,Some(600));
        assert!(d.oom_validated);
        assert_eq!(resolve(p,"iOS","Special","a",None).budget.total_bytes,Some(570));
        assert_eq!(resolve(p,"LittleEndianPlayer","LittleEndianPlayer","a",None).platform,"Unknown");
        let mut v=SnapshotValues::default();
        v.class_bytes.insert("Texture2D".into(),100);
        v.native_area_bytes.insert("Gfx".into(),300);
        assert_eq!(score(&metrics(&d,600,100,Some(&v),&[])).score,Some(100.0));
        let over=score(&metrics(&d,675,100,Some(&v),&[]));
        assert_eq!(over.score,Some(59.0));
        assert_eq!(over.total_gate,"fail");
        assert_eq!(over.components[2].weight,15.0);
        let missing=score(&metrics(&d,600,100,None,&[("Texture2D".into(),100)]));
        assert_eq!(missing.status,"insufficient_data");
        assert_eq!(missing.total_gate,"pass");
        assert_eq!(missing.score,None);
    }
}
