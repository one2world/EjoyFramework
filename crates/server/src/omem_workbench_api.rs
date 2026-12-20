use crate::SharedAppState;
use anyhow::{anyhow,bail,Result};
use serde::Serialize;
use serde_json::{json,Value};
use unity_analysis::omem::{budget::{self,Config,Device,Health,Metric,SnapshotValues},workbench::{self,TreeKind}};
use unity_analysis::store::{ArtifactSummaryPayload,FormatArtifactRecord};

#[derive(Serialize)]
struct Record<'a> {
    artifact_id: &'a str,
    session_id: &'a str,
    original_filename: &'a str,
    project: &'a str,
    scene: &'a str,
    app_version: &'a str,
    unity_version: &'a Option<String>,
    created_at_utc: chrono::DateTime<chrono::Utc>,
    blob_available: bool,
    raw_size_bytes: u64,
    unity_objects_count: usize,
    #[serde(flatten)]
    device: Device,
    metrics: Vec<Metric>,
    health: Health,
    rule_version: &'static str,
}

fn record<'a>(a:&'a FormatArtifactRecord, config:&Config, live:Option<&SnapshotValues>) -> Result<Record<'a>> {
    let ArtifactSummaryPayload::Omem(summary) = &a.payload else { bail!("expected Object Memory artifact"); };
    let device=budget::resolve(config.projects.get(&a.project),&a.platform,summary.capture_device_model.as_deref().unwrap_or(&a.device_model),&a.artifact_id,summary.captured_at_utc);
    let metrics=budget::metrics(&device,summary.total_tracked_bytes,summary.unity_objects_bytes,
        live.or(summary.workbench_values.as_ref()),&summary.top_classes);
    let health=budget::score(&metrics);
    Ok(Record {artifact_id:&a.artifact_id,session_id:&a.session_id,original_filename:&a.original_filename,project:&a.project,
        scene:&a.scene,app_version:&a.app_version,unity_version:&a.unity_version,created_at_utc:a.created_at_utc,
        blob_available:a.blob_available,raw_size_bytes:a.raw_size_bytes,unity_objects_count:summary.unity_objects_count,
        device,metrics,health,rule_version:budget::RULE_VERSION})
}

pub(crate) fn workbench(state:&SharedAppState)->Result<Value> {
    let config=Config::load(&state.repo.root_dir)?;
    let artifacts=state.repo.list_artifacts_by_format("omem",&Default::default())?;
    let records=artifacts.iter().map(|a|record(a,&config,None)).collect::<Result<Vec<_>>>()?;
    Ok(json!({"records":records}))
}

pub(crate) fn config(state:&SharedAppState)->Result<Config> { Config::load(&state.repo.root_dir) }

pub(crate) fn budget(state:&SharedAppState,id:&str)->Result<Value> {
    let config=Config::load(&state.repo.root_dir)?;
    let artifacts=state.repo.list_artifacts_by_format("omem",&Default::default())?;
    let artifact=artifacts.iter().find(|a|a.artifact_id==id).ok_or_else(||anyhow!("Object Memory record not found"))?;
    let ArtifactSummaryPayload::Omem(summary) = &artifact.payload else { bail!("expected Object Memory artifact"); };
    let live=if summary.workbench_values.is_none() && artifact.blob_available {
        Some(SnapshotValues::from_capture(state.load_omem(id)?.as_ref())?)
    } else { None };
    Ok(serde_json::to_value(record(artifact,&config,live.as_ref())?)?)
}

pub(crate) fn reindex(state:&SharedAppState,ids:&[String])->Result<Value> {
    if ids.is_empty() || ids.len()>50 { bail!("reindex requires 1–50 Object Memory artifact IDs"); }
    let results:Vec<_>=ids.iter().map(|id| match state.repo.reindex_omem_budget(id) {
        Ok(())=>json!({"artifact_id":id,"status":"indexed"}),
        Err(e)=>json!({"artifact_id":id,"status":"failed","error":format!("{e:#}")}),
    }).collect();
    Ok(json!({"results":results}))
}

fn parse_kind(kind:&str)->Result<TreeKind> {
    match kind {
        "category" => Ok(TreeKind::Category),
        "references" => Ok(TreeKind::References),
        _ => bail!("invalid Object Memory tree kind"),
    }
}
pub(crate) fn tree(state:&SharedAppState,id:&str,kind:&str)->Result<workbench::Tree> {
    let kind=parse_kind(kind)?;
    workbench::tree(state.load_omem(id)?.as_ref(),kind)
}
pub(crate) fn diff(state:&SharedAppState,left:&str,right:&str,kind:&str)->Result<workbench::TreeDiff> {
    let kind=parse_kind(kind)?;
    let a=workbench::tree(state.load_omem(left)?.as_ref(),kind)?;
    let b=workbench::tree(state.load_omem(right)?.as_ref(),kind)?;
    Ok(workbench::tree_diff(a,b,left==right))
}

