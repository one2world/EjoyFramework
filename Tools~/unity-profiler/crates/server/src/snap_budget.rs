//! Only snapshot-specific ledger measurements are eligible for snapshot budgets.
use crate::SharedAppState;
use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use unity_analysis::{
    cpu::budget::normal_platform, omem::budget as device, snap::unity_views::SummaryReport,
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    projects: BTreeMap<String, Project>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    platforms: BTreeMap<String, BTreeMap<String, Tier>>,
    #[serde(default)]
    record_devices: BTreeMap<String, device::ManualDevice>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tier {
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    limits: BTreeMap<String, u64>,
    scoring: Option<Rule>,
    note: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    formula: String,
    resident_over_cap: u32,
    weights: BTreeMap<String, u32>,
}

fn evaluate(
    mut cfg: Config,
    project: &str,
    platform: &str,
    model: &str,
    id: &str,
    s: &SummaryReport,
    classes: &[unity_analysis::snap::unity_views::UnityObjectTypeGroup],
) -> Value {
    let mut directory = device::Project::default();
    let p = cfg.projects.get_mut(project);
    let platform = if platform.is_empty() || platform == "Unknown" {
        p.as_ref().and_then(|p| p.record_devices.get(id))
            .and_then(|r| r.platform.as_deref()).map(normal_platform)
            .unwrap_or_else(|| "Unknown".to_string())
    } else {
        normal_platform(platform)
    };
    if let Some(p) = p.as_ref() {
        let mut seen = std::collections::BTreeSet::new();
        for (name, tiers) in &p.platforms {
            if !seen.insert(normal_platform(name)) {
                return json!({"project":project,"platform":platform,"reason":"conflict","metrics":[]});
            }
            if normal_platform(name) != platform {
                continue;
            }
            for (key, tier) in tiers {
                directory.platforms.entry(name.clone()).or_default().insert(
                    key.clone(),
                    device::Tier {
                        models: tier
                            .models
                            .iter()
                            .filter(|m| !m.trim().is_empty())
                            .cloned()
                            .map(device::Model::Name)
                            .collect(),
                        ..Default::default()
                    },
                );
            }
        }
    }
    if let Some(p) = p.as_ref() {
        if let Some(record) = p.record_devices.get(id) {
            if record
                .platform
                .as_ref()
                .is_some_and(|v| normal_platform(v) != platform)
            {
                return json!({"project":project,"platform":platform,"reason":"conflict","metrics":[]});
            }
        }
    }
    let tier_map = p.map(|p| {
        directory.record_devices = std::mem::take(&mut p.record_devices);
        &p.platforms
    });
    let d = device::resolve(
        Some(&directory),
        &platform,
        if model == s.platform { "" } else { model },
        id,
        None,
    );
    let tier = tier_map.and_then(|map| {
        map.iter()
            .find(|(k, _)| normal_platform(k) == platform)
            .and_then(|(_, tiers)| tiers.get(d.tier.as_ref()?))
    });
    let mut values = BTreeMap::new();
    let measured = s.total_resident > 0;
    values.insert("resident".to_owned(), measured.then_some(s.total_resident));
    for c in &s.categories {
        values.insert(
            format!("resident:{}", c.category),
            measured.then_some(c.resident_bytes),
        );
    }
    for c in classes {
        values.insert(format!("class:{}", c.type_name), Some(c.total_size));
    }
    let mut metrics = Vec::new();
    let mut cap = None;
    let mut score = None;
    let mut reason = if d.match_source == "conflict" {
        "conflict"
    } else if directory.platforms.is_empty() {
        "unconfigured"
    } else {
        "unmatched"
    };
    if let Some(t) = tier {
        let rule = t.scoring.as_ref().filter(|r| {
            r.formula == "weighted_pass_rate"
                && !r.weights.is_empty()
                && r.resident_over_cap < 100
                && t.limits.contains_key("resident")
                && r.weights
                    .keys()
                    .all(|k| k.starts_with("resident:") && t.limits.contains_key(k))
                && r.weights.values().all(|&w| w > 0)
        });
        let mut earned = 0u128;
        let mut possible = 0u128;
        let mut complete = true;
        for (source, &limit) in &t.limits {
            // A complete object inventory can prove absence. Missing resident data cannot.
            if !classes.is_empty() && source.strip_prefix("class:").is_some_and(|s| !s.trim().is_empty()) {
                values.entry(source.clone()).or_insert(Some(0));
            }
            let value = values.get(source).copied().flatten();
            let weight = rule.and_then(|r| r.weights.get(source).copied());
            let status = match (limit, value) {
                (0, _) => "invalid",
                (_, None) => "missing",
                (_, Some(v)) if v <= limit => "pass",
                _ => "fail",
            };
            if matches!(status, "invalid" | "missing") {
                complete = false;
            }
            possible += weight.unwrap_or(0) as u128;
            if status == "pass" {
                earned += weight.unwrap_or(0) as u128;
            }
            metrics.push(json!({"source":source,"unit":"bytes","value":value,"limit":limit,"weight":weight,"status":status}));
        }
        reason = if t.limits.is_empty() {
            "unconfigured"
        } else if !complete {
            "incomplete"
        } else if possible == 0 {
            "no_rule"
        } else {
            let raw = ((100 * earned + possible / 2) / possible) as u32;
            cap = rule.map(|r| r.resident_over_cap);
            score = Some(if s.total_resident > t.limits["resident"] {
                raw.min(cap.unwrap())
            } else {
                raw
            });
            "weighted_pass_rate"
        };
    }
    json!({"note":tier.and_then(|t|t.note.as_ref()),"cap":cap,"manual":directory.record_devices.contains_key(id),"project":project,"platform":platform,"model":d.device_model,"tier":d.tier,"match_source":d.match_source,"reason":reason,"score":score,"metrics":metrics,"measurements":values})
}

pub(super) fn report(state: &SharedAppState, id: &str) -> Result<Value> {
    let config = match std::fs::read(state.repo.root_dir.join("snap-budget.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(e) => return Err(e.into()),
    };
    let record = state
        .repo
        .list_artifacts_by_format("snap", &Default::default())?
        .into_iter()
        .find(|a| a.artifact_id == id)
        .ok_or_else(|| anyhow!("snapshot not found"))?;
    let snap = state.load_snap(id)?;
    let summary = snap.summary();
    let mut report = evaluate(
        config,
        &record.project,
        &summary.platform,
        &record.device_model,
        id,
        &summary,
        &snap.unity_objects(),
    );
    report["captured_at"] = json!(snap.raw.record_date);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_limits_and_missing_values() {
        let mut s = unity_analysis::AnalyzedSnapshot::from_bytes(
            "test",
            unity_snap_format::build_synthetic_unity_snapshot(true),
        )
        .unwrap()
        .summary();
        s.total_resident = 1024;
        s.categories[0].category = "Native".into();
        s.categories[0].resident_bytes = 512;
        let config = include_str!("../../../docs/examples/snap-budget.json");
        let run = |input: &str, model: &str, s: &SummaryReport| {
            evaluate(
                serde_json::from_str(input).unwrap(),
                "ExampleProject",
                "IPhonePlayer",
                model,
                "id",
                s,
                &[],
            )
        };
        let mut data: Value = serde_json::from_str(config).unwrap();
        let project = &mut data["projects"]["ExampleProject"];
        project["record_devices"]["id"] = json!({"platform":"iOS","model":"ExampleDevice"});
        project["platforms"]["iOS"]["example"]["limits"]["class:Absent"] = json!(42);
        let snapshot = unity_analysis::AnalyzedSnapshot::from_bytes(
            "test", unity_snap_format::build_synthetic_unity_snapshot(true)).unwrap();
        let manual = evaluate(serde_json::from_value(data.clone()).unwrap(),
            "ExampleProject", "Unknown", "", "id", &s, &snapshot.unity_objects());
        assert_eq!(manual["platform"], "iOS");
        assert_eq!(manual["measurements"]["class:Absent"], 0);
        data["projects"]["ExampleProject"]["platforms"]["ios"] = json!({});
        assert_eq!(run(&data.to_string(), "ExampleDevice", &s)["reason"], "conflict");
        let ok = run(config, "ExampleDevice", &s);
        assert_eq!(ok["score"], 0);
        let over = run(
            &config.replace("1024", "900").replace("256", "600"),
            "ExampleDevice",
            &s,
        );
        assert_eq!(over["score"], 59);
        assert_eq!(ok["metrics"][0]["status"], "pass");
        assert_eq!(ok["metrics"][1]["status"], "fail");
        let unknown = run(config, "Unknown", &s);
        assert!(unknown["score"].is_null());
        assert_eq!(unknown["metrics"], json!([]));
        assert_eq!(unknown["measurements"]["resident:Native"], 512);
        let missing = run(
            &config.replace("resident:Native", "resident:Android Runtime"),
            "ExampleDevice",
            &s,
        );
        assert_eq!(missing["metrics"][0]["status"], "pass");
        assert_eq!(missing["metrics"][1]["status"], "missing");
        assert!(missing["score"].is_null());
        assert!(run(
            &config.replace("weighted_pass_rate", ""),
            "ExampleDevice",
            &s
        )["score"]
            .is_null());
        s.total_resident = 0;
        assert_eq!(
            run(config, "ExampleDevice", &s)["metrics"][0]["status"],
            "missing"
        );
    }
}
