//! Only reachable through the loopback listener and same-origin web UI.
//! Device/app pairs are authorized by a local file, never by a browser-supplied command.
use super::{json_ok, HttpRequest, memgraph::xtool};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Target {
    udid: String,
    bundle: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    target: Target,
    confirm_launch: bool,
    timeout_secs: Option<u64>,
}
pub(super) type State = Arc<Mutex<Value>>;

fn python() -> Command {
    Command::new(std::env::var_os("UPROF_PYTHON").unwrap_or_else(||
        if cfg!(windows) { "python".into() } else { "python3".into() }))
}

fn helper(name:&str) -> Result<std::path::PathBuf> {
    if let Some(dir)=std::env::var_os("UPROF_MEMGRAPH_TOOLS") {
        return Ok(Path::new(&dir).join(name));
    }
    let exe=std::env::current_exe()?;
    let beside=exe.parent().context("Missing executable directory")?.join("tools/memgraph").join(name);
    if beside.is_file() {return Ok(beside);}
    Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/memgraph").join(name))
}

fn feed(child:&mut std::process::Child, bytes:&[u8]) -> Result<()> {
    use std::io::Write;
    if let Err(err)=child.stdin.take().context("Missing child stdin")?.write_all(bytes) {
        let _=child.kill();
        let _=child.wait();
        return Err(err.into());
    }
    Ok(())
}

