use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use unity_analysis::cpu::budget::{calculate_modules, render_module_metrics, resolve_device, rule_version, Accounting,
    BudgetMetric, CpuBudgetConfig, DeviceMatch, HealthScore, HealthStatus, ModuleFrames, RawDeviceIdentity, Statistic};
use unity_analysis::profiler::CpuProfileSession;
use unity_analysis::store::{ArtifactSummaryPayload, FormatArtifactRecord, RawTier1Metrics};
use crate::SharedAppState;

#[derive(Debug, Serialize)]
struct WorkbenchRecord<'a> {
    artifact_id: &'a str,
    session_id: &'a str,
    original_filename: &'a str,
    project: &'a str,
    scene: &'a str,
    app_version: &'a str,
    unity_version: &'a Option<String>,
    created_at_utc: chrono::DateTime<chrono::Utc>,
    blob_available: bool,
    frame_count: usize,
    #[serde(flatten)]
    device: DeviceMatch,
    metrics: Vec<BudgetMetric>,
    rule_version: String,
    metric_versions: std::collections::BTreeMap<&'static str, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<HealthScore>,
    #[serde(skip_serializing_if = "Option::is_none")]
    module_frames: Option<Vec<ModuleFrames>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    module_accounting: Option<Accounting>,
}

fn assemble<'a>(
    record: &'a FormatArtifactRecord, config: &CpuBudgetConfig, selected: Option<(&CpuProfileSession, Option<u32>, Option<u32>)>,
) -> Result<WorkbenchRecord<'a>> {
    let ArtifactSummaryPayload::Raw(raw) = &record.payload else { bail!("expected RAW artifact"); };
    let project = config.projects.get(&record.project);
    let parsed_identity = selected.map(|(session,_,_)| unity_analysis::cpu::budget::raw_device_identity(session));
    let identity: Option<&RawDeviceIdentity> = parsed_identity.as_ref().or_else(|| raw.cpu_budget.as_ref().map(|r| &r.identity));
    let mut device = resolve_device(project, &record.platform, &record.artifact_id, identity);
    if device.captured_at_utc.is_none() { device.captured_at_utc = raw.captured_at_utc; }
    let (frame_count, mut metrics, series, accounting) = if let Some((session, start, end)) = selected {
        let frames: Vec<_> = session.frames.iter().filter(|f| start.is_none_or(|a| f.frame_index >= a)
            && end.is_none_or(|b| f.frame_index <= b)).collect();
        let (modules, series, accounting) = calculate_modules(session, &frames, project, true);
        let mut frame_ms: Vec<_> = frames.iter().map(|f| f.frame_ms()).filter(|&ms| ms > 0.0).collect();
        frame_ms.sort_by(f64::total_cmp);
        let mut metrics = core_from_values(&device, frames.len(), &frame_ms);
        metrics.extend(render_module_metrics(project, &device, Some(&modules)));
        metrics.extend(device.special_metrics(session, &frames));
        (frames.len(), metrics, Some(series), Some(accounting))
    } else {
        let mut metrics = core_from_summary(&device, raw);
        metrics.extend(render_module_metrics(project, &device, raw.cpu_budget.as_ref().map(|s| &s.modules)));
        metrics.extend(device.stored_special_metrics(raw.cpu_budget.as_ref().and_then(|s| s.special.as_ref())));
        (raw.frame_count, metrics, None, None)
    };
    let rule_version = rule_version(project);
    let metric_versions = device.trend_versions(&rule_version);
    let health = device.score_health(project, &metrics);
    if !matches!(health.status, HealthStatus::NotEvaluated) {
        metrics.push(device.metric("health", "Health score", "", Statistic::Mean, health.score, false));
    }
    let health = selected.is_some().then_some(health);
    Ok(WorkbenchRecord {
        artifact_id: &record.artifact_id, session_id: &record.session_id, original_filename: &record.original_filename,
        project: &record.project, scene: &record.scene, app_version: &record.app_version, unity_version: &record.unity_version,
        created_at_utc: record.created_at_utc, blob_available: record.blob_available, frame_count, device,
        health, metrics, rule_version, metric_versions, module_frames: series, module_accounting: accounting,
    })
}

fn core_from_summary(device: &DeviceMatch, raw: &RawTier1Metrics) -> Vec<BudgetMetric> {
    // A zero frame duration can represent an incomplete frame rather than fast execution.
    // Be conservative with old summaries, which don't record per-frame coverage.
    let complete = raw.frame_count > 0 && raw.min_frame_ms.is_finite() && raw.min_frame_ms > 0.0;
    let out = |stat, value: f64| device.metric("frame_time", "Frame Time", "ms", stat, complete.then_some(value), false);
    vec![
        device.metric("fps", "FPS", "fps", Statistic::Mean, complete.then_some(raw.avg_fps), false),
        out(Statistic::Min, raw.min_frame_ms), out(Statistic::Max, raw.max_frame_ms),
        out(Statistic::Mean, raw.mean_frame_ms), out(Statistic::P95, raw.p95_frame_ms),
    ]
}

fn core_from_values(device: &DeviceMatch, expected: usize, values: &[f64]) -> Vec<BudgetMetric> {
    let complete = expected > 0 && values.len() == expected;
    let mean = complete.then(|| values.iter().sum::<f64>() / values.len() as f64);
    let p95 = complete.then(|| {
        let rank = (values.len()-1) as f64 * 0.95;
        let lo = rank.floor() as usize;
        values[lo] + (values[rank.ceil() as usize] - values[lo]) * rank.fract()
    });
    let mt = |stat, value| device.metric("frame_time", "Frame Time", "ms", stat, value, false);
    vec![
        device.metric("fps", "FPS", "fps", Statistic::Mean, mean.map(|ms| 1000.0 / ms), false),
        mt(Statistic::Min, values.first().filter(|_| complete).copied()),
        mt(Statistic::Max, values.last().filter(|_| complete).copied()),
        mt(Statistic::Mean, mean), mt(Statistic::P95, p95),
    ]
}

