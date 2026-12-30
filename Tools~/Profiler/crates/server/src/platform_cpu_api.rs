use super::{json_ok, memgraph_capture::job_id, HttpRequest, SharedAppState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, path::Path};
use unity_analysis::platform_cpu::execute;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Target {
    udid: String,
    process: String,
}

fn targets(root: &Path) -> Result<Vec<Target>> {
    let path = root.join("time-profiler-targets.json");
    if !path.exists() {return Ok(vec![]);}
    let list: Vec<Target> = serde_json::from_slice(&fs::read(path)?)?;
    for t in &list {
        ensure!(t.udid == "macos" || ((8..=64).contains(&t.udid.len()) &&
            !t.udid.starts_with('-') && t.udid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')), "Invalid device UDID");
        ensure!((1..=255).contains(&t.process.len()) && !t.process.starts_with('-') &&
            t.process.trim()==t.process && !t.process.contains(['/', '\\']) &&
            !t.process.chars().any(char::is_control), "Invalid process");
    }
    Ok(list)
}

fn list(root:&Path, source:&str)->Result<Value>{
    let dir=root.join(if source=="time-profiler" {"apple-cpu"} else {"android-cpu"}).join(source);
    let mut rows=vec![];
    if dir.exists(){
        for entry in fs::read_dir(dir)? {
            let entry=entry?;
            let id=entry.file_name();
            let id=id.to_string_lossy();
            if id.len()!=32 || !id.bytes().all(|b|b.is_ascii_hexdigit()) || !entry.file_type()?.is_dir(){continue}
            let record:Value=serde_json::from_slice(&fs::read(entry.path().join("record.json"))?)?;
            ensure!(record["source"]==source && record["id"]==id.as_ref(),"Invalid CPU record");
            rows.push(record);
        }
    }
    rows.sort_by(|a,b|b["imported_at_utc"].as_str().cmp(&a["imported_at_utc"].as_str()));
    Ok(json!({"items":rows}))
}

pub(super) fn serve(req:&HttpRequest,state:&SharedAppState)->Result<(&'static str,Vec<u8>)>{
    ensure!(state.listener_addr.ip().is_loopback(),"Platform CPU requires loopback");
    let root=&state.repo.root_dir;
    let source=req.query.get("source").context("Missing source")?.as_str();
    ensure!(matches!(source,"simpleperf"|"system-trace"|"time-profiler"),"Invalid source");
    let mut q=json!({"source":source,"data_dir":root});
    if req.method=="POST" {
        let host=req.headers.get("host").context("Missing Host")?;
        ensure!(req.headers.get("origin")==Some(&format!("http://{host}")),"Expected same origin");
    }
    let result=match (req.method.as_str(),req.path.as_str()){
        ("GET","/api/platform-cpu/list")=>list(root,source)?,
        ("GET","/api/platform-cpu/report")=>{
            q["action"]=json!("report");
            q["id"]=json!(req.query.get("id").context("Missing id")?);
            q["paths"]=json!(true);
            for key in ["start_ns","end_ns","tid","utid"]{
                if let Some(v)=req.query.get(key){q[key]=json!(v.parse::<u64>()?);}
            }
            execute(&q)?
        }
        ("POST","/api/platform-cpu/import")=>{
            let name=req.query.get("name").context("Missing filename")?;
            ensure!(!req.body.is_empty() && name.len()<=255 && !name.contains(['/', '\\']) &&
                Path::new(name).file_name().is_some() && !name.chars().any(char::is_control),"Invalid upload");
            let stage=root.join(format!(".cpu-{}",job_id()));
            fs::create_dir(&stage)?;
            let file=stage.join(name);
            q["action"]=json!("import");
            q["file"]=json!(file);
            let result=fs::write(&file,&req.body).map_err(anyhow::Error::from).and_then(|_|execute(&q));
            fs::remove_dir_all(stage)?;
            result?
        }
        ("GET","/api/platform-cpu/targets") if source=="time-profiler"=>json!({"targets":targets(root)?}),
        ("POST","/api/platform-cpu/capture") if source=="time-profiler"=>{
            #[derive(Deserialize)]
            struct Capture {target:Target,seconds:u32}
            let request:Capture=serde_json::from_slice(&req.body)?;
            ensure!((1..=120).contains(&request.seconds),"Expected 1–120 seconds");
            let target=request.target;
            ensure!(targets(root)?.contains(&target),"Target is not authorized");
            let device=if target.udid=="macos"{"macos:local".to_owned()} else {format!("ios:{}",target.udid.to_ascii_lowercase())};
            let lease=state.reserve(device,&target.process,"Time Profiler",None)?;
            lease.phase("xctrace 采集与解析");
            q["target"]=json!(target);
            q["seconds"]=json!(request.seconds);
            q["action"]=json!("capture");
            execute(&q)?
        }
        _=>bail!("Invalid CPU operation"),
    };
    json_ok(&result)
}
