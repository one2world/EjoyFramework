//! Local job registry plus a host-wide, per-user device lock.
use super::{memgraph_capture::State, SharedAppState, TargetEndpoint};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use unity_asset_tracker::{AgentTraceState, ConnectedLifetimeAgent, LifetimeTraceStore};

#[derive(Default)]
pub(super) struct Registry {
    active: HashMap<String, Value>,
    // Completed worker replies stay addressable by the original job, never by "latest".
    workers: VecDeque<(String, String, State)>,
}

pub(super) struct Lease {
    _device_lock: profiler_transport::device_lock::DeviceLock,
    registry: Arc<Mutex<Registry>>,
    device: String,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.registry.lock().unwrap().active.remove(&self.device);
    }
}

impl Lease {
    pub(super) fn phase(&self, message: &str) {
        if let Some(row) = self.registry.lock().unwrap().active.get_mut(&self.device) {
            row["phase"] = json!(message);
        }
    }
    pub(super) fn worker(&self, kind: &str, id: &str, state: State) {
        let mut reg = self.registry.lock().unwrap();
        reg.active.get_mut(&self.device).unwrap()["job"] = json!(id);
        reg.workers.push_back((kind.into(), id.into(), state));
        while reg.workers.len() > 64 {
            let Some(i) = reg.workers.iter().position(|(_,key,_)|
                !reg.active.values().any(|row| row["job"]==*key)) else { break };
            reg.workers.remove(i);
        }
    }
}

fn sdk_platform(agent: &ConnectedLifetimeAgent) -> &'static str {
    match agent.platform.to_lowercase().as_str() {
        "android" => "android",
        "ios" | "iphoneplayer" | "iphone" => "ios",
        _ => "unknown",
    }
}

fn sdk_busy(a: &ConnectedLifetimeAgent) -> bool {
    a.online() && matches!(a.agent_state,AgentTraceState::Starting|AgentTraceState::Recording|
        AgentTraceState::Stopping|AgentTraceState::Flushing)
}

// Legacy SDK heartbeats have no USB serial. Never infer a physical device from a project name.
fn may_overlap(a: &ConnectedLifetimeAgent, device: &str) -> bool {
    let platform=sdk_platform(a);
    platform=="unknown" || device.starts_with("tcp:") || device.split_once(':').is_some_and(|(p,_)|p==platform)
}

fn conflict(row:&Value) -> anyhow::Error {
    anyhow::anyhow!("{} 正由 {} 占用 · {} · {}。请等待任务结束或在任务状态中查看。",
        row["device"].as_str().unwrap_or_default(),row["kind"].as_str().unwrap_or_default(),
        row["app"].as_str().unwrap_or_default(),row["phase"].as_str().unwrap_or_default())
}

impl SharedAppState {
    pub(super) fn reserve(&self, device:String, app:&str, kind:&str, job:Option<&str>) -> Result<Lease> {
        // Lock order: SDK state, then registry. Neither lock spans device I/O.
        let sdk=self.lifetime_store.lock().unwrap();
        if let Some(a)=sdk.agents.values().find(|a|sdk_busy(a)&&may_overlap(a,&device)){
            bail!("Asset Lifetime 正在运行 · {} · {}。SDK 未提供设备序列号，无法排除冲突",a.project,a.process_id);
        }
        let mut reg=self.operations.lock().unwrap();
        if let Some(row)=reg.active.get(&device){return Err(conflict(row))}
        let lock=profiler_transport::device_lock::DeviceLock::acquire(&device,app,kind,job)?;
        reg.active.insert(device.clone(),json!({"device":device,"app":app,"kind":kind,
            "job":job,"phase":"连接与校验","since":chrono::Utc::now()}));
        Ok(Lease{_device_lock:lock,device,registry:self.operations.clone()})
    }

    pub(super) fn unity_lease(&self, endpoint:&TargetEndpoint, kind:&str, job:Option<&str>)->Result<Lease>{
        let (device,app)=profiler_transport::device_lock::identity(endpoint)?;
        self.reserve(device,&app,kind,job)
    }