fn installed_apps(udid: &str) -> Result<Value> {
    // Keep the inventory private. Only allow-listed exact pairs leave the server.
    let output = python()
        .args(["-I", "-B", "-c", r#"
import subprocess, json, sys
data=json.loads(subprocess.check_output(["pymobiledevice3","apps","list","--udid",sys.argv[1],"--type","User"],timeout=20))
print(json.dumps([k for k,v in data.items() if v.get("CFBundleIdentifier")==k]))
"#, udid]).output()?;
    ensure!(output.status.success(), "无法核实 iOS 已安装 App，请检查 pymobiledevice3、设备解锁和 USB 信任");
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn configured_targets(bytes: &[u8]) -> Result<(Vec<Target>,usize)> {
    let entries: Vec<Value> = serde_json::from_slice(bytes)?;
    let total = entries.len();
    let targets: Vec<Target> = entries.into_iter()
        .filter_map(|entry|serde_json::from_value::<Target>(entry).ok())
        .filter(|t| t.udid.len() >= 8
            && t.udid.len() <= 64
            && t.udid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
            && !t.udid.starts_with('-')
            && t.bundle.len() <= 255
            && t.bundle.contains('.')
            && t.bundle.split('.').all(|part| !part.is_empty()
                && !part.starts_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')))
        .collect();
    let invalid=total-targets.len();
    Ok((targets,invalid))
}

fn authorized(root: &Path) -> Result<Vec<Target>> {
    Ok(inventory(root)?.0)
}

fn inventory(root: &Path) -> Result<(Vec<Target>,usize)> {
    let cfg = root.join("memgraph-devices.json");
    if !cfg.exists() { return Ok((vec![],0)); }
    let (mut targets,invalid)=configured_targets(&fs::read(cfg)?)?;
    if targets.is_empty() { return Ok((targets,invalid)); }
    let devices = profiler_transport::usbmuxd_list_devices()
        .map_err(|_| anyhow::anyhow!("无法读取本机 USB 设备，请确认设备信任状态"))?;
    targets.retain(|t| devices.iter().any(|d| d.is_usb() && d.serial.eq_ignore_ascii_case(&t.udid)));
    let mut installed = std::collections::HashMap::new();
    let mut unavailable = None;
    for t in &targets {
        installed.entry(t.udid.clone()).or_insert_with(|| match installed_apps(&t.udid) {
            Ok(ids) => ids,
            Err(err) => {
                unavailable = Some(err);
                Value::Null
            }
        });
    }
    targets.retain(|t| installed[&t.udid].as_array().is_some_and(|ids| ids.iter().any(|id| id == &t.bundle)));
    if targets.is_empty() {
        if let Some(err) = unavailable { return Err(err); }
    }
    Ok((targets,invalid))
}
pub(super) fn job_id() -> String {
    static SEQUENCE:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
    let seq=SEQUENCE.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
    format!("{}-{}{seq:020}",std::process::id(),chrono::Utc::now().timestamp_nanos_opt().unwrap())
}
fn require_job(body: &[u8], active: &Value) -> Result<()> {
    let request: Value=serde_json::from_slice(body)?;
    ensure!(active["job"].is_string() && request["job"]==active["job"], "作业已更换，未取消其他采集");
    Ok(())
}
fn publish_job(state:&State, mut result:Value) {
    let mut current=state.lock().unwrap();
    result["job"]=current["job"].clone();
    result["target"]=current["target"].clone();
    *current=result;
}

fn execute(root: &Path, target: Target, timeout_secs: u64, state: &State) -> Result<Value> {
    ensure!(authorized(root)?.contains(&target), "原 iPhone 目标已离线或不再授权，未启动");
    ensure!(state.lock().unwrap()["cancel"]!=true, "已取消");
    let dir = root.join("memgraphs");
    fs::create_dir_all(&dir)?;
    let file = dir.join(format!(
        "capture-{}-{}.memgraph",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let log = file.with_extension("log");
    let mut child = Command::new(xtool("xmsl-collector")?)
        .args([
            "--dvt",
            "--udid",
            &target.udid,
            "--bundle",
            &target.bundle,
            "--out",
        ])
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log)?)
        .spawn()
        .context("无法启动 xmsl-collector")?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                let message = fs::read_to_string(&log).unwrap_or_default();
                if message.contains("InvalidService") {
                    anyhow::bail!("iPhone 的 DVT 开发服务不可用 (InvalidService)。请解锁并重新连接，在 Xcode 中确认设备已准备好，再刷新设备。");
                }
            }
            ensure!(status.success(), "XTools 采集失败 ({status})，请检查设备解锁与 DVT 服务。本机日志 {}", log.file_name().unwrap().to_string_lossy());
            break;
        }
        if state.lock().unwrap()["cancel"]==true {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("已取消本机采集，目标 App 启动状态保持不变");
        }
        if start.elapsed() > Duration::from_secs(timeout_secs) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("采集超时，已停止本机采集器");
        }
        thread::sleep(Duration::from_millis(300));
    }
    {
        let mut current=state.lock().unwrap();
        ensure!(current["cancel"]!=true,"已取消，未导入采集文件");
        current["cancellable"]=json!(false);
        current["message"]=json!("已导出，正在解析与入库");
    }
    let data = fs::read(&file).context("采集器未输出 .memgraph")?;
    let result = super::memgraph::import(&dir, &data, file.file_name().and_then(|s|s.to_str()), None)?;
    let _ = fs::remove_file(file);
    Ok(json!({"running":false,"message":"已入库","id":result["id"]}))
}
fn system_job(root: &Path, body: &[u8], state: &State, script: &Path) -> Result<Value> {
    use std::io::{BufRead, BufReader};
    let mut child = python().arg("-B").arg(script).arg(root).arg("start")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    feed(&mut child,body)?;
    let mut last = String::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        last = match line {
            Ok(text)=>text,
            Err(err)=>{ let _=child.kill(); let _=child.wait(); return Err(err.into()); }
        };
        if !last.starts_with("id=") {
            let mut job=state.lock().unwrap();
            if last=="写入本机归档" { job["cancellable"]=json!(false); }
            job["message"]=json!(last);
        }
    }
    let status = child.wait()?;
    if !status.success() && last.starts_with("已取消") {
        return Ok(json!({"running":false,"cancelled":true,"message":last}));
    }
    ensure!(status.success(), "采集失败 · {}", last);
    let id = last.strip_prefix("id=").context("缺少新报告 ID")?;
    ensure!(id.len()==64 && id.bytes().all(|b|b.is_ascii_hexdigit()),"无效报告 ID");
    Ok(json!({"running":false,"message":"系统映射与计账区间已入库","id":id}))
}

fn status(app:&super::SharedAppState,kind:&str,req:&HttpRequest)->Result<(&'static str,Vec<u8>)>{
    let Some(id)=req.query.get("job") else {return json_ok(&json!({"running":false}))};
    let worker=app.worker(kind,id)?;
    let result=worker.lock().unwrap().clone();
    json_ok(&result)
}
fn cancel_target(app:&super::SharedAppState,kind:&str,req:&HttpRequest)->Result<State>{
    let body:Value=serde_json::from_slice(&req.body)?;
    app.worker(kind,body["job"].as_str().context("缺少作业标识")?)
}

