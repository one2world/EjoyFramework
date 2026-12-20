mod cpu_budget_api;
mod cpu_compare_api;
mod omem_workbench_api;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use unity_analysis::cpu_analysis::{
    analyze_cpu_deep, build_sandwich_view_scoped, build_timeline_swimlanes, detail_flame,
    detail_marker_series, detail_path_metadata, detail_sample_metadata, detail_threads, CpuQueryFilter,
};
use unity_analysis::diff::compare_snapshots;
use unity_analysis::export::build_treemap_data;
use unity_analysis::multi_compare::{
    build_omem_diff_treemap, build_snap_diff_treemap, compare_cpu_sessions,
    detect_scene_unload_leaks_omem, detect_scene_unload_leaks_snap,
};
use unity_analysis::object_memory::{diff_object_memory, ObjectMemorySnapshot};
use unity_analysis::profiler::{analyze_cpu_profile_frames, CpuProfileSession};
use unity_analysis::snap_deep::{
    audit_memory_waste, build_object_memory_deep_report, build_virtual_memory_map,
    compute_merged_backtraces, execute_snap_query, inspect_object_memory_entry,
    search_object_memory_entries_scoped,
};
use unity_analysis::store::{
    compute_format_trends, compute_historical_trends, evaluate_budget_gate, IngestMetaInput,
    PerformanceBudget, SessionFilter, UmpRepository,
};
use unity_analysis::AnalyzedSnapshot;
use unity_asset_tracker::{
    analyze_preloads, build_boss_battle_verification_session, compare_lifetime_sessions,
    export_diagnostics_csv, query_asset_detail, query_assets, query_bundles, query_overview,
    query_owners, run_diagnostics, simulate_release, ConnectedLifetimeAgent, Id64,
    LifetimeTraceStore, LoadedLifetimeSession, TraceEvent,
};
use profiler_transport::{
    capture_object_memory_from_endpoint, capture_profiler_from_endpoint,
    capture_snapshot_from_endpoint, discover_unity_players, discover_usb_unity_targets,
    CaptureOptions, ObjectMemoryCaptureOptions, ProfilerCaptureOptions, TargetEndpoint,
    UsbPlatform,
};

const INDEX_HTML: &str = include_str!("../assets/index.html");
const STYLES_CSS: &str = include_str!("../assets/styles.css");
const APP_JS: &str = include_str!("../assets/app.js");

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub data_dir: PathBuf,
    pub auto_scan_dir: Option<PathBuf>,
    pub max_cached_artifacts: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:8080".parse().unwrap(),
            data_dir: PathBuf::from(".unity-profiler"),
            auto_scan_dir: None,
            max_cached_artifacts: 8,
        }
    }
}

enum CachedArtifact {
    Snap(Arc<AnalyzedSnapshot>),
    Omem(Arc<ObjectMemorySnapshot>),
    Raw(Arc<CpuProfileSession>),
}

struct LruCacheState {
    max_entries: usize,
    order: VecDeque<String>,
    map: HashMap<String, CachedArtifact>,
}

impl LruCacheState {
    fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(2),
            order: VecDeque::new(),
            map: HashMap::new(),
        }
    }

    fn get(&mut self, id: &str) -> Option<CachedArtifact> {
        let val = self.map.get(id).map(|v| match v {
            CachedArtifact::Snap(s) => CachedArtifact::Snap(Arc::clone(s)),
            CachedArtifact::Omem(o) => CachedArtifact::Omem(Arc::clone(o)),
            CachedArtifact::Raw(r) => CachedArtifact::Raw(Arc::clone(r)),
        })?;
        self.order.retain(|k| k != id);
        self.order.push_back(id.to_string());
        Some(val)
    }

    fn insert(&mut self, id: String, val: CachedArtifact) {
        if self.map.contains_key(&id) {
            self.order.retain(|k| k != &id);
        } else if self.map.len() >= self.max_entries {
            if let Some(evict) = self.order.pop_front() {
                self.map.remove(&evict);
            }
        }
        self.order.push_back(id.clone());
        self.map.insert(id, val);
    }
}

struct SharedAppState {
    repo: UmpRepository,
    auto_scan_dir: Option<PathBuf>,
    cache: Mutex<LruCacheState>,
    lifetime_store: Mutex<LifetimeTraceStore>,
    lifetime_cache: Mutex<HashMap<String, (u64, Arc<LoadedLifetimeSession>)>>,
}

impl SharedAppState {
    fn load_lifetime_session(&self, session_id: &str) -> Result<Arc<LoadedLifetimeSession>> {
        let store_guard = self.lifetime_store.lock().unwrap();
        let loaded = store_guard.load_session(session_id)?;
        drop(store_guard);
        let rev = loaded.manifest.data_revision;
        let mut c = self.lifetime_cache.lock().unwrap();
        if let Some((cached_rev, arc_s)) = c.get(session_id) {
            if *cached_rev == rev {
                return Ok(Arc::clone(arc_s));
            }
        }
        let arc = Arc::new(loaded);
        c.insert(session_id.to_string(), (rev, Arc::clone(&arc)));
        Ok(arc)
    }

    fn load_snap(&self, artifact_id: &str) -> Result<Arc<AnalyzedSnapshot>> {
        if let Some(CachedArtifact::Snap(s)) = self.cache.lock().unwrap().get(artifact_id) {
            return Ok(s);
        }
        let (_, path) = self.repo.resolve_artifact_blob(artifact_id)?;
        let parsed = Arc::new(AnalyzedSnapshot::open(&path)?);
        self.cache
            .lock()
            .unwrap()
            .insert(artifact_id.to_string(), CachedArtifact::Snap(Arc::clone(&parsed)));
        Ok(parsed)
    }

    fn load_omem(&self, artifact_id: &str) -> Result<Arc<ObjectMemorySnapshot>> {
        if let Some(CachedArtifact::Omem(o)) = self.cache.lock().unwrap().get(artifact_id) {
            return Ok(o);
        }
        let (_, path) = self.repo.resolve_artifact_blob(artifact_id)?;
        let parsed = Arc::new(ObjectMemorySnapshot::load_file(&path)?);
        self.cache
            .lock()
            .unwrap()
            .insert(artifact_id.to_string(), CachedArtifact::Omem(Arc::clone(&parsed)));
        Ok(parsed)
    }

    fn load_raw(&self, artifact_id: &str) -> Result<Arc<CpuProfileSession>> {
        if let Some(CachedArtifact::Raw(r)) = self.cache.lock().unwrap().get(artifact_id) {
            return Ok(r);
        }
        let (_, path) = self.repo.resolve_artifact_blob(artifact_id)?;
        let parsed = Arc::new(CpuProfileSession::load_file(&path)?);
        self.cache
            .lock()
            .unwrap()
            .insert(artifact_id.to_string(), CachedArtifact::Raw(Arc::clone(&parsed)));
        Ok(parsed)
    }
}

pub struct RunningServerHandle {
    pub local_addr: SocketAddr,
    stop_flag: Arc<AtomicBool>,
    join_handle: Option<thread::JoinHandle<()>>,
}

impl RunningServerHandle {
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.local_addr, Duration::from_millis(100));
        if let Some(jh) = self.join_handle.take() {
            let _ = jh.join();
        }
    }
}

impl Drop for RunningServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_server_background(config: ServerConfig) -> Result<RunningServerHandle> {
    let repo = UmpRepository::open_or_init(&config.data_dir)?;
    if let Some(ref scan_dir) = config.auto_scan_dir {
        let _ = repo.auto_index_loose_captures(scan_dir);
    }

    let listener = TcpListener::bind(config.bind_addr)
        .with_context(|| format!("Failed to bind HTTP server on {}", config.bind_addr))?;
    let local_addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;

    let mut lifetime_store = LifetimeTraceStore::open_or_init(&config.data_dir)?;
    if let Some(ref scan_dir) = config.auto_scan_dir {
        let alt_cnt = lifetime_store.auto_import_loose_archives(scan_dir);
        if alt_cnt > 0 {
            eprintln!("Auto-imported {alt_cnt} .alt archive(s) from {}", scan_dir.display());
        }
    }
    let state = Arc::new(SharedAppState {
        repo,
        auto_scan_dir: config.auto_scan_dir,
        cache: Mutex::new(LruCacheState::new(config.max_cached_artifacts)),
        lifetime_store: Mutex::new(lifetime_store),
        lifetime_cache: Mutex::new(HashMap::new()),
    });
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_flag);

    let join_handle = thread::spawn(move || {
        while !stop_clone.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _peer)) => {
                    if stop_clone.load(Ordering::Relaxed) {
                        break;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(180)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(180)));
                    let st = Arc::clone(&state);
                    thread::spawn(move || {
                        let _ = handle_connection(stream, st);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
    });

    Ok(RunningServerHandle {
        local_addr,
        stop_flag,
        join_handle: Some(join_handle),
    })
}