    pub(super) fn app_lease(&self,target:&Value,kind:&str)->Result<Lease>{
        if let Some(id)=target["udid"].as_str(){
            ensure!(target.get("serial").is_none(),"平台标识冲突");
            self.reserve(format!("ios:{}",id.to_ascii_lowercase()),target["bundle"].as_str().context("缺少 bundle")?,kind,None)
        }else{
            let serial=target["serial"].as_str().context("缺少设备序列号")?;
            self.reserve(format!("android:{serial}"),target["package"].as_str().unwrap_or("UP Allocation Probe"),kind,None)
        }
    }

    pub(super) fn check_sdk_start(&self, store:&LifetimeTraceStore, pid:&str)->Result<()>{
        let agent=store.agents.get(pid).context("SDK 进程已离线")?;
        if let Some(row)=self.operations.lock().unwrap().active.iter().find(|(key,_)|may_overlap(agent,key)).map(|(_,row)|row){
            return Err(conflict(row));
        }
        Ok(())
    }

    pub(super) fn worker(&self,kind:&str,id:&str)->Result<State>{
        self.operations.lock().unwrap().workers.iter()
            .find(|(k,key,_)|k==kind && key==id).map(|(_,_,s)|s.clone()).context("作业已失效，未操作其他任务")
    }