#[cfg(test)]
mod tests {
    use crate::{start_server_background,ServerConfig};
    use serde_json::Value;
    use std::{fs,io::{Read,Write},net::{SocketAddr,TcpStream}};
    use unity_analysis::object_memory::build_synthetic_object_memory_snapshot;
    fn http(addr:SocketAddr,method:&str,path:&str,body:&[u8])->Value {
        let mut tcp=TcpStream::connect(addr).unwrap();
        write!(tcp,"{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
        tcp.write_all(body).unwrap();
        let mut out=Vec::new();
        tcp.read_to_end(&mut out).unwrap();
        let n=out.windows(4).position(|w|w==b"\r\n\r\n").unwrap()+4;
        assert!(String::from_utf8_lossy(&out[..n]).contains(" 200 OK"),"{}",String::from_utf8_lossy(&out));
        serde_json::from_slice(&out[n..]).unwrap()
    }

    #[test]
    fn omem_workbench_endpoints_keep_inventory_after_blob_removal_and_compare() {
        let dir=std::env::temp_dir().join(format!("omem-workbench-test-{}",std::process::id()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _=fs::remove_dir_all(&self.0); } }
        let _cleanup=Cleanup(dir.clone());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("omem-budget.json"),br#"{"projects":{"Example":{"platforms":{"iOS":{"low":{"models":["Device"],"total_bytes":100,"limits":[{"id":"tex","label":"Texture","bytes":100,"source":{"kind":"object_class","class_name":"Texture2D"}}]}}}}}}"#).unwrap();
        let mut server=start_server_background(ServerConfig {bind_addr:"127.0.0.1:0".parse().unwrap(),data_dir:dir.clone(),..Default::default()}).unwrap();
        let addr=server.local_addr;
        let a=http(addr,"POST","/api/ingest?project=Example&platform=iOS&device_model=Device&filename=a.omem",&build_synthetic_object_memory_snapshot(false));
        let b=http(addr,"POST","/api/ingest?project=Example&platform=iOS&device_model=Device&filename=b.omem",&build_synthetic_object_memory_snapshot(true));
        let aid=a["summary"]["artifact_id"].as_str().unwrap();
        let bid=b["summary"]["artifact_id"].as_str().unwrap();
        let result=http(addr,"GET","/api/omem/workbench",b"");
        let record=result["records"].as_array().unwrap().iter().find(|a| a["artifact_id"]==aid).unwrap();
        assert_eq!(record["tier"],"low");
        assert_eq!(record["metrics"][0]["status"],"fail");
        assert!(record["health"]["score"].as_f64().unwrap() <= 59.0);
        let nodes=http(addr,"GET",&format!("/api/omem/tree?id={aid}&kind=references"),b"");
        assert!(!nodes["objects"].as_array().unwrap().is_empty());
        let d=http(addr,"GET",&format!("/api/omem/tree-diff?left={aid}&right={bid}&kind=category"),b"");
        assert_ne!(d["nodes"][0]["delta_bytes"],0);
        let other=http(addr,"GET",&format!("/api/omem/tree-diff?left={bid}&right={aid}&kind=category"),b"");
        assert_eq!(d["nodes"][0]["delta_bytes"].as_i64().unwrap(),-other["nodes"][0]["delta_bytes"].as_i64().unwrap());
        let blob=dir.join("blobs").join(format!("{}.omem",a["summary"]["sha256_hex"].as_str().unwrap()));
        let request=serde_json::to_vec(&serde_json::json!({"ids":[aid]})).unwrap();
        assert_eq!(http(addr,"POST","/api/omem/reindex",&request)["results"][0]["status"],"indexed");
        fs::remove_file(blob).unwrap();
        let after=http(addr,"GET","/api/omem/workbench",b"");
        let after=after["records"].as_array().unwrap().iter().find(|a| a["artifact_id"]==aid).unwrap();
        assert_eq!(after["blob_available"],false);
        assert_eq!(after["metrics"],record["metrics"]);
        assert_eq!(after["health"],record["health"]);
        server.stop();
    }
}