pub fn run_server_blocking(config: ServerConfig) -> Result<()> {
    let repo = UmpRepository::open_or_init(&config.data_dir)?;
    if let Some(ref scan_dir) = config.auto_scan_dir {
        let count = repo.auto_index_loose_captures(scan_dir).unwrap_or(0);
        if count > 0 {
            eprintln!("Auto-indexed {count} capture file(s) from {}", scan_dir.display());
        }
    }

    let listener = TcpListener::bind(config.bind_addr)
        .with_context(|| format!("Failed to bind HTTP server on {}", config.bind_addr))?;
    let local_addr = listener.local_addr()?;
    eprintln!("========================================================================");
    eprintln!("  Unity Profiler Web Workbench listening on http://{local_addr}");
    eprintln!("  Data Repository : {}", config.data_dir.display());
    eprintln!("  Press Ctrl+C to stop.");
    eprintln!("========================================================================");

    let mut lifetime_store = LifetimeTraceStore::open_or_init(&config.data_dir)?;
    if let Some(ref scan_dir) = config.auto_scan_dir {
        let alt_cnt = lifetime_store.auto_import_loose_archives(scan_dir);
        if alt_cnt > 0 {
            eprintln!("Auto-imported {alt_cnt} .alt archive(s) from {}", scan_dir.display());
        }
    }
    let state = Arc::new(SharedAppState {
        repo,
        auto_scan_dir: config.auto_scan_dir,
        cache: Mutex::new(LruCacheState::new(config.max_cached_artifacts)),
        lifetime_store: Mutex::new(lifetime_store),
        lifetime_cache: Mutex::new(HashMap::new()),
    });

    for incoming in listener.incoming() {
        if let Ok(stream) = incoming {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
            let st = Arc::clone(&state);
            thread::spawn(move || {
                let _ = handle_connection(stream, st);
            });
        }
    }
    Ok(())
}

// ============================================================================
// Pure-Rust HTTP/1.1 Client for `unity-profiler push` (`POST /api/ingest`)
// ============================================================================

pub fn push_file_to_server(
    server_base_url: &str,
    file_path: &Path,
    meta: &IngestMetaInput,
) -> Result<serde_json::Value> {
    let bytes = fs::read(file_path)
        .with_context(|| format!("Failed to read capture file {}", file_path.display()))?;
    let fname = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("capture.snap");

    let trimmed = server_base_url.trim().trim_end_matches('/');
    let without_scheme = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("Server URL must start with http:// (got '{server_base_url}')"))?;
    let (host_port, base_path) = match without_scheme.split_once('/') {
        Some((hp, p)) => (hp, format!("/{}", p.trim_end_matches('/'))),
        None => (without_scheme, String::new()),
    };
    let connect_target = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };

    let mut q = Vec::new();
    q.push(format!("filename={}", url_encode(fname)));
    if let Some(ref v) = meta.session_id {
        q.push(format!("session_id={}", url_encode(v)));
    }
    if let Some(ref v) = meta.project {
        q.push(format!("project={}", url_encode(v)));
    }
    if let Some(ref v) = meta.app_version {
        q.push(format!("app_version={}", url_encode(v)));
    }
    if let Some(ref v) = meta.git_branch {
        q.push(format!("git_branch={}", url_encode(v)));
    }
    if let Some(ref v) = meta.git_commit {
        q.push(format!("git_commit={}", url_encode(v)));
    }
    if let Some(ref v) = meta.scene {
        q.push(format!("scene={}", url_encode(v)));
    }
    if let Some(ref v) = meta.device_model {
        q.push(format!("device_model={}", url_encode(v)));
    }
    if !meta.tags.is_empty() {
        q.push(format!("tags={}", url_encode(&meta.tags.join(","))));
    }
    if meta.pinned_baseline {
        q.push("pinned=1".to_string());
    }

    let req_path = format!("{base_path}/api/ingest?{}", q.join("&"));
    let mut stream = TcpStream::connect(&connect_target)
        .with_context(|| format!("Failed to connect to Unity Profiler server at {connect_target}"))?;
    stream.set_write_timeout(Some(Duration::from_secs(120)))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;

    let req_head = format!(
        "POST {req_path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(req_head.as_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()?;

    let mut resp_buf = Vec::new();
    stream.read_to_end(&mut resp_buf)?;
    let header_end = resp_buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("Malformed HTTP response from server"))?;
    let head_str = String::from_utf8_lossy(&resp_buf[..header_end]);
    let status_line = head_str.lines().next().unwrap_or("");
    let body = &resp_buf[header_end + 4..];
    if !status_line.contains(" 200 ") {
        bail!(
            "Server returned '{status_line}': {}",
            String::from_utf8_lossy(body)
        );
    }
    Ok(serde_json::from_slice(body)?)
}

// ============================================================================
// HTTP Request Parsing & Routing
// ============================================================================

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn url_decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'+' {
            bytes.push(b' ');
            i += 1;
        } else if raw[i] == b'%' && i + 2 < raw.len() {
            if let (Some(h), Some(l)) = (
                (raw[i + 1] as char).to_digit(16),
                (raw[i + 2] as char).to_digit(16),
            ) {
                bytes.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
            bytes.push(raw[i]);
            i += 1;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn parse_query_map(qs: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(url_decode(k), url_decode(v));
        } else {
            map.insert(url_decode(pair), String::new());
        }
    }
    map
}

fn read_one_request(reader: &mut BufReader<TcpStream>) -> Result<Option<HttpRequest>> {
    let mut req_line = String::new();
    let n = reader.read_line(&mut req_line)?;
    if n == 0 {
        return Ok(None);
    }
    let trimmed = req_line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut parts = trimmed.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_uppercase();
    let full_target = parts.next().unwrap_or("/");

    let (raw_path, query) = match full_target.split_once('?') {
        Some((p, q)) => (url_decode(p), parse_query_map(q)),
        None => (url_decode(full_target), HashMap::new()),
    };

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read_b = reader.read_line(&mut line)?;
        if read_b == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_len > 2 * 1024 * 1024 * 1024 {
        bail!("Payload exceeds 2 GiB safety limit");
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body)?;
    }

    Ok(Some(HttpRequest {
        method,
        path: raw_path,
        query,
        headers,
        body,
    }))
}