    pub(super) fn operation_list(&self)->Value{
        let mut rows={
            let store=self.lifetime_store.lock().unwrap();
            let registry=self.operations.lock().unwrap();
            let mut rows=registry.active.values().cloned().collect::<Vec<_>>();
            for a in store.agents.values().filter(|a|sdk_busy(a)){
                rows.push(json!({"kind":"Asset Lifetime","device":format!("{} · SDK {}",a.platform,a.process_id),
                    "app":a.project,"phase":format!("{:?}",a.agent_state),"job":a.active_session_id}));
            }
            rows
        };
        for r in &mut rows {
            let Some(id)=r["job"].as_str() else {continue};
            if let Ok(worker)=self.worker(r["kind"].as_str().unwrap_or_default(),id){
                let w=worker.lock().unwrap();
                r["phase"]=w["message"].clone();
                r["cancel"]=json!(w["running"]==true && w["cancel"]!=true && w["cancellable"]==true);
            }else if let Some(job)=self.live_jobs.lock().unwrap().get(id).and_then(std::sync::Weak::upgrade){
                let stopping=job.stop.load(std::sync::atomic::Ordering::Relaxed);
                let bytes=job.progress.lock().unwrap().0;
                if stopping {r["phase"]=json!("正在停止并保存");}
                else if bytes>0 {r["phase"]=json!(format!("已接收 {bytes} B"));}
                r["cancel"]=json!(r["kind"]=="CPU Profiler" && job.stoppable.load(std::sync::atomic::Ordering::Acquire) && !stopping);
            }
        }
        rows.sort_by_key(|row|row["device"].as_str().unwrap_or_default().to_owned());
        json!({"active":rows})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{operation_fixture,parse_endpoint_spec,LiveJob};
    fn fixture() -> (SharedAppState,std::path::PathBuf) {
        let dir=std::env::temp_dir().join(format!("up-ops-{}",crate::memgraph_capture::job_id()));
        (operation_fixture(&dir),dir)
    }
    #[test]
    fn multi_tab_and_device_isolation(){
        let (app,dir)=fixture();
        let a=parse_endpoint_spec("android:first:Unity-com.example.demo").unwrap();
        let first=app.unity_lease(&a,"CPU Profiler",None).unwrap();
        let other=json!({"serial":"first","package":"com.other.demo"});
        assert!(app.app_lease(&other,"启动").err().unwrap().to_string().contains("CPU Profiler"));
        let second=app.app_lease(&json!({"serial":"second","package":"com.example.demo"}),"Android Malloc Stack Log").unwrap();
        assert_eq!(app.operation_list()["active"].as_array().unwrap().len(),2);
        drop(first);
        let _new=app.app_lease(&other,"启动").unwrap();
        drop(second);
        assert_eq!(app.operation_list()["active"][0]["device"],"android:first");
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn delayed_completion_and_old_cancellation_cannot_mutate_replacement(){
        let (app,dir)=fixture();
        let target=json!({"udid":"ABCD1234","bundle":"com.example.app"});
        let kind="iOS Malloc Stack Log";
        let lease=app.app_lease(&target,kind).unwrap();
        let old=State::default();
        lease.worker(kind,"old",old.clone());
        assert!(app.unity_lease(&parse_endpoint_spec("ios:abcd1234").unwrap(),"Memory Snapshot",None).is_err());
        drop(lease);
        let next=app.app_lease(&target,kind).unwrap();
        let current=Arc::new(Mutex::new(json!({"job":"new","running":true})));
        next.worker(kind,"new",current.clone());
        *app.worker(kind,"old").unwrap().lock().unwrap()=json!({"running":false,"cancel":true,"id":"late"});
        assert_eq!(app.operation_list()["active"][0]["job"],"new");
        assert_eq!(*current.lock().unwrap(),json!({"job":"new","running":true}));
        assert!(app.worker("Android Malloc Stack Log","new").is_err());
        let token=Some("a".repeat(32));
        drop(LiveJob::register(&app,token.clone()).unwrap());
        assert!(LiveJob::register(&app,token).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn expired_sdk_commands_do_not_transfer_to_reconnected_process(){
        let (app,dir)=fixture();
        let hb:ConnectedLifetimeAgent=serde_json::from_value(json!({"process_id":"P","project":"Test","build_id":"build","platform":"Android","catalog_revision":"1","sync_prerequisite":"VerifiedSync"})).unwrap();
        let android=json!({"serial":"sdk-check","package":"com.example.app"});
        let launch=app.app_lease(&android,"启动").unwrap();
        {
            let mut sdk=app.lifetime_store.lock().unwrap();
            sdk.register_or_heartbeat(hb.clone());
            assert!(app.check_sdk_start(&sdk,"P").is_err());
            drop(launch);
            sdk.request_start_trace("P","cmd","sid","test").unwrap();
            sdk.register_or_heartbeat(hb.clone());
        }
        assert!(app.app_lease(&android,"启动").is_err());
        assert!(app.app_lease(&json!({"udid":"abc12345","bundle":"com.example.app"}),"启动").is_ok());
        {
            let mut sdk=app.lifetime_store.lock().unwrap();
            sdk.agents.get_mut("P").unwrap().last_heartbeat_utc-=chrono::Duration::seconds(30);
            sdk.register_or_heartbeat(hb);
            assert!(sdk.take_pending_commands("P").is_empty());
        }
        assert!(app.app_lease(&android,"启动").is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn process_exclusion() {
        use profiler_transport::device_lock::claim_capture;
        use std::{process::Command, time::Duration};
        let actor = "UPROF_TEST_LOCK_CHILD";
        if let Some(path) = std::env::var_os(actor) {
            let serial = std::env::var("UPROF_TEST_SERIAL").unwrap();
            let endpoint = parse_endpoint_spec(&format!("android:{serial}:Unity-com.example.demo")).unwrap();
            let _guard = claim_capture(endpoint, "CLI test").unwrap();
            std::fs::write(path, b"held").unwrap();
            std::thread::sleep(Duration::from_secs(15));
            return;
        }
        let (app, dir) = fixture();
        let ready = dir.join("ready");
        let serial = format!("sim-{}", std::process::id());
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "operations::tests::process_exclusion"])
            .env(actor, &ready).env("UPROF_TEST_SERIAL", &serial)
            .spawn().unwrap();
        for _ in 0..500 {
            if ready.exists() { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready.exists());
        let target = json!({"serial":serial,"package":"com.other.demo"});
        let conflict = app.app_lease(&target, "launch").err().unwrap();
        assert!(conflict.to_string().contains("CLI test"));
        let _parallel = app.app_lease(&json!({"serial":format!("{serial}-2")}), "capture").unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let _recovered = app.app_lease(&target, "launch").unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