fn config_for(state: &SharedAppState) -> Result<CpuBudgetConfig> {
    CpuBudgetConfig::load(&state.repo.root_dir)
}

pub(crate) fn config(state: &SharedAppState) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(config_for(state)?)?)
}

pub(crate) fn workbench(state: &SharedAppState) -> Result<serde_json::Value> {
    let config = config_for(state)?;
    let records = state.repo.list_artifacts_by_format("raw", &Default::default())?;
    let rendered = records.iter().map(|r| assemble(r, &config, None)).collect::<Result<Vec<_>>>()?;
    Ok(serde_json::json!({"records": rendered}))
}

pub(crate) fn detail(state: &SharedAppState, id: &str, start: Option<u32>, end: Option<u32>) -> Result<serde_json::Value> {
    let config = config_for(state)?;
    let records = state.repo.list_artifacts_by_format("raw", &Default::default())?;
    let record = records.iter().find(|r| r.artifact_id == id).ok_or_else(|| anyhow!("RAW record not found"))?;
    let raw = state.load_raw(id)?;
    Ok(serde_json::to_value(assemble(record, &config, Some((&raw,start,end)))?)?)
}

pub(crate) fn reindex(state: &SharedAppState, ids: &[String]) -> Result<serde_json::Value> {
    if ids.is_empty() || ids.len() > 50 { bail!("reindex requires 1–50 RAW artifact IDs"); }
    // Fail up front for malformed settings rather than claiming every capture failed independently.
    let _ = config_for(state)?;
    let mut results = Vec::with_capacity(ids.len());
    for id in ids {
        let result = state.repo.reindex_cpu_budget(id);
        let (status, error) = match result {
            Ok(()) => ("indexed", None),
            Err(err) => ("failed", Some(format!("{err:#}"))),
        };
        results.push(serde_json::json!({"artifact_id": id, "status": status, "error": error}));
    }
    Ok(serde_json::json!({"results": results}))
}

#[cfg(test)]
mod tests {
    use crate::{start_server_background, ServerConfig};
    use std::{fs, io::{Read, Write}, net::{SocketAddr, TcpStream}};
    use unity_analysis::profiler::build_synthetic_pd3u_stream;

    fn http(addr: SocketAddr, method: &str, path: &str, body: &[u8]) -> serde_json::Value {
        let mut s = TcpStream::connect(addr).unwrap();
        write!(s, "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        s.write_all(body).unwrap();
        let mut received = Vec::new();
        s.read_to_end(&mut received).unwrap();
        let divider = received.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let headers = String::from_utf8_lossy(&received[..divider]);
        assert!(headers.contains(" 200 OK"), "HTTP {method} {path}: {headers}");
        serde_json::from_slice(&received[divider + 4..]).unwrap()
    }

    #[test]
    fn workbench_only_reads_persisted_summary_and_reindex_is_explicit() {
        let dir = std::env::temp_dir().join(format!("up-budget-api-{}", std::process::id()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(dir.clone());
        fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("cpu-budget.json");
        let make_config = |name: &str| format!(r#"{{"projects":{{"Example":{{"metrics":[{{"id":"loop","label":"Loop","markers":[{{"name":"{name}","thread":"main"}}]}}]}}}}}}"#);
        fs::write(&config_path, make_config("PlayerLoop")).unwrap();
        let mut server = start_server_background(ServerConfig { bind_addr:"127.0.0.1:0".parse().unwrap(), data_dir:dir.clone(), ..Default::default() }).unwrap();
        let addr = server.local_addr;
        let bytes = build_synthetic_pd3u_stream(8);
        let resp = http(addr, "POST", "/api/ingest?project=Example&filename=test.raw", &bytes);
        let id = resp["summary"]["artifact_id"].as_str().unwrap();
        let get_record = || http(addr, "GET", "/api/cpu/workbench", b"")["records"][0].clone();
        let before = get_record();
        assert_eq!(before["artifact_id"], id);
        assert_eq!(before["blob_available"], true);
        assert_eq!(before["captured_at_utc"], serde_json::Value::Null);
        assert!(before["metrics"].as_array().unwrap().iter().any(|m| m["id"] == "loop" && m["value"].is_number()));

        let artifact = dir.join("blobs").join(format!("{}.raw", resp["summary"]["sha256_hex"].as_str().unwrap()));
        let parked = artifact.with_extension("hidden");
        fs::rename(&artifact, &parked).unwrap();
        let after_prune = get_record();
        assert_eq!(after_prune["blob_available"], false);
        assert_eq!(before["metrics"], after_prune["metrics"]);
        fs::write(&config_path,make_config("RenamedMarker")).unwrap();
        let stale = get_record();
        assert!(stale["metrics"].as_array().unwrap().iter().filter(|m| m["id"]=="loop")
            .all(|m| m["value"].is_null() && m["status"]=="pending"));

        fs::rename(&parked, &artifact).unwrap();
        let request = serde_json::json!({"ids":[id]}).to_string();
        let recomputed = http(addr,"POST","/api/cpu/reindex",request.as_bytes());
        assert_eq!(recomputed["results"][0]["status"], "indexed");
        assert!(get_record()["metrics"].as_array().unwrap().iter().filter(|m| m["id"]=="loop")
            .all(|m| m["value"].is_null() && m["status"]=="insufficient_data"));
        server.stop();
    }
}