fn write_http_response(
    stream: &mut TcpStream,
    status_code: u16,
    content_type: &str,
    body: &[u8],
    keep_alive: bool,
) -> Result<()> {
    let reason = match status_code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Response",
    };
    let conn_hdr = if keep_alive { "keep-alive" } else { "close" };
    let head = format!(
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, X-Profiler-Filename\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nConnection: {conn_hdr}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

fn handle_connection(stream: TcpStream, state: Arc<SharedAppState>) -> Result<()> {
    let mut write_stream = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    loop {
        let Some(req) = read_one_request(&mut reader)? else {
            break;
        };
        let want_close = req
            .headers
            .get("connection")
            .map(|c| c.eq_ignore_ascii_case("close"))
            .unwrap_or(false);

        if req.method == "OPTIONS" {
            write_http_response(&mut write_stream, 204, "text/plain", b"", !want_close)?;
            if want_close {
                break;
            }
            continue;
        }

        let (status, ctype, payload) = match route_request(&req, &state) {
            Ok((ct, bytes)) => (200, ct, bytes),
            Err(err) => {
                let msg = serde_json::to_vec(&json!({
                    "error": err.to_string()
                }))
                .unwrap_or_else(|_| b"{\"error\":\"internal\"}".to_vec());
                (400, "application/json; charset=utf-8", msg)
            }
        };

        write_http_response(&mut write_stream, status, ctype, &payload, !want_close)?;
        if want_close {
            break;
        }
    }
    Ok(())
}

fn json_ok<T: Serialize>(val: &T) -> Result<(&'static str, Vec<u8>)> {
    Ok(("application/json; charset=utf-8", serde_json::to_vec(val)?))
}

fn parse_cpu_detail_param<T: std::str::FromStr>(
    q: &HashMap<String, String>, key: &str,
) -> Result<T> {
    q.get(key).ok_or_else(|| anyhow!("Missing ?{key}="))?.parse::<T>()
        .map_err(|_| anyhow!("Invalid {key}"))
}

fn build_cpu_filter_from_query(q: &HashMap<String, String>) -> Result<CpuQueryFilter> {
    let mut f = CpuQueryFilter::default();
    if let Some(fr) = q.get("frames").filter(|s| !s.trim().is_empty()) {
        let (s, e) = CpuQueryFilter::parse_frame_range(fr)?;
        f.frame_start = Some(s);
        f.frame_end = Some(e);
    }
    if let Some(s) = q.get("start").and_then(|v| v.parse::<u32>().ok()) {
        f.frame_start = Some(s);
    }
    if let Some(e) = q.get("end").and_then(|v| v.parse::<u32>().ok()) {
        f.frame_end = Some(e);
    }
    if let Some(t) = q.get("thread").filter(|s| !s.is_empty()) {
        f.thread_filter = Some(t.clone());
    }
    if let Some(c) = q.get("category").filter(|s| !s.is_empty()) {
        f.category_filter = Some(c.clone());
    }
    if let Some(p) = q.get("parent").filter(|s| !s.is_empty()) {
        f.parent_marker = Some(p.clone());
    }
    if let Some(inc) = q.get("include").filter(|s| !s.is_empty()) {
        f.include_marker = Some(inc.clone());
    }
    if let Some(exc) = q.get("exclude").filter(|s| !s.is_empty()) {
        f.exclude_markers = exc
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(nw) = q.get("no_wait") {
        f.exclude_wait_and_overhead = !matches!(nw.as_str(), "0" | "false");
    }
    if let Some(top) = q.get("top").and_then(|v| v.parse::<usize>().ok()) {
        f.top_n = top.clamp(5, 500);
    }
    Ok(f)
}

#[derive(Deserialize)]
struct UpdateSessionReq {
    session_id: String,
    pinned_baseline: Option<bool>,
    #[serde(default)]
    add_tags: Vec<String>,
    notes: Option<String>,
    scene: Option<String>,
}

#[derive(Deserialize)]
struct UpdateArtifactReq {
    artifact_id: String,
    pinned_baseline: Option<bool>,
    #[serde(default)]
    add_tags: Vec<String>,
    notes: Option<String>,
    scene: Option<String>,
}

#[derive(Deserialize)]
struct GateEvalReq {
    session_id: String,
    baseline_session_id: Option<String>,
    budget: Option<PerformanceBudget>,
}

#[derive(Deserialize)]
struct ArtifactGateEvalReq {
    artifact_id: String,
    baseline_artifact_id: Option<String>,
    format: Option<String>,
    budget: Option<PerformanceBudget>,
}

#[derive(Deserialize)]
struct LiveRawCaptureReq {
    endpoint: String,
    frames: Option<usize>,
    duration_secs: Option<u64>,
    #[serde(default)]
    deep: bool,
    #[serde(default)]
    alloc_stacks: bool,
    scene: Option<String>,
    project: Option<String>,
    app_version: Option<String>,
    #[serde(default)]
    pinned_baseline: bool,
}

#[derive(Deserialize)]
struct LiveOmemCaptureReq {
    endpoint: String,
    #[serde(default = "default_true")]
    include_references: bool,
    scene: Option<String>,
    project: Option<String>,
    app_version: Option<String>,
    #[serde(default)]
    pinned_baseline: bool,
}

#[derive(Deserialize)]
struct LiveSnapCaptureReq {
    endpoint: String,
    #[serde(default = "default_true")]
    force_gc: bool,
    scene: Option<String>,
    project: Option<String>,
    app_version: Option<String>,
    #[serde(default)]
    pinned_baseline: bool,
}

#[derive(Deserialize)]
struct LifetimeStartRpcReq {
    process_id: String,
    command_id: String,
    session_id: String,
    #[serde(default)]
    scene_label: String,
}

#[derive(Deserialize)]
struct LifetimeStopRpcReq {
    process_id: String,
    command_id: String,
    session_id: String,
}

#[derive(Deserialize)]
struct LifetimeMarkerReq {
    session_id: String,
    label: String,
}

#[derive(Deserialize)]
struct LifetimeIngestBatchReq {
    session_id: String,
    #[serde(default)]
    mark_complete: bool,
    events: Vec<TraceEvent>,
}

#[derive(Deserialize)]
struct LifetimeSimulateReq {
    session_id: String,
    seq: Option<u64>,
    #[serde(default)]
    drop_owner_ids: Vec<Id64>,
    #[serde(default)]
    drop_edge_ids: Vec<Id64>,
}

fn default_true() -> bool {
    true
}

fn parse_endpoint_spec(spec: &str) -> Result<TargetEndpoint> {
    let s = spec.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("usb") || s.eq_ignore_ascii_case("usb:auto") {
        return Ok(TargetEndpoint::UsbAuto { serial: None });
    }
    if let Some(rest) = s.strip_prefix("usb:") {
        return Ok(TargetEndpoint::UsbAuto {
            serial: (!rest.is_empty()).then(|| rest.to_string()),
        });
    }
    if s.eq_ignore_ascii_case("ios") {
        return Ok(TargetEndpoint::IosUsb {
            udid: None,
            remote_port: None,
        });
    }
    if let Some(rest) = s.strip_prefix("ios:") {
        return Ok(TargetEndpoint::IosUsb {
            udid: (!rest.is_empty()).then(|| rest.to_string()),
            remote_port: None,
        });
    }
    if let Some(rest) = s.strip_prefix("android:") {
        let mut parts = rest.splitn(2, ':');
        let serial = parts.next().unwrap_or("");
        let pkg = parts.next().unwrap_or("");
        return Ok(TargetEndpoint::AndroidUsb {
            serial: (!serial.is_empty()).then(|| serial.to_string()),
            package_or_socket: (!pkg.is_empty()).then(|| pkg.to_string()),
        });
    }
    let tcp_str = s.strip_prefix("tcp:").unwrap_or(s);
    let addr: SocketAddr = tcp_str
        .parse()
        .with_context(|| format!("Invalid device endpoint '{s}' (expected 'usb', 'ios:<udid>', 'android:<serial>:<pkg>', or '<ip>:<port>')"))?;
    Ok(TargetEndpoint::Tcp(addr))
}

fn route_request(req: &HttpRequest, state: &SharedAppState) -> Result<(&'static str, Vec<u8>)> {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            Ok(("text/html; charset=utf-8", INDEX_HTML.as_bytes().to_vec()))
        }
        ("GET", "/styles.css") => Ok(("text/css; charset=utf-8", STYLES_CSS.as_bytes().to_vec())),
        ("GET", "/app.js") => Ok((
            "application/javascript; charset=utf-8",
            APP_JS.as_bytes().to_vec(),
        )),

        ("GET", "/api/health") => {
            if let Some(ref sd) = state.auto_scan_dir {
                let _ = state.repo.auto_index_loose_captures(sd);
            }
            let sessions = state.repo.list_sessions(&SessionFilter::default())?;
            let cached = state.cache.lock().unwrap().map.len();
            json_ok(&json!({
                "status": "ok",
                "data_dir": state.repo.root_dir.display().to_string(),
                "sessions_count": sessions.len(),
                "cached_artifacts": cached,
            }))
        }

        ("GET", "/api/sessions") => {
            if let Some(ref sd) = state.auto_scan_dir {
                let _ = state.repo.auto_index_loose_captures(sd);
            }
            let filter = SessionFilter {
                project: req.query.get("project").cloned().filter(|s| !s.is_empty()),
                git_branch: req.query.get("branch").cloned().filter(|s| !s.is_empty()),
                scene: req.query.get("scene").cloned().filter(|s| !s.is_empty()),
                tag: req.query.get("tag").cloned().filter(|s| !s.is_empty()),
                pinned_only: req.query.get("pinned").map_or(false, |v| v == "1" || v == "true"),
            };
            let sessions = state.repo.list_sessions(&filter)?;
            json_ok(&json!({ "sessions": sessions }))
        }

        ("GET", "/api/sessions/detail") => {
            let sid = req
                .query
                .get("id")
                .ok_or_else(|| anyhow!("Missing ?id=<session_id>"))?;
            let session = state.repo.get_session(sid)?;
            let mut summaries = Vec::new();
            for art in &session.artifacts {
                if let Ok(sum) = state.repo.load_summary(&art.summary_rel_path) {
                    summaries.push(sum);
                }
            }
            json_ok(&json!({
                "session": session,
                "summaries": summaries,
            }))
        }

        ("POST", "/api/sessions/update") => {
            let body: UpdateSessionReq = serde_json::from_slice(&req.body)?;
            let updated = state.repo.update_session_metadata(
                &body.session_id,
                body.pinned_baseline,
                &body.add_tags,
                body.notes,
                body.scene,
            )?;
            json_ok(&updated)
        }

        // ---------------- Independent Per-Format Artifact & Live Capture Endpoints ----------------
        ("GET", "/api/artifacts") => {
            if let Some(ref sd) = state.auto_scan_dir {
                let _ = state.repo.auto_index_loose_captures(sd);
            }
            let fmt = req
                .query
                .get("format")
                .map(|s| s.as_str())
                .unwrap_or("snap");
            let filter = SessionFilter {
                project: req.query.get("project").cloned().filter(|s| !s.is_empty()),
                git_branch: req.query.get("branch").cloned().filter(|s| !s.is_empty()),
                scene: req.query.get("scene").cloned().filter(|s| !s.is_empty()),
                tag: req.query.get("tag").cloned().filter(|s| !s.is_empty()),
                pinned_only: req.query.get("pinned").map_or(false, |v| v == "1" || v == "true"),
            };
            let artifacts = state.repo.list_artifacts_by_format(fmt, &filter)?;
            json_ok(&json!({
                "format": fmt,
                "artifacts": artifacts,
            }))
        }

        ("POST", "/api/artifacts/update") => {
            let body: UpdateArtifactReq = serde_json::from_slice(&req.body)?;
            let (sess, _) = state.repo.find_artifact_session(&body.artifact_id)?;
            let updated = state.repo.update_session_metadata(
                &sess.session_id,
                body.pinned_baseline,
                &body.add_tags,
                body.notes,
                body.scene,
            )?;
            json_ok(&updated)
        }

        ("GET", "/api/devices") => {
            let timeout_ms = req
                .query
                .get("timeout_ms")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(650)
                .clamp(150, 4000);
            let usb_targets = discover_usb_unity_targets();
            let lan_players =
                discover_unity_players(Duration::from_millis(timeout_ms), &[]).unwrap_or_default();

            let mut targets = Vec::new();
            for u in &usb_targets {
                let spec = match u.platform {
                    UsbPlatform::IosIproxy => format!("ios:{}", u.device_serial),
                    UsbPlatform::AndroidAdb => {
                        format!("android:{}:{}", u.device_serial, u.package_or_socket)
                    }
                };
                targets.push(json!({
                    "endpoint": spec,
                    "transport": "USB",
                    "platform": u.platform.label(),
                    "label": format!("[USB] {} ({}) · {}", u.device_model, u.device_serial, u.package_or_socket),
                    "device_model": u.device_model,
                }));
            }
            for p in &lan_players {
                let spec = format!("tcp:{}:{}", p.ip, p.profiler_port);
                targets.push(json!({
                    "endpoint": spec,
                    "transport": "LAN",
                    "platform": p.id,
                    "label": format!("[LAN] {} ({}:{}){}", p.id, p.ip, p.profiler_port, p.package_name.as_deref().map(|k| format!(" · {k}")).unwrap_or_default()),
                    "device_model": p.id,
                }));
            }
            json_ok(&json!({
                "targets": targets,
                "usb_targets": usb_targets,
                "lan_players": lan_players,
            }))
        }

        ("POST", "/api/capture/raw") => {
            let body: LiveRawCaptureReq = serde_json::from_slice(&req.body)?;
            let endpoint = parse_endpoint_spec(&body.endpoint)?;
            let opts = ProfilerCaptureOptions {
                max_frames: body.frames.unwrap_or(120).clamp(5, 5000),
                duration: Duration::from_secs(body.duration_secs.unwrap_or(10).clamp(1, 120)),
                deep_profiler: body.deep,
                memory_record_mode: u32::from(body.alloc_stacks),
                ..Default::default()
            };
            let captured_at = chrono::Utc::now();
            let (desc, bytes) = capture_profiler_from_endpoint(&endpoint, &opts, |_, _, _| {})?;
            let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
            let fname = format!("live_cpu_{ts}.raw");
            let meta = IngestMetaInput {
                session_id: Some(format!("raw_{ts}")),
                project: body.project.filter(|s| !s.is_empty()),
                app_version: body.app_version.filter(|s| !s.is_empty()),
                scene: body
                    .scene
                    .filter(|s| !s.is_empty())
                    .or_else(|| Some("Live CPU Capture".to_string())),
                device_model: Some(desc.clone()),
                captured_at_utc: Some(captured_at),
                pinned_baseline: body.pinned_baseline,
                ..Default::default()
            };
            let (_, summary) = state.repo.ingest_bytes(&fname, &bytes, &meta, None)?;
            json_ok(&json!({
                "device_desc": desc,
                "artifact_id": summary.artifact_id,
                "summary": summary,
            }))
        }

        ("POST", "/api/capture/omem") => {
            let body: LiveOmemCaptureReq = serde_json::from_slice(&req.body)?;
            let endpoint = parse_endpoint_spec(&body.endpoint)?;
            let opts = ObjectMemoryCaptureOptions {
                include_object_references: body.include_references,
                ..Default::default()
            };
            let captured_at = chrono::Utc::now();
            let (desc, bytes) = capture_object_memory_from_endpoint(&endpoint, &opts, |_, _| {})?;
            let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
            let fname = format!("live_sample_{ts}.omem");
            let meta = IngestMetaInput {
                session_id: Some(format!("omem_{ts}")),
                project: body.project.filter(|s| !s.is_empty()),
                app_version: body.app_version.filter(|s| !s.is_empty()),
                scene: body
                    .scene
                    .filter(|s| !s.is_empty())
                    .or_else(|| Some("Live Object Sample".to_string())),
                device_model: None, // Transport descriptions are not exact model IDs.
                platform: match endpoint {
                    TargetEndpoint::IosUsb { .. } => Some("iOS".into()),
                    TargetEndpoint::AndroidUsb { .. } => Some("Android".into()),
                    _ => None,
                },
                captured_at_utc: Some(captured_at),
                pinned_baseline: body.pinned_baseline,
                ..Default::default()
            };
            let (_, summary) = state.repo.ingest_bytes(&fname, &bytes, &meta, None)?;
            json_ok(&json!({
                "device_desc": desc,
                "artifact_id": summary.artifact_id,
                "summary": summary,
            }))
        }

        ("POST", "/api/capture/snap") => {
            let body: LiveSnapCaptureReq = serde_json::from_slice(&req.body)?;
            let endpoint = parse_endpoint_spec(&body.endpoint)?;
            let opts = CaptureOptions {
                force_gc_collect: body.force_gc,
                ..Default::default()
            };
            let (desc, bytes) = capture_snapshot_from_endpoint(&endpoint, &opts, |_, _, _| {})?;
            let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
            let fname = format!("live_heap_{ts}.snap");
            let meta = IngestMetaInput {
                session_id: Some(format!("snap_{ts}")),
                project: body.project.filter(|s| !s.is_empty()),
                app_version: body.app_version.filter(|s| !s.is_empty()),
                scene: body
                    .scene
                    .filter(|s| !s.is_empty())
                    .or_else(|| Some("Live Memory Snapshot".to_string())),
                device_model: Some(desc.clone()),
                pinned_baseline: body.pinned_baseline,
                ..Default::default()
            };
            let (_, summary) = state.repo.ingest_bytes(&fname, &bytes, &meta, None)?;
            json_ok(&json!({
                "device_desc": desc,
                "artifact_id": summary.artifact_id,
                "summary": summary,
            }))
        }

        ("POST", "/api/ingest") => {
            if req.body.is_empty() {
                bail!("Empty upload body");
            }
            let filename = req
                .query
                .get("filename")
                .or_else(|| req.headers.get("x-profiler-filename"))
                .cloned()
                .unwrap_or_else(|| "uploaded.snap".to_string());
            if let Some(exp) = req.query.get("expected_format").filter(|s| !s.is_empty()) {
                let actual_ext = Path::new(&filename)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !actual_ext.eq_ignore_ascii_case(exp) {
                    bail!(
                        "Format mismatch: this workspace only accepts '.{exp}' files, but got '{filename}'"
                    );
                }
            }
            let tags: Vec<String> = req
                .query
                .get("tags")
                .map(|s| {
                    s.split(',')
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let meta = IngestMetaInput {
                session_id: req.query.get("session_id").cloned().filter(|s| !s.is_empty()),
                project: req.query.get("project").cloned().filter(|s| !s.is_empty()),
                app_version: req.query.get("app_version").cloned().filter(|s| !s.is_empty()),
                git_branch: req.query.get("git_branch").cloned().filter(|s| !s.is_empty()),
                git_commit: req.query.get("git_commit").cloned().filter(|s| !s.is_empty()),
                scene: req.query.get("scene").cloned().filter(|s| !s.is_empty()),
                device_model: req.query.get("device_model").cloned().filter(|s| !s.is_empty()),
                platform: req.query.get("platform").cloned().filter(|s| !s.is_empty()),
                captured_at_utc: req.query.get("captured_at_utc").map(|s|
                    chrono::DateTime::parse_from_rfc3339(s).map(|t| t.with_timezone(&chrono::Utc))
                ).transpose()?,
                tags,
                notes: req.query.get("notes").cloned(),
                pinned_baseline: req
                    .query
                    .get("pinned")
                    .map_or(false, |v| v == "1" || v == "true"),
                link_in_place: false,
            };
            let (session, summary) = state.repo.ingest_bytes(&filename, &req.body, &meta, None)?;
            json_ok(&json!({
                "session": session,
                "summary": summary,
            }))
        }

        // ---------------- Phase ① `.raw` CPU Deep Endpoints ----------------
        ("GET", "/api/cpu/budget-config") => json_ok(&cpu_budget_api::config(state)?),

        ("GET", "/api/cpu/workbench") => json_ok(&cpu_budget_api::workbench(state)?),

        ("GET", "/api/cpu/budget") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let f = build_cpu_filter_from_query(&req.query)?;
            json_ok(&cpu_budget_api::detail(state, id, f.frame_start, f.frame_end)?)
        }

        ("POST", "/api/cpu/reindex") => {
            #[derive(Deserialize)]
            struct Request { ids: Vec<String> }
            let body: Request = serde_json::from_slice(&req.body)?;
            json_ok(&cpu_budget_api::reindex(state, &body.ids)?)
        }

        ("GET", "/api/cpu/deep") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let sess = state.load_raw(id)?;
            let filter = build_cpu_filter_from_query(&req.query)?;
            let deep = analyze_cpu_deep(&sess, &filter);
            let selected_frames: Vec<_> = sess
                .frames
                .iter()
                .filter(|f| {
                    f.frame_index >= deep.distribution.frame_start_index
                        && f.frame_index <= deep.distribution.frame_end_index
                })
                .collect();
            let slice_adv = if selected_frames.is_empty() {
                sess.analyze(25)
            } else {
                analyze_cpu_profile_frames(&sess, &selected_frames, 25)
            };
            let worst_frames = if !selected_frames.is_empty() && selected_frames.len() <= 2 {
                sess.analyze(25).worst_frames
            } else {
                slice_adv.worst_frames.clone()
            };
            json_ok(&json!({
                "deep": deep,
                "bottleneck_zh": slice_adv.bottleneck_summary_zh,
                "bottleneck_en": slice_adv.bottleneck_summary_en,
                "health_score": slice_adv.health_score,
                "recommendations": slice_adv.recommendations,
                "gc_hotspots": slice_adv.gc_alloc_hotspots,
                "threads": slice_adv.thread_summaries,
                "worst_frames": worst_frames,
                "is_single_frame_focus": selected_frames.len() == 1,
            }))
        }

        ("GET", "/api/cpu/threads") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let session = state.load_raw(id)?;
            json_ok(&json!({"threads": detail_threads(&session)}))
        }

        ("GET", "/api/cpu/markers") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let session = state.load_raw(id)?;
            let mut markers: Vec<_> = session.markers.values().collect();
            markers.sort_unstable_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
            let out: Vec<_> = markers.iter().map(|m| json!({"id":m.id,"name":m.name})).collect();
            json_ok(&json!({"markers": out}))
        }

        ("GET", "/api/cpu/flame") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let session = state.load_raw(id)?;
            let mut filter = build_cpu_filter_from_query(&req.query)?;
            filter.exclude_wait_and_overhead = false;
            let tid = parse_cpu_detail_param::<u64>(&req.query, "tid")?;
            let inverted = req.query.get("inverted").is_some_and(|v| v == "1");
            json_ok(&detail_flame(&session, &filter, tid, inverted))
        }

        ("GET", "/api/cpu/marker-series") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let session = state.load_raw(id)?;
            let filter = build_cpu_filter_from_query(&req.query)?;
            let tid = parse_cpu_detail_param::<u64>(&req.query, "tid")?;
            let marker = parse_cpu_detail_param::<u32>(&req.query, "marker")?;
            json_ok(&json!({"points": detail_marker_series(&session,&filter,tid,marker)}))
        }

        ("GET", "/api/cpu/sample") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let session = state.load_raw(id)?;
            let tid = parse_cpu_detail_param::<u64>(&req.query, "tid")?;
            let frame = parse_cpu_detail_param::<u32>(&req.query, "frame")?;
            let index = parse_cpu_detail_param::<usize>(&req.query, "sample")?;
            let record = detail_sample_metadata(&session, frame, tid, index)
                .ok_or_else(|| anyhow!("Sample not found on the specified frame and thread"))?;
            json_ok(&record)
        }

        ("GET", "/api/cpu/path-metadata") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let session = state.load_raw(id)?;
            let filter = build_cpu_filter_from_query(&req.query)?;
            let tid = parse_cpu_detail_param::<u64>(&req.query, "tid")?;
            let inverted = req.query.get("inverted").is_some_and(|v| v == "1");
            let path = req.query.get("path").ok_or_else(|| anyhow!("Missing ?path="))?
                .split(',').map(str::parse::<u32>).collect::<std::result::Result<Vec<_>,_>>()?;
            if path.len() > 128 { bail!("Marker path exceeds 128 entries"); }
            let offset = req.query.get("offset").map_or(Ok(0), |v| v.parse::<usize>())?;
            let limit = req.query.get("limit").map_or(Ok(100), |v| v.parse::<usize>())?.clamp(1,500);
            json_ok(&detail_path_metadata(&session, &filter, tid, &path, inverted, offset, limit))
        }

        ("GET", "/api/cpu/swimlanes") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let sess = state.load_raw(id)?;
            let start = req.query.get("start").and_then(|v| v.parse::<u32>().ok());
            let end = req.query.get("end").and_then(|v| v.parse::<u32>().ok());
            let max_f = req
                .query
                .get("max_frames")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(10)
                .clamp(1, 40);
            let lanes = build_timeline_swimlanes(&sess, start, end, max_f);
            json_ok(&lanes)
        }

        ("GET", "/api/cpu/sandwich") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let focus = req
                .query
                .get("focus")
                .ok_or_else(|| anyhow!("Missing ?focus=<marker>"))?;
            let sess = state.load_raw(id)?;
            let filter = build_cpu_filter_from_query(&req.query)?;
            let thread = req.query.get("tid").map(|v| v.parse::<u64>()).transpose()?;
            let marker = req.query.get("marker").map(|v| v.parse::<u32>()).transpose()?;
            let rep = build_sandwich_view_scoped(&sess, &filter, focus, thread, marker);
            json_ok(&rep)
        }

        // ---------------- Phase ① `.omem` Deep Endpoints ----------------
        ("GET", "/api/omem/workbench") => json_ok(&omem_workbench_api::workbench(state)?),

        ("GET", "/api/omem/budget-config") => json_ok(&omem_workbench_api::config(state)?),

        ("GET", "/api/omem/budget") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            json_ok(&omem_workbench_api::budget(state, id)?)
        }

        ("POST", "/api/omem/reindex") => {
            #[derive(Deserialize)]
            struct Request { ids: Vec<String> }
            let body: Request = serde_json::from_slice(&req.body)?;
            json_ok(&omem_workbench_api::reindex(state, &body.ids)?)
        }

        ("GET", "/api/omem/tree") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let kind = req.query.get("kind").map(String::as_str).unwrap_or("category");
            json_ok(&omem_workbench_api::tree(state, id, kind)?)
        }

        ("GET", "/api/omem/tree-diff") => {
            let left = req.query.get("left").ok_or_else(|| anyhow!("Missing ?left="))?;
            let right = req.query.get("right").ok_or_else(|| anyhow!("Missing ?right="))?;
            let kind = req.query.get("kind").map(String::as_str).unwrap_or("category");
            json_ok(&omem_workbench_api::diff(state, left, right, kind)?)
        }

        ("GET", "/api/omem/deep") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let omem = state.load_omem(id)?;
            let report = omem.analyze();
            let deep = build_object_memory_deep_report(&omem, 60);
            let tracked_entries: usize = deep.canonical_roots.iter().map(|r| r.count).sum();
            json_ok(&json!({
                "report": report,
                "deep": deep,
                "total_entries": tracked_entries,
                "raw_entries_with_gcroots": omem.entries.len(),
                "total_references": omem.referenced_indices.len(),
            }))
        }

        ("GET", "/api/omem/search") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let omem = state.load_omem(id)?;
            let q = req.query.get("q").map(|s| s.as_str());
            let cls = req.query.get("class").map(|s| s.as_str());
            let root = req.query.get("root").map(|s| s.as_str());
            let orphans = req
                .query
                .get("orphans")
                .map_or(false, |v| v == "1" || v == "true");
            let offset = req
                .query
                .get("offset")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            let limit = req
                .query
                .get("limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(150);
            let res = search_object_memory_entries_scoped(&omem, q, cls, root, orphans, offset, limit);
            json_ok(&res)
        }

        ("GET", "/api/omem/inspect") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let q = req.query.get("q").ok_or_else(|| anyhow!("Missing ?q="))?;
            let omem = state.load_omem(id)?;
            let info = inspect_object_memory_entry(&omem, q)?;
            json_ok(&info)
        }

        // ---------------- Phase ① `.snap` Deep Endpoints ----------------
        ("GET", "/api/snap/overview") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let snap = state.load_snap(id)?;
            let summary = snap.summary();
            let advisor = snap.advise(None);
            let treemap = build_treemap_data(&snap, 5, 50);
            let unity_objects = snap.unity_objects();
            json_ok(&json!({
                "summary": summary,
                "advisor": advisor,
                "treemap": treemap,
                "unity_objects": unity_objects,
                "metadata": {
                    "description": snap.raw.user_metadata.description,
                    "record_date": snap.raw.record_date,
                    "capture_flags": format!("{:?}", snap.raw.capture_flags),
                    "pointer_size": snap.raw.vm_info.pointer_size,
                    "native_objects_count": snap.raw.native_objects.len(),
                    "managed_objects_count": snap.graph.managed_objects.len(),
                    "gc_handles_count": snap.raw.gc_handles.len(),
                    "system_regions_count": snap.raw.system_regions.len(),
                }
            }))
        }

        ("GET", "/api/snap/query") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let q = req.query.get("q").map(|s| s.as_str()).unwrap_or("limit:100");
            let snap = state.load_snap(id)?;
            let res = execute_snap_query(&snap, q);
            json_ok(&res)
        }

        ("GET", "/api/snap/waste") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let snap = state.load_snap(id)?;
            let res = audit_memory_waste(&snap, 40);
            json_ok(&res)
        }

        ("GET", "/api/snap/memmap") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let snap = state.load_snap(id)?;
            let res = build_virtual_memory_map(&snap);
            json_ok(&res)
        }

        ("GET", "/api/snap/merged-roots") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let target = req
                .query
                .get("target")
                .map(|s| s.as_str())
                .unwrap_or("Texture2D");
            let snap = state.load_snap(id)?;
            let res = compute_merged_backtraces(&snap, target, 8);
            json_ok(&res)
        }

        ("GET", "/api/snap/node") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let target = req
                .query
                .get("target")
                .ok_or_else(|| anyhow!("Missing ?target="))?;
            let snap = state.load_snap(id)?;
            let nid = snap
                .resolve_node(target)
                .ok_or_else(|| anyhow!("Could not resolve node '{target}'"))?;
            let backtrace = snap.backtrace(nid, 7, true);
            let managed_details = snap
                .managed_index_for_node(nid)
                .and_then(|mi| snap.inspect_managed_object(mi));
            let native_details = match snap.graph.nodes[nid].kind {
                unity_analysis::crawler::NodeKind::NativeObject { native_index } => {
                    let n = &snap.raw.native_objects[native_index];
                    Some(json!({
                        "instance_id": n.instance_id,
                        "address_hex": format!("0x{:X}", n.address),
                        "size": n.size,
                        "flags": format!("{:?}", n.flags),
                        "hide_flags": format!("{:?}", n.hide_flags),
                        "metadata": n.metadata.as_ref().map(|m| format!("{m:?}")),
                    }))
                }
                _ => None,
            };
            let incoming_peers: Vec<_> = snap.graph.nodes[nid]
                .incoming
                .iter()
                .take(50)
                .map(|re| {
                    json!({
                        "node_id": re.source,
                        "display": snap.graph.node_display_name(re.source, &snap.raw),
                        "edge": re.kind.display_label(),
                        "retained_bytes": snap.dominator.retained_sizes[re.source],
                    })
                })
                .collect();
            let outgoing_peers: Vec<_> = snap.graph.nodes[nid]
                .outgoing
                .iter()
                .take(50)
                .map(|oe| {
                    json!({
                        "node_id": oe.target,
                        "display": snap.graph.node_display_name(oe.target, &snap.raw),
                        "edge": oe.kind.display_label(),
                        "retained_bytes": snap.dominator.retained_sizes[oe.target],
                    })
                })
                .collect();
            json_ok(&json!({
                "node_id": nid,
                "display": snap.graph.node_display_name(nid, &snap.raw),
                "type_name": snap.graph.node_type_label(nid, &snap.raw),
                "shallow_bytes": snap.graph.nodes[nid].shallow_size,
                "retained_bytes": snap.dominator.retained_sizes[nid],
                "backtrace": backtrace,
                "managed_details": managed_details,
                "native_details": native_details,
                "incoming_peers": incoming_peers,
                "outgoing_peers": outgoing_peers,
            }))
        }

        // ---------------- Phase ② Multi-Dimensional Compare Endpoints ----------------
        ("GET", "/api/compare/cpu/scope") => json_ok(&cpu_compare_api::scope(state, &req.query)?),

        ("GET", "/api/compare/cpu") => {
            let left_id = req.query.get("left").ok_or_else(|| anyhow!("Missing ?left="))?;
            let right_id = req
                .query
                .get("right")
                .unwrap_or(left_id);
            let sess_l = state.load_raw(left_id)?;
            let sess_r = state.load_raw(right_id)?;

            let mut fl = CpuQueryFilter::default();
            let mut fr = CpuQueryFilter::default();
            if let Some(fa) = req.query.get("frames_a").filter(|s| !s.is_empty()) {
                let (s, e) = CpuQueryFilter::parse_frame_range(fa)?;
                fl.frame_start = Some(s);
                fl.frame_end = Some(e);
            }
            if let Some(fb) = req.query.get("frames_b").filter(|s| !s.is_empty()) {
                let (s, e) = CpuQueryFilter::parse_frame_range(fb)?;
                fr.frame_start = Some(s);
                fr.frame_end = Some(e);
            }
            if let Some(th) = req.query.get("thread").filter(|s| !s.is_empty()) {
                fl.thread_filter = Some(th.clone());
                fr.thread_filter = Some(th.clone());
            }
            let show_unchanged = req
                .query
                .get("unchanged")
                .map_or(false, |v| v == "1" || v == "true");
            let rep = compare_cpu_sessions(&sess_l, &fl, &sess_r, &fr, show_unchanged);
            json_ok(&rep)
        }

        ("GET", "/api/compare/memory") => {
            let left_id = req.query.get("left").ok_or_else(|| anyhow!("Missing ?left="))?;
            let right_id = req.query.get("right").ok_or_else(|| anyhow!("Missing ?right="))?;
            let show_unchanged = req
                .query
                .get("unchanged")
                .map_or(false, |v| v == "1" || v == "true");

            let (art_l, _) = state.repo.resolve_artifact_blob(left_id)?;
            if art_l.format == "omem" {
                let oa = state.load_omem(left_id)?;
                let ob = state.load_omem(right_id)?;
                let diff = diff_object_memory(&oa, &ob);
                let treemap = build_omem_diff_treemap(&oa, &ob, show_unchanged);
                json_ok(&json!({
                    "format": "omem",
                    "diff": diff,
                    "diff_treemap": treemap,
                }))
            } else {
                let sa = state.load_snap(left_id)?;
                let sb = state.load_snap(right_id)?;
                let diff = compare_snapshots(&sa, &sb);
                let treemap = build_snap_diff_treemap(&sa, &sb, show_unchanged);
                json_ok(&json!({
                    "format": "snap",
                    "diff": diff,
                    "diff_treemap": treemap,
                }))
            }
        }

        ("GET", "/api/compare/leak-check") => {
            let enter_id = req.query.get("enter").ok_or_else(|| anyhow!("Missing ?enter="))?;
            let peak_id = req.query.get("peak").ok_or_else(|| anyhow!("Missing ?peak="))?;
            let ret_id = req.query.get("ret").ok_or_else(|| anyhow!("Missing ?ret="))?;
            let (art_a, _) = state.repo.resolve_artifact_blob(enter_id)?;
            if art_a.format == "omem" {
                let a = state.load_omem(enter_id)?;
                let b = state.load_omem(peak_id)?;
                let ap = state.load_omem(ret_id)?;
                let rep = detect_scene_unload_leaks_omem(&a, &b, &ap, 40);
                json_ok(&rep)
            } else {
                let a = state.load_snap(enter_id)?;
                let b = state.load_snap(peak_id)?;
                let ap = state.load_snap(ret_id)?;
                let rep = detect_scene_unload_leaks_snap(&a, &b, &ap, 40);
                json_ok(&rep)
            }
        }

        // ---------------- Phase ③ Historical Trends & CI Budget Gate ----------------
        ("GET", "/api/trends") => {
            let filter = SessionFilter {
                project: req.query.get("project").cloned().filter(|s| !s.is_empty()),
                git_branch: req.query.get("branch").cloned().filter(|s| !s.is_empty()),
                scene: req.query.get("scene").cloned().filter(|s| !s.is_empty()),
                tag: req.query.get("tag").cloned().filter(|s| !s.is_empty()),
                pinned_only: false,
            };
            let last_n = req
                .query
                .get("last")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(30);
            let rep = compute_historical_trends(&state.repo, &filter, last_n)?;
            json_ok(&rep)
        }

        ("GET", "/api/trends/format") => {
            if let Some(ref sd) = state.auto_scan_dir {
                let _ = state.repo.auto_index_loose_captures(sd);
            }
            let fmt = req
                .query
                .get("format")
                .map(|s| s.as_str())
                .unwrap_or("snap");
            let filter = SessionFilter {
                project: req.query.get("project").cloned().filter(|s| !s.is_empty()),
                git_branch: req.query.get("branch").cloned().filter(|s| !s.is_empty()),
                scene: req.query.get("scene").cloned().filter(|s| !s.is_empty()),
                tag: req.query.get("tag").cloned().filter(|s| !s.is_empty()),
                pinned_only: false,
            };
            let last_n = req
                .query
                .get("last")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(30);
            let rep = compute_format_trends(&state.repo, fmt, &filter, last_n)?;
            json_ok(&rep)
        }

        ("GET", "/api/budget/default") => {
            if let Some(fmt) = req.query.get("format").filter(|s| !s.is_empty()) {
                json_ok(&PerformanceBudget::default_for_format(fmt))
            } else {
                json_ok(&PerformanceBudget::default_recommended())
            }
        }

        ("POST", "/api/gate/artifact") => {
            let body: ArtifactGateEvalReq = serde_json::from_slice(&req.body)?;
            let (_, target_ref) = state.repo.find_artifact_session(&body.artifact_id)?;
            let target_sum = state.repo.load_summary(&target_ref.summary_rel_path)?;
            let fmt = body
                .format
                .clone()
                .unwrap_or_else(|| target_sum.format.clone());

            let mut base_sums = Vec::new();
            let mut base_label = None;
            if let Some(ref baid) = body.baseline_artifact_id {
                if !baid.is_empty() && baid != &body.artifact_id {
                    if let Ok((_, bref)) = state.repo.find_artifact_session(baid) {
                        if let Ok(bsum) = state.repo.load_summary(&bref.summary_rel_path) {
                            base_label = Some(bsum.original_filename.clone());
                            base_sums.push(bsum);
                        }
                    }
                }
            }
            let budget = body
                .budget
                .unwrap_or_else(|| PerformanceBudget::default_for_format(&fmt));
            let eval = evaluate_budget_gate(
                &[target_sum.clone()],
                &base_sums,
                &budget,
                &target_sum.original_filename,
                base_label.as_deref(),
            );
            let md = eval.to_markdown();
            json_ok(&json!({
                "evaluation": eval,
                "markdown": md,
            }))
        }

        // ---------------- Asset Lifetime Tracker (`.alt`) Endpoints ----------------
        ("GET", "/api/lifetime/sessions") => {
            let mut store = state.lifetime_store.lock().unwrap();
            if let Some(ref sd) = state.auto_scan_dir {
                let _ = store.auto_import_loose_archives(sd);
            }
            let sessions = store.list_sessions()?;
            let mut agents: Vec<_> = store.agents.values().cloned().collect();
            agents.sort_by(|a, b| b.last_heartbeat_utc.cmp(&a.last_heartbeat_utc));
            json_ok(&json!({
                "sessions": sessions,
                "agents": agents,
            }))
        }

        ("POST", "/api/lifetime/heartbeat") => {
            let agent_in: ConnectedLifetimeAgent = serde_json::from_slice(&req.body)?;
            let mut store = state.lifetime_store.lock().unwrap();
            let pid = agent_in.process_id.clone();
            let updated = store.register_or_heartbeat(agent_in);
            let pending = store.take_pending_commands(&pid);
            json_ok(&json!({
                "agent": updated,
                "pending_commands": pending,
            }))
        }

        ("POST", "/api/lifetime/start") => {
            let body: LifetimeStartRpcReq = serde_json::from_slice(&req.body)?;
            let mut store = state.lifetime_store.lock().unwrap();
            let resp = store.request_start_trace(
                &body.process_id,
                &body.command_id,
                &body.session_id,
                &body.scene_label,
            )?;
            json_ok(&resp)
        }

        ("POST", "/api/lifetime/stop") => {
            let body: LifetimeStopRpcReq = serde_json::from_slice(&req.body)?;
            let mut store = state.lifetime_store.lock().unwrap();
            let resp =
                store.request_stop_trace(&body.process_id, &body.command_id, &body.session_id)?;
            state.lifetime_cache.lock().unwrap().remove(&body.session_id);
            json_ok(&resp)
        }

        ("POST", "/api/lifetime/marker") => {
            let body: LifetimeMarkerReq = serde_json::from_slice(&req.body)?;
            let mut store = state.lifetime_store.lock().unwrap();
            let m = store.insert_marker(&body.session_id, &body.label)?;
            state.lifetime_cache.lock().unwrap().remove(&body.session_id);
            json_ok(&m)
        }

        ("POST", "/api/lifetime/ingest-batch") => {
            let body: LifetimeIngestBatchReq = serde_json::from_slice(&req.body)?;
            let mut store = state.lifetime_store.lock().unwrap();
            let m = store.ingest_event_batch(&body.session_id, body.events, body.mark_complete)?;
            state.lifetime_cache.lock().unwrap().remove(&body.session_id);
            json_ok(&m)
        }

        ("POST", "/api/lifetime/seed-demo") => {
            let sid = format!("alt_boss_{}", chrono::Utc::now().format("%H%M%S"));
            let demo = build_boss_battle_verification_session(&sid);
            let mut store = state.lifetime_store.lock().unwrap();
            let m = store.save_loaded_session(&demo)?;
            drop(store);
            state.lifetime_cache.lock().unwrap().remove(&sid);
            json_ok(&m)
        }

        ("POST", "/api/lifetime/import") => {
            if req.body.is_empty() {
                bail!("Empty .alt.json import body");
            }
            let mut store = state.lifetime_store.lock().unwrap();
            let m = store.import_portable_archive_bytes(&req.body)?;
            state.lifetime_cache.lock().unwrap().remove(&m.session_id);
            json_ok(&m)
        }

        ("GET", "/api/lifetime/export") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let kind = req.query.get("kind").map(|s| s.as_str()).unwrap_or("alt");
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            match kind {
                "csv" => {
                    let s = state.load_lifetime_session(id)?;
                    let diags = run_diagnostics(&s, seq);
                    let csv = export_diagnostics_csv(id, seq.unwrap_or_else(|| s.max_seq()), &diags);
                    Ok(("text/csv; charset=utf-8", csv.into_bytes()))
                }
                "json" => {
                    let s = state.load_lifetime_session(id)?;
                    let diags = run_diagnostics(&s, seq);
                    json_ok(&diags)
                }
                _ => {
                    let store = state.lifetime_store.lock().unwrap();
                    let bytes = store.export_portable_archive_bytes(id)?;
                    Ok(("application/json; charset=utf-8", bytes))
                }
            }
        }

        ("GET", "/api/lifetime/overview") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let s = state.load_lifetime_session(id)?;
            json_ok(&query_overview(&s, seq, 48))
        }

        ("GET", "/api/lifetime/assets") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let q = req.query.get("q").map(|s| s.as_str());
            let destroyed = req
                .query
                .get("destroyed")
                .map_or(false, |v| v == "1" || v == "true");
            let s = state.load_lifetime_session(id)?;
            json_ok(&query_assets(&s, seq, q, destroyed))
        }

        ("GET", "/api/lifetime/asset-detail") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let rid_str = req
                .query
                .get("runtime_id")
                .ok_or_else(|| anyhow!("Missing ?runtime_id="))?;
            let rid = Id64(rid_str.parse::<u64>()?);
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let s = state.load_lifetime_session(id)?;
            let det = query_asset_detail(&s, seq, rid)
                .ok_or_else(|| anyhow!("Asset runtime_id={rid} not found"))?;
            json_ok(&det)
        }

        ("GET", "/api/lifetime/owners") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let s = state.load_lifetime_session(id)?;
            json_ok(&query_owners(&s, seq))
        }

        ("POST", "/api/lifetime/simulate") => {
            let body: LifetimeSimulateReq = serde_json::from_slice(&req.body)?;
            let s = state.load_lifetime_session(&body.session_id)?;
            let rep = simulate_release(&s, body.seq, &body.drop_owner_ids, &body.drop_edge_ids);
            json_ok(&rep)
        }

        ("GET", "/api/lifetime/bundles") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let s = state.load_lifetime_session(id)?;
            json_ok(&query_bundles(&s, seq))
        }

        ("GET", "/api/lifetime/preloads") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let s = state.load_lifetime_session(id)?;
            json_ok(&analyze_preloads(&s, seq))
        }

        ("GET", "/api/lifetime/diagnostics") => {
            let id = req.query.get("id").ok_or_else(|| anyhow!("Missing ?id="))?;
            let seq = req.query.get("seq").and_then(|v| v.parse::<u64>().ok());
            let s = state.load_lifetime_session(id)?;
            json_ok(&run_diagnostics(&s, seq))
        }

        ("GET", "/api/lifetime/compare") => {
            let left = req.query.get("left").ok_or_else(|| anyhow!("Missing ?left="))?;
            let right = req.query.get("right").ok_or_else(|| anyhow!("Missing ?right="))?;
            let sa = state.load_lifetime_session(left)?;
            let sb = state.load_lifetime_session(right)?;
            json_ok(&compare_lifetime_sessions(&sa, &sb))
        }

        ("POST", "/api/gate") => {
            let body: GateEvalReq = serde_json::from_slice(&req.body)?;
            let target_sess = state.repo.get_session(&body.session_id)?;
            let mut target_sums = Vec::new();
            for a in &target_sess.artifacts {
                if let Ok(s) = state.repo.load_summary(&a.summary_rel_path) {
                    target_sums.push(s);
                }
            }
            let mut base_sums = Vec::new();
            if let Some(ref bsid) = body.baseline_session_id {
                if !bsid.is_empty() {
                    if let Ok(bsess) = state.repo.get_session(bsid) {
                        for a in &bsess.artifacts {
                            if let Ok(s) = state.repo.load_summary(&a.summary_rel_path) {
                                base_sums.push(s);
                            }
                        }
                    }
                }
            }
            let budget = body
                .budget
                .unwrap_or_else(PerformanceBudget::default_recommended);
            let eval = evaluate_budget_gate(
                &target_sums,
                &base_sums,
                &budget,
                &body.session_id,
                body.baseline_session_id.as_deref(),
            );
            let md = eval.to_markdown();
            json_ok(&json!({
                "evaluation": eval,
                "markdown": md,
            }))
        }

        _ => bail!("Unknown endpoint: {} {}", req.method, req.path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_analysis::object_memory::build_synthetic_object_memory_snapshot;
    use unity_analysis::profiler::build_synthetic_pd3u_stream;
    use unity_snap_format::build_synthetic_unity_snapshot;

    fn http_get_json(addr: SocketAddr, path: &str) -> serde_json::Value {
        let mut s = TcpStream::connect(addr).unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).unwrap();
        let idx = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&buf[..idx]);
        assert!(head.contains(" 200 OK"), "HTTP failed for {path}: {head}");
        serde_json::from_slice(&buf[idx + 4..]).unwrap()
    }

    #[test]
    fn web_server_ingest_push_and_all_analysis_endpoints_roundtrip() {
        let tmp_dir = std::env::temp_dir().join(format!("ump_srv_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let snap_p = tmp_dir.join("test_scene.snap");
        let omem_p = tmp_dir.join("test_scene.omem");
        let raw_p = tmp_dir.join("test_scene.raw");
        fs::write(&snap_p, build_synthetic_unity_snapshot(true)).unwrap();
        fs::write(&omem_p, build_synthetic_object_memory_snapshot(true)).unwrap();
        fs::write(&raw_p, build_synthetic_pd3u_stream(24)).unwrap();

        let data_dir = tmp_dir.join("repo");
        let mut srv = start_server_background(ServerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            data_dir: data_dir.clone(),
            auto_scan_dir: None,
            max_cached_artifacts: 6,
        })
        .unwrap();
        let url = format!("http://{}", srv.local_addr);

        let meta = IngestMetaInput {
            session_id: Some("sess_e2e".to_string()),
            project: Some("ChentangGuard".to_string()),
            app_version: Some("1.2.0".to_string()),
            scene: Some("BossArena".to_string()),
            pinned_baseline: true,
            ..Default::default()
        };
        let r_snap = push_file_to_server(&url, &snap_p, &meta).unwrap();
        let r_omem = push_file_to_server(&url, &omem_p, &meta).unwrap();
        let r_raw = push_file_to_server(&url, &raw_p, &meta).unwrap();

        let snap_id = r_snap["summary"]["artifact_id"].as_str().unwrap().to_string();
        let omem_id = r_omem["summary"]["artifact_id"].as_str().unwrap().to_string();
        let raw_id = r_raw["summary"]["artifact_id"].as_str().unwrap().to_string();

        let health = http_get_json(srv.local_addr, "/api/health");
        assert_eq!(health["sessions_count"], 1);

        let cpu_deep = http_get_json(srv.local_addr, &format!("/api/cpu/deep?id={raw_id}&frames=2..18"));
        assert!(cpu_deep["deep"]["distribution"]["frame_count"].as_u64().unwrap() > 0);
        let swim = http_get_json(srv.local_addr, &format!("/api/cpu/swimlanes?id={raw_id}&max_frames=4"));
        assert!(!swim["lanes"].as_array().unwrap().is_empty());
        let sand = http_get_json(srv.local_addr, &format!("/api/cpu/sandwich?id={raw_id}&focus=PlayerLoop"));
        assert!(sand["calls"].as_u64().unwrap() > 0);

        let omem_deep = http_get_json(srv.local_addr, &format!("/api/omem/deep?id={omem_id}"));
        assert_eq!(omem_deep["deep"]["canonical_roots"].as_array().unwrap().len(), 5);
        assert!(omem_deep["total_entries"].as_u64().unwrap() > 0);
        let omem_search = http_get_json(
            srv.local_addr,
            &format!("/api/omem/search?id={omem_id}&offset=0&limit=5"),
        );
        assert!(omem_search["total_matched"].as_u64().unwrap() > 0);
        assert!(!omem_search["items"].as_array().unwrap().is_empty());

        let snap_ov = http_get_json(srv.local_addr, &format!("/api/snap/overview?id={snap_id}"));
        assert!(snap_ov["metadata"]["native_objects_count"].as_u64().unwrap() > 0);
        let snap_q = http_get_json(srv.local_addr, &format!("/api/snap/query?id={snap_id}&q=size:%3E64B%20offset:0%20limit:10"));
        assert!(snap_q["total_matched"].as_u64().unwrap() > 0);
        let first_nid = snap_q["rows"][0]["node_id"].as_u64().unwrap();
        let snap_node = http_get_json(
            srv.local_addr,
            &format!("/api/snap/node?id={snap_id}&target=%23{first_nid}"),
        );
        assert_eq!(snap_node["node_id"].as_u64().unwrap(), first_nid);
        let snap_w = http_get_json(srv.local_addr, &format!("/api/snap/waste?id={snap_id}"));
        assert!(snap_w["total_wasted_bytes"].as_u64().unwrap() > 0);
        let snap_m = http_get_json(srv.local_addr, &format!("/api/snap/memmap?id={snap_id}"));
        assert!(!snap_m["blocks"].as_array().unwrap().is_empty());

        let cmp_cpu = http_get_json(
            srv.local_addr,
            &format!("/api/compare/cpu?left={raw_id}&right={raw_id}&frames_a=1..10&frames_b=11..20"),
        );
        assert_eq!(cmp_cpu["overlaid_histogram"].as_array().unwrap().len(), 14);

        let trends = http_get_json(srv.local_addr, "/api/trends");
        assert_eq!(trends["points"].as_array().unwrap().len(), 1);

        // Verify independent per-format artifact, trend, and budget endpoints
        for fmt in ["raw", "omem", "snap"] {
            let arts = http_get_json(srv.local_addr, &format!("/api/artifacts?format={fmt}"));
            assert_eq!(arts["artifacts"].as_array().unwrap().len(), 1);
            assert_eq!(arts["artifacts"][0]["format"].as_str().unwrap(), fmt);
            let ftrends = http_get_json(srv.local_addr, &format!("/api/trends/format?format={fmt}"));
            assert_eq!(ftrends["points"].as_array().unwrap().len(), 1);
            let fbud = http_get_json(srv.local_addr, &format!("/api/budget/default?format={fmt}"));
            assert!(fbud.is_object());
        }

        srv.stop();
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