pub(super) fn serve(
    req: &HttpRequest,
    root: &Path,
    app: &super::SharedAppState,
    addr: std::net::SocketAddr,
) -> Result<(&'static str, Vec<u8>)> {
    ensure!(addr.ip().is_loopback(), "采集仅允许本机回环监听");
    let host = req.headers.get("host").context("Missing host")?;
    ensure!(
        host == &addr.to_string() || host == &format!("localhost:{}", addr.port()),
        "仅允许本机工作台"
    );
    ensure!(
        req.headers
            .get("sec-fetch-site")
            .is_some_and(|v| v == "same-origin"),
        "仅允许同源请求"
    );
    if req.method == "POST" && req.path == "/api/memgraph/capture/unity-launch" {
        ensure!(req.headers.get("origin") == Some(&format!("http://{host}")), "仅允许同源请求");
        let selected: Value = serde_json::from_slice(&req.body)?;
        let _lease = app.app_lease(&selected,"启动 Unity App")?;
        if selected.get("udid").is_some() {
            let target: Target = serde_json::from_value(selected.clone())?;
            ensure!(authorized(root)?.contains(&target), "iPhone 或 App 未授权");
        }
        let script = helper("unity_launch.py")?;
        let mut child = python().arg("-B").arg(script).arg(root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        feed(&mut child,&req.body)?;
        let out = child.wait_with_output()?;
        ensure!(out.status.success(), "启动助手失败");
        let result: Value = serde_json::from_slice(&out.stdout)?;
        if let Some(reason) = result["error"].as_str() { anyhow::bail!("{}",reason); }
        return json_ok(&result);
    }
    if let Some(action) = req.path.strip_prefix("/api/memgraph/capture/android/") {
        let script = helper("sysfirst.py")?;
        if req.method=="GET" && action=="status" {
            return status(app,"Android Malloc Stack Log",req);
        }
        if req.method=="POST" && matches!(action,"system"|"cancel") {
            ensure!(req.headers.get("origin")==Some(&format!("http://{host}")), "仅允许同源请求");
            if action=="cancel" {
                let system=cancel_target(app,"Android Malloc Stack Log",req)?;
                let mut guard=system.lock().unwrap();
                ensure!(guard["running"]==true && guard["cancellable"]==true,"当前无可取消的采集");
                require_job(&req.body,&guard)?;
                fs::write(root.join(format!(".sysfirst-cancel-{}",guard["job"].as_str().unwrap())),b"cancel")?;
                guard["cancel"]=json!(true);
                guard["message"]=json!("正在取消，等待观察器退出");
                return json_ok(&*guard);
            }

            let mut input:Value=serde_json::from_slice(&req.body)?;
            ensure!(input["confirm"]==true && input["cold"]==true && root.join("sysfirst.json").is_file(),"需确认冷启动");

            let kind="Android Malloc Stack Log";
            let lease=app.app_lease(&input["target"],kind)?;
            let system=State::default();
            let mut guard=system.lock().unwrap();
            let id=job_id();
            lease.worker(kind,&id,system.clone());
            input["job"]=json!(id);
            *guard=json!({"job":input["job"],"target":input["target"],"running":true,"cancellable":true,"message":"正在核实授权目标"});
            let (body,root,handle)=(serde_json::to_vec(&input)?,root.to_owned(),system.clone());
            thread::spawn(move || {
                let _lease = lease;
                let result=system_job(&root,&body,&handle,&script)
                    .unwrap_or_else(|e|json!({"running":false,"message":e.to_string()}));
                publish_job(&handle,result);
                if let Some(id)=input["job"].as_str() {
                    let _=fs::remove_file(root.join(format!(".sysfirst-cancel-{id}")));
                }
            });
            return json_ok(&*guard);
        }
        ensure!(matches!((req.method.as_str(), action), ("GET","targets") | ("POST","start"|"import")), "未知操作");
        if action != "targets" {
            ensure!(req.headers.get("origin")==Some(&format!("http://{host}")), "仅允许同源请求");
        }
        let _lease = if action=="start" {
            let input:Value=serde_json::from_slice(&req.body)?;
            let lease=app.app_lease(&input["target"],"Android Malloc Stack Log")?;
            lease.phase("采集与入库");
            Some(lease)
        } else {None};
        let captured = req.query.get("captured_at_utc")
            .map(|v| v.parse::<chrono::DateTime<chrono::Utc>>()).transpose()?
            .map(|v| v.to_rfc3339()).unwrap_or_default();
        let mut child=python().arg("-B").arg(helper("android_api.py")?)
            .arg(root).arg(action)
            .arg(req.query.get("filename").map(String::as_str).unwrap_or(""))
            .arg(captured)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        feed(&mut child,&req.body)?;
        let output=child.wait_with_output()?;
        ensure!(output.status.success(),"Android 采集适配器运行失败");
        let value: Value=serde_json::from_slice(&output.stdout)?;
        if let Some(err)=value["error"].as_str(){anyhow::bail!("{}",err)}
        return json_ok(&value);
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/memgraph/capture/status") => status(app,"iOS Malloc Stack Log",req),
        ("GET", "/api/memgraph/capture/targets") => {
            let installed = xtool("xmsl-collector")?.is_file()
                && xtool("up-memgraph-export")?.is_file();
            let (targets,invalid)=inventory(root)?;
            json_ok(&json!({"installed":installed,"targets":targets,"invalid":invalid}))
        }
        ("POST", "/api/memgraph/capture/cancel") => {
            ensure!(req.headers.get("origin")==Some(&format!("http://{host}")), "需要本机来源");
            let state=cancel_target(app,"iOS Malloc Stack Log",req)?;
            let mut job=state.lock().unwrap();
            ensure!(job["running"]==true && job["cancellable"]==true,"当前无可取消的采集");
            require_job(&req.body,&job)?;
            job["cancel"]=json!(true);
            job["message"]=json!("正在取消…");
            json_ok(&*job)
        }
        ("POST", "/api/memgraph/capture/start") => {
            ensure!(
                req.headers.get("origin") == Some(&format!("http://{host}")),
                "需要本机来源"
            );
            let request: Request = serde_json::from_slice(&req.body)?;
            let timeout_secs = request.timeout_secs.unwrap_or(180);
            ensure!((30..=900).contains(&timeout_secs), "采集超时需在 30 至 900 秒之间");
            ensure!(request.confirm_launch, "必须明确同意启动或重启 App");
            let kind="iOS Malloc Stack Log";
            let lease=app.app_lease(&json!(request.target),kind)?;
            ensure!(
                authorized(root)?.contains(&request.target),
                "设备或 App 未授权"
            );
            ensure!(
                xtool("xmsl-collector")?.is_file()
                    && xtool("up-memgraph-export")?.is_file(),
                "采集器或解析器未部署"
            );
            let state=State::default();
            let mut guard=state.lock().unwrap();
            let id=job_id();
            lease.worker(kind,&id,state.clone());
            *guard = json!({"job":id,"target":request.target,"running":true,"cancellable":true,"message":"正在用 MallocStackLogging=1 启动 App 并采集 Memory Graph"});
            let root = root.to_owned();
            let handle = state.clone();
            thread::spawn(move || {
                let _lease = lease;
                let result = execute(&root, request.target, timeout_secs, &handle)
                    .unwrap_or_else(|e| json!({"running":false,"message":e.to_string()}));
                publish_job(&handle,result);
            });
            json_ok(&*guard)
        }
        _ => anyhow::bail!("未知采集操作"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_requires_loopback_origin_and_explicit_confirmation() {
        let mut req=HttpRequest{method:"POST".into(),path:"/api/memgraph/capture/start".into(),query:Default::default(),
            headers:Default::default(),body:br#"{"confirm_launch":false,"target":{"udid":"12345678","bundle":"com.example.app"}}"#.to_vec()};
        let dir=std::env::temp_dir().join(job_id());
        let job = crate::operation_fixture(&dir);
        let check = |r: &HttpRequest, addr: &str| {
            serve(r, Path::new("."), &job, addr.parse().unwrap())
                .unwrap_err()
                .to_string()
        };
        assert!(check(&req, "0.0.0.0:8000").contains("回环"));
        req.headers.insert("host".into(), "127.0.0.1:8000".into());
        req.headers
            .insert("sec-fetch-site".into(), "same-origin".into());
        assert!(check(&req, "127.0.0.1:8000").contains("来源"));
        req.headers
            .insert("origin".into(), "http://127.0.0.1:8000".into());
        assert!(check(&req, "127.0.0.1:8000").contains("明确同意"));
        assert_eq!(job.operation_list()["active"],json!([]));
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn stale_cancellation_cannot_stop_replacement() {
    let active=json!({"job":"new","running":true});
    assert!(require_job(br#"{"job":"old"}"#,&active).is_err());
    assert!(require_job(b"{}",&active).is_err());
    assert!(require_job(br#"{"job":"new"}"#,&active).is_ok());
}

#[test]
fn queued_ios_target_removed_before_dispatch() {
    // Model the time between successful selection and consumption of a queued request.
    // Missing allow-list fails before enumeration, file creation or XTools launch.
    let dir = std::env::temp_dir().join(format!("profiler-absent-{}", job_id()));
    let target = Target { udid:"12345678".into(), bundle:"com.example.dev".into() };
    let err = execute(&dir, target, 180, &State::default()).unwrap_err();
    assert!(err.to_string().contains("未启动"));
    assert!(!dir.exists());
}

#[test]
fn ios_bad_entries_do_not_grant_access_or_hide_other_targets() {
    let (targets,bad)=configured_targets(br#"[null,{"udid":"-bad","bundle":"bad"},
        {"udid":"ABCD1234","bundle":"com.example.dev"},
        {"udid":"ABCD1234","bundle":"com.example.other","extra":1}]"#).unwrap();
    assert_eq!(bad,3);
    assert_eq!(targets.len(),1);
    assert_eq!(targets[0].bundle,"com.example.dev");
    assert!(configured_targets(b"{").is_err());
}
