// ============================================================================
// Unity Profiler — Unity, native memory and platform CPU workspaces
// ============================================================================

const STATE = {
  lang: "zh",
  module: "raw",
  captureModalTab: "file", // "live" | "file"
  discoveredDevices: [],

  raw: {
    artifacts: [],
    activeId: "",
    view: "archive", // "archive" | "analyze" | "compare" | "trend"
    flameMode: "left_heavy", // "left_heavy" | "swimlanes" | "inverted" | "sandwich"
    frameRange: "",


    parentFilter: "",
    flameSearch: "",
    sortCol: "self_mean_ms",
    sortAsc: false,
    markerSearch: "",
    swimStart: null,
    swimEnd: null,
    compLeft: "",
    compRight: "",
    compFramesA: "",
    compFramesB: "",
    compShowUnchanged: false,
    trendPickA: null,
    filterScene: "",
  },

  omem: {
    artifacts: [],
    activeId: "",
    view: "archive", // "analyze" | "compare" | "archive" | "trend"
    mode: "category",
    search: "",
    classFilter: "",
    rootFilter: "",
    offset: 0,
    expandedRoots: { Assets: true, "Scene Memory": true, "Not Saved": false, "Builtin Resources": false, Other: false },
    selectedIdx: null,
    inspectHistory: [],
    activeDupIds: null,
    compareSub: "diff", // "diff" | "leak3"
    compLeft: "",
    compRight: "",
    compRet: "",
    compShowUnchanged: false,
    trendPickA: null,
    filterScene: "",
  },

  snap: {
    artifacts: [],
    activeId: "",
    view: "archive", // "trend" | "summary" | "query" | "waste_memmap" | "compare" | "archive"
    query: "size:>256KB",
    offset: 0,
    limit: 80,
    uoSearch: "",
    wasteTab: "dups", // "dups" | "rw" | "strings" | "sparse" | "empty"
    mergeTarget: "size:>256KB",
    memCatFilter: "All",
    selectedNode: null,
    inspectHistory: [],
    compareSub: "diff", // "diff" | "leak3"
    compLeft: "",
    compRight: "",
    compRet: "",
    compShowUnchanged: false,
    trendPickA: null,
    filterScene: "",
  },

  ...Object.fromEntries(Object.keys(platformCpu).map(cpuSource=>[cpuSource,{cpuSource,items:[],view:"archive",filters:{}}])),
  android:{items:[],view:"archive"},
  native: {items:[],view:"archive",activeId:""},
  alt: {
    sessions: [],
    agents: [],
    activeId: "",
    view: "archive", // "archive" | "trend" | "overview" | "assets" | "owners" | "bundles" | "preload" | "diagnostics" | "compare"
    seq: null,
    assetSearch: "",
    includeDestroyed: false,
    selectedRuntimeId: null,
    detailTab: "holds", // "holds" | "history" | "deps" | "ops" | "mem"
    simReport: null,
    simOwnerId: null,
    highlightBundleId: null,
    hideEmptyBundles: true,
    compLeft: "",
    compRight: "",
  },
};

function t(zh, en) { return STATE.lang === "zh" ? zh : en; }
function localizeBackendText(s) {
  const raw = String(s ?? "");
  if (!raw) return raw;
  const gradeMatch = raw.match(/^([A-F])\s*\((.+?)\s*\/\s*(.+?)\)$/);
  if (gradeMatch) {
    return STATE.lang === "zh" ? `${gradeMatch[1]} (${gradeMatch[2].trim()})` : `${gradeMatch[1]} (${gradeMatch[3].trim()})`;
  }
  if (STATE.lang === "zh") {
    return raw
      .replace(/^Editor capture detected$/, "检测到 Unity Editor 编辑器抓包")
      .replace(/^Memory usage in the Unity Editor mixes Edit Mode & Play Mode assets\. Profile a Development Player build for accurate target metrics\.$/, "Editor 内存混杂了编辑器资产与运行态资产，建议连接真机 Development Player 采集以获取精准目标指标。")
      .replace(/^Legacy snapshot format \(< v11\)$/, "旧版快照格式 (< v11)")
      .replace(/^Snapshot lacks ProfileTargetInfo and MemoryStats chapters\.$/, "该快照缺少 ProfileTargetInfo 与 MemoryStats 元数据章节。")
      .replace(/^System Allocator is active$/, "当前启用了系统默认分配器 (System Allocator)")
      .replace(/^Dynamic Heap Allocator is generally more efficient and tracks Native Object regions accurately\.$/, "Dynamic Heap Allocator 通常具备更高分配效率并能精确追踪 Native 内存分区。")
      .replace(/^Partial CaptureFlags \(missing: (.+)\)$/, "采集标志不完整 (缺少: $1)")
      .replace(/^Pass CaptureFlags::all\(\) when calling MemoryProfiler\.TakeSnapshot for complete Native \+ Managed cross-referencing\.$/, "调用 MemoryProfiler.TakeSnapshot 时建议传入 CaptureFlags.All 以保留完整 Native + Managed 交叉引用。")
      .replace(/^(\d+) Leaked Managed Shell\(s\) retaining (.+) bytes$/, "$1 个残留托管空壳 (Leaked Managed Shells) 锁死 $2")
      .replace(/^Destroyed UnityEngine\.Object C# wrappers \(`m_CachedPtr == 0`\) are still referenced on the managed heap, preventing GC of their managed subgraphs!$/, "已 Destroy 的 UnityEngine.Object C# 包装壳 (`m_CachedPtr == 0`) 仍被托管堆强引用，阻碍其托管子图被 GC 回收！")
      .replace(/^(\d+) Potential Duplicate Asset Group\(s\) wasting (.+)$/, "$1 组疑似同源重复驻留资产，白白浪费 $2")
      .replace(/^Multiple NativeObjects share identical type, name, and byte size \(commonly caused by AssetBundle \+ Resources duplication\)\.$/, "多个 NativeObject 具有相同类型、名称与字节大小（常见于 AssetBundle 与 Resources 双重加载或未共享依赖包）。")
      .replace(/^(\d+) unique Texture\/Mesh asset\(s\) have Read\/Write Enabled \(saves ~(.+) CPU copy; (\d+) total \/ (.+)\)$/, "$1 个非重复 Texture/Mesh 开启了 Read/Write（关闭约省 $2 CPU 副本；含重复共 $3 个 / $4）")
      .replace(/^CPU-readable textures and meshes keep an extra copy in CPU RAM alongside GPU VRAM \(duplicate copies excluded to avoid double-counting\)\.$/, "开启 Read/Write 会在 GPU 显存外额外保留一份 CPU 内存副本（已自动剔除与重复资产重叠的项，避免双计）。")
      .replace(/^(\d+) Unity Profiler capture-screenshot RenderTexture\(s\) \((.+)\)$/, "$1 个 Unity Profiler 抓包截图缓存 RenderTexture ($2)")
      .replace(/^ProfilerScreenshot\* RenderTextures are created by Unity MemoryProfiler during snapshot capture and are not gameplay memory leaks\.$/, "ProfilerScreenshot* 是 Unity MemoryProfiler 抓快照瞬间生成的截屏纹理，属于采集开销而非业务内存泄漏。")
      .replace(/^Snapshots originate from different \(or unknown\) runtime sessions; InstanceIDs and raw addresses are not 1:1 comparable\.$/, "两份快照来自不同运行进程会话（Session GUID 不同）：将按类型与名称对齐对比，InstanceID 与原始地址不做 1:1 比对。")
      .replace(/^Unity version changed: '(.+)' vs '(.+)'\.$/, "Unity 引擎版本不同：'$1' vs '$2'。")
      .replace(/^CaptureFlags differ: (.+) vs (.+)\.$/, "快照采集标志 (CaptureFlags) 不同：$1 vs $2。")
      .replace(/^Target B includes (\d+) Unity Profiler capture-screenshot RenderTexture\(s\) \((.+)\) — profiler capture overhead rather than gameplay leak\.$/, "注意：Target B 包含 $1 个 Unity Profiler 抓包截屏纹理 ProfilerScreenshot*（共 $2），属于抓包工具瞬时开销而非业务新增泄漏。");
  }
  return raw
    .replace(/ — 锁死保留内存 \(Retained\): /g, " — Retained: ")
    .replace(/ \| 引用链: /g, " | Path: ")
    .replace(/ 存在 (\d+) 份相同副本（单份 ([^，]+)，白白浪费 ([^，]+)，InstanceIDs: ([^\）]+?)(\s*\.\.\.\s*共 (\d+) 个)?）/g, (_, cnt, each, wst, ids, _suf, tot) => ` has ${cnt} identical copies (each ${each}, wasted ${wst}, IDs: ${ids}${tot ? ` ... ${tot} total` : ""})`)
    .replace(/ — 当前占用 ([^（]+)（关闭 Read\/Write 约省 ([^）]+) CPU 内存）/g, " — uses $1 (disabling Read/Write saves ~$2 CPU RAM)")
    .replace(/, 未压缩 RGBA32\/RGB24\) — 占用 /g, ", uncompressed RGBA32/RGB24) — uses ")
    .replace(/（改用 ASTC\/BC7 约省 ([^）]+)）/g, " (ASTC/BC7 saves ~$1)")
    .replace(/ 独占支配内存 \(Retained\): /g, " Retained: ")
    .replace(/GC 堆已用 ([^/]+)\/ 预留 ([^（]+)（利用率 ([^，]+)，空闲碎片预留 ([^）]+)）/g, "GC Heap used $1/ reserved $2 (utilization $3, free fragmented $4)")
    .replace(/ — 空槽位 (\d+\/\d+) \(([^，]+)，闲置浪费 ([^）]+)\)/g, " — null slots $1 ($2, wasted $3)")
    .replace(/ 重复驻留 (\d+) 份（浪费 ([^，]+)，示例地址 ([^）]+)）/g, " duplicated $1x (wasted $2, sample $3)")
    .replace(/分类 \[([^\]]+)\]:/g, "Category [$1]:")
    .replace(/类型增长 \[([^\]]+)\]: 数量 ([^,]+), 保留大小 \(Retained\) /g, "Type growth [$1]: count $2, Retained ")
    .replace(/新增未释放 Native 对象: /g, "New NativeObject: ")
    .replace(/净增长 /g, "net growth ")
    .replace(/净增 /g, "net +")
    .replace(/恶化 /g, "regressed ")
    .replace(/总内存/g, "Total Memory")
    .replace(/帧耗时/g, "Frame Time");
}
function eventValue(v) { return esc(JSON.stringify(v ?? "")); }
function esc(s) { return String(s ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;"); }
function fmtBytes(b) {
  const neg = Number(b || 0) < 0 ? "-" : "";
  const v = Math.abs(Number(b || 0));
  if (v >= 1073741824) return neg + (v / 1073741824).toFixed(2) + " GiB";
  if (v >= 1048576) return neg + (v / 1048576).toFixed(2) + " MiB";
  if (v >= 1024) return neg + (v / 1024).toFixed(2) + " KiB";
  return neg + Math.round(v) + " B";
}
function fmtSignedBytes(b) {
  const n = Number(b || 0);
  return (n > 0 ? "+" : "") + fmtBytes(n);
}
function fmtByteSeconds(mibS) {
  const num = Number(mibS || 0);
  const neg = num < 0 ? "-" : "";
  const v = Math.abs(num);
  if (v === 0) return "0 B·s";
  if (v >= 0.1) return neg + v.toFixed(2) + " MiB·s";
  const kibS = v * 1024;
  if (kibS >= 0.05) return neg + kibS.toFixed(2) + " KiB·s";
  return neg + Math.max(1, Math.round(v * 1048576)) + " B·s";
}

async function responseJson(res) {
  if(!/\bjson\b/i.test(res.headers.get("content-type")||""))
    throw Error("HTTP "+res.status+" · "+t("响应不是 JSON","Expected JSON"));
  const data = await res.json();
  if(!res.ok)throw Error(data?.error || "HTTP "+res.status);
  return data;
}

async function apiGet(url) {
  const res = await fetch(url);
  const data = await responseJson(res);
  return data;
}
async function apiPost(url, bodyObj) {
  const res = await fetch(url, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(bodyObj),
  });
  const data = await responseJson(res);
  return data;
}

const tipEl = document.getElementById("tooltip");
function showTip(ev, text) {
  tipEl.textContent = text;
  tipEl.style.display = "block";
  const x = Math.min(ev.clientX + 14, window.innerWidth - tipEl.offsetWidth - 8);
  const y = Math.min(ev.clientY + 14, window.innerHeight - tipEl.offsetHeight - 8);
  tipEl.style.left = Math.max(8, x) + "px";
  tipEl.style.top = Math.max(8, y) + "px";
}
function hideTip() { tipEl.style.display = "none"; }

let operationReading=false, operationVersion="";
async function refreshOperations(){
  if(operationReading||document.hidden)return;
  operationReading=true;
  const button=document.getElementById("operationStatus"),dialog=document.getElementById("operationDialog");
  const rows=document.getElementById("operationRows");
  try{
    const {active}=await apiGet("/api/capture/operations");
    button.textContent=t("任务","Jobs")+" · "+active.length;
    button.classList.toggle("busy",active.length>0);
    button.title=active.map(r=>[r.kind,r.device,r.app,r.phase].join(" · ")).join("\n");
    if(!dialog.open)return;
    const notice=document.getElementById("operationMessage");
    if(notice.dataset.job&&!active.some(r=>r.job===notice.dataset.job)){
      notice.textContent=t("该任务已结束。保存结果请查看原录制页面或文件列表。","Job ended. Check the recording page or file list for the result.");
      delete notice.dataset.job;
    }
    const version=JSON.stringify(active);
    if(version===operationVersion)return;
    operationVersion=version;
    if(!active.length){rows.textContent=t("当前工作台没有运行中的采集或启动任务。","No active capture or launch jobs on this workbench.");return;}
    rows.replaceChildren(...active.map(r=>{
      const line=document.createElement("article"),details=document.createElement("div");
      const title=document.createElement("strong"),target=document.createElement("div"),phase=document.createElement("div");
      title.textContent=r.kind+" · "+r.app;
      target.className=phase.className="sub";
      target.textContent=r.device;
      phase.textContent=r.phase+(r.since?" · "+new Date(r.since).toLocaleTimeString():"")+(r.job?" · "+r.job.slice(-8):"");
      details.append(title,target,phase);line.append(details);
      if(r.cancel){
        const stop=document.createElement("button");
        stop.className="btn";stop.textContent=r.kind==="CPU Profiler"?t("停止并保存","Stop and save"):t("取消采集","Cancel capture");
        stop.onclick=async()=>{
          if(!confirm([stop.textContent,r.kind,r.device,r.app,r.job].join(" · ")+"?"))return;
          stop.disabled=true;
          const msg=document.getElementById("operationMessage");
          const requested=r.job;
          msg.dataset.job=requested;
          try{
            const path=r.kind==="CPU Profiler"?"/api/capture/stop?job="+encodeURIComponent(r.job):"/api/memgraph/capture/"+(r.kind.startsWith("Android")?"android/":"")+"cancel";
            await apiPost(path,{job:r.job});
            if(msg.dataset.job!==requested)return;
            msg.textContent=t("已发送停止请求，等待任务结束。","Stop requested. Waiting for completion.");
          }catch(e){if(msg.dataset.job===requested){delete msg.dataset.job;msg.textContent=e.message;}stop.disabled=false;}
          operationVersion="";refreshOperations();
        };
        line.append(stop);
      }
      return line;
    }));
  }catch(e){
    button.textContent=t("任务 · 未知","Jobs · Unknown");button.title=e.message;
    operationVersion="";rows.textContent=e.message;
  }finally{operationReading=false;}
}
let inventoryGeneration=0;
async function refreshInventory(){
  const revision=++inventoryGeneration;
  const button=document.getElementById("operationRefresh"),area=document.getElementById("operationInventory");
  button.disabled=true;
  area.textContent="正在核实设备、Player 连接和授权应用…";
  const results=await Promise.allSettled(["/api/devices?timeout_ms=650","/api/memgraph/capture/targets","/api/memgraph/capture/android/targets"].map(url=>apiGet(url)));
  if(revision!==inventoryGeneration)return;
  button.disabled=false;
  const [connections,ios,android]=results.map(r=>r.value||{});
  const rows=new Map();
  function add(key,line){
    if(!rows.has(key))rows.set(key,new Set());
    rows.get(key).add(line);
  }
  for(const id of android.serials||[])add("Android · "+id,"ADB 在线");
  for(const d of connections.usb_targets||[]){
    const iphone=d.platform==="IosIproxy", key=(iphone?"iOS":"Android")+" · "+d.device_serial;
    add(key,iphone?"USB 在线 · 前台 App 未核实":"Player 连接 · "+d.package_or_socket);
    const block=connections.targets?.find(r=>r.endpoint===(iphone?"ios:"+d.device_serial:"android:"+d.device_serial+":"+d.package_or_socket))?.omem_block;
    if(block)add(key,"Object Memory · "+block);
  }
  for(const d of connections.targets||[])if(d.transport==="LAN")add(d.endpoint,d.label);
  for(const [key] of rows){
    const iosDevice=key.startsWith("iOS · ");
    if(!iosDevice&&!key.startsWith("Android · "))continue;
    const platform=iosDevice?ios:android;
    if(!platform.targets){add(key,"授权应用状态未知");continue;}
    const apps=platform.targets.filter(t=>key===(iosDevice?"iOS · "+t.udid:"Android · "+t.serial));
    if(!apps.length)add(key,"未匹配已安装的授权应用");
    for(const t of apps){
      const mode=iosDevice?"Malloc Stack Logging":t.system?"系统映射":t.package?"Perfetto":"独立探针";
      const ready=iosDevice?ios.installed:t.system?android.system_ready:!t.package||android.perfetto;
      add(key,[t.bundle||t.package||"UP Allocation Probe",t.build?.slice(0,12),mode+(ready?" · 工具已检测":" · 工具缺失")].filter(Boolean).join(" · "));
    }
  }
  for(const warning of android.warnings||[])add("Android 采集检查",warning);
  results.forEach((r,i)=>{if(r.status==="rejected")add(["设备发现","iOS","Android"][i]+" · 核验失败",r.reason.message);});
  area.replaceChildren();
  for(const [key,values] of rows){
    const article=document.createElement("article"),title=document.createElement("strong");
    title.textContent=key;article.append(title);
    for(const text of values){const line=document.createElement("div");line.textContent=text;article.append(line);}
    area.append(article);
  }
  if(!rows.size)area.textContent="未发现设备";
  area.append(document.createTextNode("最近检查 "+new Date().toLocaleTimeString()+" · 启动和采集前会再次核验目标"));
}
function openOperations(){
  operationVersion="";
  delete document.getElementById("operationMessage").dataset.job;
  document.getElementById("operationMessage").textContent="";
  document.getElementById("operationRows").textContent=t("正在核实任务…","Loading jobs…");
  document.getElementById("operationTitle").textContent=t("设备与采集任务","Device jobs");
  document.getElementById("operationScope").textContent=t(
    "这里只显示当前服务的任务。其他服务、Unity Editor 和外部工具的占用情况未知。同一设备的 USB 与网络连接若无法确认是同一台设备，也无法保证互斥。",
    "Only jobs on this service are shown. Other services, Unity Editor and external tools may also be using the device. USB and network connections can conflict when the device identity cannot be matched."
  );
  document.getElementById("operationDialog").showModal();
  refreshInventory();
  refreshOperations();
}

function updateHeaderChrome() {
  document.body.dataset.module = STATE.module;
  document.getElementById("brandTitle").textContent = t("Unity 性能分析套件", "Unity Performance Suite");
  document.getElementById("navRawLbl").textContent = t("⚡ CPU Profiler (.raw)", "⚡ CPU Profiler (.raw)");
  document.getElementById("navOmemLbl").textContent = t("🧩 Object Memory (.omem)", "🧩 Object Memory (.omem)");
  document.getElementById("navSnapLbl").textContent = t("🔬 Memory Snapshot (.snap)", "🔬 Memory Snapshot (.snap)");
  document.getElementById("navAltLbl").textContent = t("🔗 Asset Lifetime (.alt)", "🔗 Asset Lifetime (.alt)");
  document.getElementById("cntRaw").textContent = String(STATE.raw.artifacts.length);
  document.getElementById("cntOmem").textContent = String(STATE.omem.artifacts.length);
  document.getElementById("cntSnap").textContent = String(STATE.snap.artifacts.length);
  document.getElementById("cntNative").textContent = String(STATE.native.items.length);
  document.getElementById("cntAndroid").textContent = String(STATE.android.items.length);
  document.getElementById("cntAlt").textContent = String(STATE.alt.sessions.length);

  document.querySelectorAll("#moduleNav .mod-btn").forEach(btn => {
    const active = btn.dataset.mod === STATE.module;
    btn.classList.toggle("active", active);
    const label = btn.querySelector("span[id^=nav]")?.textContent || "";
    btn.setAttribute("aria-pressed", String(active));
    btn.setAttribute("aria-label", label);
    btn.title = label;
  });

  for(const key of Object.keys(platformCpu))document.getElementById("cnt-"+key).textContent=STATE[key].items.length;
  const capBtn = document.getElementById("btnCaptureAction");
  capBtn.hidden=false;
  if (STATE.module === "raw") capBtn.textContent = t("🎥 真机录制 / 导入 .raw", "🎥 Capture / Import .raw");
  else if (STATE.module === "omem") capBtn.textContent = t("📸 真机采样 / 导入 .omem", "📸 Sample / Import .omem");
  else if (STATE.module === "snap") capBtn.textContent = t("💾 真机录制 / 导入 .snap", "💾 Capture / Import .snap");
  else if(STATE[STATE.module].cpuSource)capBtn.textContent=platformAction(STATE.module);
  else if(STATE.module==="native")capBtn.textContent=t("真机录制 / 导入 .memgraph","Capture / Import .memgraph");
  else if(STATE.module==="android")capBtn.textContent=t("真机录制 / 导入 Android JSON","Capture / Import Android JSON");
  else capBtn.textContent = t("🎛 真机录制 / 导入 .alt", "🎛 Control / Import .alt");

  document.getElementById("btnLang").textContent = STATE.lang === "zh" ? "🌐 EN" : "🌐 中文";
}

function toggleLang() {
  STATE.lang = STATE.lang === "zh" ? "en" : "zh";
  refreshOperations();
  renderApp();
}

// The trend set and comparison baseline are independent, including across pages.
function captureListState(state){
  return state.captureList??={filters:{platform:[],tier:[],device:[],time:"all",start:"",end:""},
    excluded:[],baseline:"",page:0,search:"",extra:""};
}
function matchesCapture(a,search){
  return !search||[a.artifact_id,a.original_filename,a.project,a.scene,a.app_version,a.device_model,a.keywords].join(" ").toLowerCase().includes(search);
}
function captureScope(records,nav,all=records){
  const filtered=visibleCpuRecords(records,nav.filters);
  const excluded=new Set(nav.excluded);
  const included=filtered.filter(a=>!excluded.has(a.artifact_id));
  const baseline=all.find(a=>a.blob_available&&a.artifact_id===nav.baseline);
  const pages=Math.max(1,Math.ceil(filtered.length/30));
  nav.page=Math.max(0,Math.min(pages-1,nav.page));
  return {filtered,included,baseline,pages,page:filtered.slice(nav.page*30,nav.page*30+30)};
}
function includeCaptures(nav,rows,include){
  const excluded=new Set(nav.excluded);
  for(const {artifact_id:id} of rows)include?excluded.delete(id):excluded.add(id);
  nav.excluded=[...excluded];
}
function compareCapture(nav,baseline,id,open){
  if(!baseline){nav.baseline=id;return;}
  if(baseline.artifact_id!==id)open(baseline.artifact_id,id);
}
function returnCapture(){
  const from=history.state?.captureFrom;
  if(from?.startsWith("#/"+STATE.module+"/")&&from!==location.hash)history.back();
  else switchModuleView("archive");
}
function archiveBack(){
  return `<button class="btn" onclick="returnCapture()">← ${t("返回","Back")}</button>`;
}
function syncHash(push=false) {
  const m = STATE.module;
  const ms = STATE[m];
  if (m === "raw") { saveCpuRoute(); return; }
  if (m === "omem") { writeCaptureRoute(omUrl(),push); return; }
  let h = `#/${m}/${ms.view}`;
  const params=new URLSearchParams();
  if(ms.view==="trend")for(const id of ms.trendIds||[])params.append("id",id);
  if(ms.view==="compare"){
    if(ms.compLeft)params.set("left",ms.compLeft);
    if(ms.compRight)params.set("right",ms.compRight);
    if(m==="snap"&&ms.compareSub==="leak3")params.set("ret",ms.compRet);
  }
  if(params.size)h+="?"+params;
  if (ms.activeId && ms.view !== "trend" && ms.view !== "compare" && ms.view !== "archive") {
    h += `/${encodeURIComponent(ms.activeId)}`;
    if (m === "raw" && STATE.raw.frameRange) h += `?frames=${encodeURIComponent(STATE.raw.frameRange)}`;
    if (m === "alt" && STATE.alt.seq != null) h += `?seq=${STATE.alt.seq}`;
  }
  if(ms.cpuSource && ms.view==="report"){
    const filters=new URLSearchParams(ms.filters);
    if(filters.size)h+="?"+filters;
  }
  writeCaptureRoute(h,push);
}
function writeCaptureRoute(h,push) {
  if(push&&location.hash!==h){
    history.replaceState({...history.state,scrollY:globalThis.scrollY||0},"",location.hash);
    history.pushState({captureFrom:location.hash},"",h);
  }
  else history.replaceState(history.state,"",h);
}

async function refreshFormatArtifacts(fmt) {
  const ms = STATE[fmt];
  const qs = new URLSearchParams({ format: fmt });
  const res = await apiGet(`/api/artifacts?${qs.toString()}`);
  ms.artifacts = (res.artifacts || []).map(a=>({...a,captured_at_utc:a.captured_at_utc??a.payload?.captured_at_utc}));
  if (!ms.artifacts.some(a => a.artifact_id === ms.activeId)) {
    const firstWithBlob = ms.artifacts.find(a => a.blob_available) || ms.artifacts[0];
    ms.activeId = firstWithBlob ? firstWithBlob.artifact_id : "";
  }
}

async function refreshLifetimeSessions() {
  const res = await apiGet("/api/lifetime/sessions");
  STATE.alt.sessions = res.sessions || [];
  STATE.alt.agents = res.agents || [];
  if (!STATE.alt.sessions.some(s => s.session_id === STATE.alt.activeId)) {
    STATE.alt.activeId = STATE.alt.sessions[0] ? STATE.alt.sessions[0].session_id : "";
  }
}

async function refreshAllCounts() {
  await Promise.all([
    refreshFormatArtifacts("raw"),
    refreshFormatArtifacts("omem"),
    refreshFormatArtifacts("snap"),
    refreshLifetimeSessions(),
    nativeRefresh().catch(()=>{}),
    ...Object.keys(platformCpu).map(key=>platformList(key).catch(error=>STATE[key].error=error)),
  ]);
  updateHeaderChrome();
}

let navigationEpoch=0;
async function switchModule(mod, viewOverride, artifactIdOverride) {
  const token=++navigationEpoch;
  hideTip();
  const previous = STATE.module;
  if (previous === "raw") saveCpuRoute();
  STATE.module = mod;
  try {
  if(STATE[mod].cpuSource)await platformList(mod);
  else if(mod==="native"||mod==="android")await nativeRefresh();
  else if (mod === "alt") await refreshLifetimeSessions();
  else if(mod!=="android")await refreshFormatArtifacts(mod);
  } catch(error) {
    if(token===navigationEpoch)showWorkspaceError(document.getElementById("app"),error,()=>switchModule(mod,viewOverride,artifactIdOverride));
    return;
  }
  if(token!==navigationEpoch||STATE.module!==mod)return;
  if (viewOverride) STATE[mod].view = viewOverride;
  else if(mod!=="raw")STATE[mod].view="archive";
  else if (mod === "raw") {
    STATE.raw.view = "archive";
    STATE.raw.frameRange = "";
    STATE.raw.navigationMetric = "";
  }
  if (artifactIdOverride) STATE[mod].activeId = artifactIdOverride;
  updateHeaderChrome();
  if (previous !== mod || !viewOverride && location.hash!==`#/${mod}/archive`) history.pushState(null, "", mod==="raw"?cpuRouteUrl(STATE.raw.view):`#/${mod}/${STATE[mod].view}`);
  syncHash();
  window.scrollTo(0,0);
  await renderApp();
}

function resetArtifactLocalState(mod) {
  if (mod === "raw") {
    Object.assign(STATE.raw, {
      frameRange: "",
      focusFrame: null,
      focusMarker: null,
      detailViewport: null,
      markerSelection: null,
      swimRowsByThread: null,
      fullTimelineScale: false,
      budgetExpanded: false,


      parentFilter: "",
      flameSearch: "",
      markerSearch: "",
      swimStart: null,
      swimEnd: null,
    });
  } else if (mod === "omem") {
    Object.assign(STATE.omem, {
      offset: 0,
      selectedIdx: null,
      inspectHistory: [],
      activeDupIds: null,
      search: "",
      classFilter: "",
      rootFilter: "",
    });
  } else if (mod === "snap") {
    Object.assign(STATE.snap, {
      offset: 0,
      selectedNode: null,
      inspectHistory: [],
      uoSearch: "",
    });
  } else if (mod === "alt") {
    Object.assign(STATE.alt, {
      seq: null,
      selectedRuntimeId: null,
      simReport: null,
      simOwnerId: null,
      highlightBundleId: null,
      assetSearch: "",
      includeDestroyed: false,
    });
  }
}

function switchModuleView(view, artifactId, push=true) {
  hideTip();
  const ms = STATE[STATE.module];
  ms.view = view;
  if (artifactId && artifactId !== ms.activeId) {
    resetArtifactLocalState(STATE.module);
    ms.activeId = artifactId;
  } else if (artifactId) {
    ms.activeId = artifactId;
  }
  syncHash(push);
  if(push)window.scrollTo(0,0);
  renderApp();
}

async function togglePinArtifact(artifactId, pinned) {
  await apiPost("/api/artifacts/update", { artifact_id: artifactId, pinned_baseline: pinned });
  await refreshFormatArtifacts(STATE.module);
  renderApp();
}

window.__windowCleanups = [];
window.__canvasRedraws = [];

function registerWindowListener(type, fn) {
  window.addEventListener(type, fn);
  window.__windowCleanups.push(() => window.removeEventListener(type, fn));
}

function cleanupTransientHandlers() {
  while (window.__windowCleanups.length) {
    try { window.__windowCleanups.pop()(); } catch (_) {}
  }
  window.__canvasRedraws = [];
}

function showWorkspaceError(app,error,retry) {
  app.innerHTML=`<div class="panel" role="alert"><h3>${t("加载出错","Error")}</h3><p>${esc(error.message)}</p><button class="btn">${t("重试","Retry")}</button></div>`;
  app.querySelector("button").onclick=retry;
}

function comparisonRows(mod, state) {
  let rows;
  if(mod==="alt") rows=state.sessions.map(r=>[r.session_id,r.original_filename||r.session_id]);
  else if(mod==="native"||mod==="android") rows=state.items.map(r=>[r.id,[nativeLabel(r),r.basis,r.checkpoint].filter(Boolean).join(" · ")]);
  else rows=state.artifacts.filter(r=>r.blob_available).map(r=>[r.artifact_id,r.original_filename||r.artifact_id]);
  const seen=new Set(), duplicates=new Set();
  for(const [,name] of rows){
    if(seen.has(name))duplicates.add(name);
    seen.add(name);
  }
  return rows.map(([id,name])=>[id,duplicates.has(name)?`${name} · ${id}`:name]);
}

function changeComparison(mod, state, left, right) {
  if(!left||!right||left===right)return false;
  if(mod==="raw"){
    const ranges=new Map([[state.compLeft,state.compFramesA],[state.compRight,state.compFramesB]]);
    state.compFramesA=ranges.get(left)||"";
    state.compFramesB=ranges.get(right)||"";
  }
  if(left===state.compRight&&right===state.compLeft){
    if(mod==="snap")state.diffPair=JSON.stringify([left,right]);
    if(mod==="omem"){
      const a={artifact_id:right}, b={artifact_id:left};
      omTabsState(b,a).tab=omTabsState(a,b).tab;
    }
  }
  Object.assign(state,{compLeft:left,compRight:right});
  return true;
}

function comparisonControls(host,mod,state) {
  const rows=comparisonRows(mod,state);
  const bar=document.createElement("div");
  bar.className="panel comparison-controls";
  const side=(key,other,label)=>`<label>${label}<select data-side="${key}" aria-label="${label}">
    <option disabled value="">—</option>${rows.map(([id,name])=>`<option value="${esc(id)}" ${state[key]===id?"selected":""} ${state[other]===id?"disabled":""}>${esc(name)}</option>`).join("")}</select></label>`;
  bar.innerHTML=side("compLeft","compRight",t("基线 A","Baseline A"))+
    `<button class="btn" aria-label="${t("交换基线与对照","Swap baseline and candidate")}">⇄ ${t("交换","Swap")}</button>`+
    side("compRight","compLeft",t("对照 B","Candidate B"));
  const update=(left,right)=>{
    if(!changeComparison(mod,state,left,right))return;
    syncHash();renderApp();
  };
  for(const select of bar.querySelectorAll("select")){
    select.value=state[select.dataset.side];
    select.onchange=()=>select.dataset.side==="compLeft"?update(select.value,state.compRight):update(state.compLeft,select.value);
  }
  const swap=bar.querySelector("button");
  swap.id=({raw:"cpuSwapCompare",omem:"omSwap"})[mod]||mod+"Swap";
  swap.onclick=()=>update(state.compRight,state.compLeft);
  host.append(bar);
}

async function renderApp() {
  hideTip();
  cleanupTransientHandlers();
  updateHeaderChrome();
  const token=++navigationEpoch, mod=STATE.module, state=STATE[mod];
  const host=document.getElementById("app"), app=document.createElement("div");
  host.replaceChildren();
  const loading=document.createElement("div");
  try {
    if(state.view==="compare"&&state.compareSub!=="leak3")comparisonControls(host,mod,state);
    loading.className="cpu-date-note";
    loading.setAttribute("role","status");
    loading.textContent=t("正在加载分析数据…","Loading analysis…");
    host.append(loading,app);
    if (STATE.module === "raw") await renderRawWorkspace(app);
    else if (STATE.module === "omem") await renderOmemWorkspace(app);
    else if (STATE.module === "snap") await renderSnapWorkspace(app);
    else if(STATE.module==="native"||STATE.module==="android")await nativeWorkspace(app);
    else if(state.cpuSource)await platformWorkspace(app,mod,state);
    else await renderAltWorkspace(app);
  } catch (err) {
    if(token===navigationEpoch)showWorkspaceError(host,err,renderApp);
  } finally { loading.remove(); }
}

function renderEmptyFormatHero(fmt) {
  const meta = {
    raw: {
      icon: "⚡",
      title: t("暂无 CPU Profiler (.raw) 帧录制数据", "No CPU Profiler (.raw) Captures Yet"),
      desc: t("CPU Profiler (.raw) 专用于逐帧耗时、多线程纳秒泳道、Left-Heavy 火焰图、四分位分布与卡顿尖峰分析。可直接连接 USB/局域网 Unity 真机录制帧流，或导入本地 .raw 文件。", "Dedicated to per-frame timing, multi-thread swimlanes, flamegraphs, quartile histograms, and jank spike diagnosis. Record live from a Unity device or import a .raw file."),
      btn: t("🎥 立即录制真机帧流 / 导入 .raw", "🎥 Capture Live .raw / Import File"),
    },
    omem: {
      icon: "🧩",
      title: t("暂无 Object Memory (.omem) 采样快照", "No Object Memory (.omem) Samples Yet"),
      desc: t("Object Memory (.omem) 对应 Unity Profiler Memory 模块的轻量 Take Sample，专用于五大根分类树、孤儿未引用资产 (UnloadUnusedAssets)、AssetBundle 包头与 Referenced By 引用链溯源。", "Lightweight Unity Object 'Take Sample' analyzer for the 5 Canonical Roots, Orphan Assets, AssetBundles, and Referenced By retention chains."),
      btn: t("📸 立即真机 Take Sample / 导入 .omem", "📸 Take Live .omem Sample / Import File"),
    },
    snap: {
      icon: "🔬",
      title: t("暂无 Memory Snapshot (.snap) 全量堆快照", "No Memory Snapshot (.snap) Captures Yet"),
      desc: t("Memory Snapshot (.snap) 专用于完整虚拟内存账本、Managed/IL2CPP 托管堆支配树、OQL 查询、C# 字段检视 (dumpobj)、6 类内存浪费审计与 64-bit 虚拟地址空间碎片分析。", "Full VM, Native & Managed heap analyzer with 2D Dominator Treemap, OQL, C# field inspection, waste audit, and 64-bit Virtual Memory Map."),
      btn: t("💾 立即抓取真机堆快照 / 导入 .snap", "💾 Capture Live .snap / Import File"),
    },
  }[fmt];

  return `<div class="empty-hero">
    <div style="font-size:34px;margin-bottom:8px">${meta.icon}</div>
    <h3>${meta.title}</h3>
    <p>${meta.desc}</p>
    <button class="btn btn-primary" onclick="openCaptureModal('${fmt}')">${meta.btn}</button>
  </div>`;
}

// ============================================================================
// WORKSPACE 1: ⚡ CPU PROFILER (.raw) — Time-Stream & Frame Analyzer Paradigm
// ============================================================================

const cpuNavigation = {
  filters: { platform: [], tier: [], device: [], time: "all", start: "", end: "" },
  excluded: [], page: 0, baseline: "", trendFilters: null, trendExcluded: [],
  metric: "", records: [], loading: null, summaryError: "", reindexing: false, reindexResult: "",
};

function setSidebarCollapsed(collapsed) {
  document.body.classList.toggle("module-sidebar-collapsed", collapsed);
  const b = document.getElementById("moduleNavToggle");
  b.setAttribute("aria-expanded", String(!collapsed));
  b.textContent = collapsed ? "☰" : "‹";
  b.title = collapsed ? t("展开模块栏", "Expand modules") : t("收起模块栏", "Collapse modules");
  try { localStorage.setItem("uprof.sidebarCollapsed", collapsed ? "1" : "0"); } catch (_) {}
  requestAnimationFrame(() => {
    for (const redraw of window.__canvasRedraws || []) redraw();
  });
}

function cpuWorkspaceState() {
  const { filters, excluded, page, baseline, search, trendFilters, trendExcluded, metric } = cpuNavigation;
  return JSON.parse(JSON.stringify({ filters, excluded, page, baseline, search, trendFilters, trendExcluded, metric,
    artifact: STATE.raw.activeId, frames: STATE.raw.frameRange, compLeft: STATE.raw.compLeft,
    compRight: STATE.raw.compRight, compFramesA: STATE.raw.compFramesA, compFramesB: STATE.raw.compFramesB,
    compShowUnchanged: STATE.raw.compShowUnchanged, compareUi: STATE.raw.compareUi, compareFocus: STATE.raw.compareFocus,
    flameMode: STATE.raw.flameMode, purpose: STATE.raw.navigationMetric || "", scrollY: window.scrollY }));
}

function cpuRouteUrl(view) {
  const rs = STATE.raw, params = new URLSearchParams();
  let path = "#/raw/" + view;
  if (view === "analyze" && rs.activeId) {
    path += "/" + encodeURIComponent(rs.activeId);
    if (rs.frameRange) params.set("frames", rs.frameRange);
    if (rs.navigationMetric) params.set("metric", rs.navigationMetric);
  } else if (view === "compare") {
    for (const [k, v] of Object.entries({ left: rs.compLeft, right: rs.compRight, a: rs.compFramesA, b: rs.compFramesB, unchanged: rs.compShowUnchanged ? "1" : "" })) if (v) params.set(k, v);
  } else if (view === "trend") {
    for (const [k, v] of Object.entries(cpuNavigation.trendFilters || cpuNavigation.filters)) {
      if (Array.isArray(v)) v.forEach(x => params.append(k, x));
      else if (v && v !== "all") params.set(k, v);
    }
    if(cpuNavigation.trendSearch)params.set("search",cpuNavigation.trendSearch);
    for (const id of cpuNavigation.trendExcluded) params.append("exclude", id);
    if (cpuNavigation.metric) params.set("metric", cpuNavigation.metric);
  }
  return path + (params.size ? "?" + params : "");
}

function saveCpuRoute() {
  const existing = history.state?.uprofCpu;
  history.replaceState({ ...(history.state || {}), uprofCpu: { from: existing?.from || null, snapshot: cpuWorkspaceState() } }, "", cpuRouteUrl(STATE.raw.view));
}

async function navigateCpu(view, { id, frames = "", marker = "", metric = "", focus = null } = {}) {
  saveCpuRoute();
  const from = STATE.raw.view;
  STATE.raw.view = view;
  if (view === "analyze") {
    resetArtifactLocalState("raw");
    STATE.raw.activeId = id;
    STATE.raw.frameRange = frames;
    STATE.raw.flameSearch = marker;
    STATE.raw.navigationMetric = metric;
    STATE.raw.compareFocus = focus;
  }
  hideTip();
  history.pushState({ uprofCpu: { from, snapshot: cpuWorkspaceState() } }, "", cpuRouteUrl(view));
  window.scrollTo(0, 0);
  await renderApp();
  if (metric && view === "analyze") {
    const target = [...document.querySelectorAll("[data-cpu-budget-metric]")].find(el => el.dataset.cpuBudgetMetric === metric);
    if (target) {
      const section = target.closest("#cpuBudgetDetails");
      if (section) {
        STATE.raw.budgetExpanded = true;
        section.open = true;
      }
      target.classList.add("cpu-metric-focus");
      target.scrollIntoView({block:"nearest"});
    }
  }
}

function restoreCpuRoute(snapshot) {
  if (!snapshot) return;
  for (const name of ["filters", "excluded", "page", "baseline", "search", "trendFilters", "trendExcluded", "metric"]) {
    if (snapshot[name] !== undefined) cpuNavigation[name] = snapshot[name];
  }
  for (const name of ["compLeft", "compRight", "compFramesA", "compFramesB", "compShowUnchanged", "flameMode", "compareUi", "compareFocus"]) {
    if (snapshot[name] !== undefined) STATE.raw[name] = snapshot[name];
  }
}

function returnCpu() {
  if (history.state?.uprofCpu?.from) { history.back(); return; }
  STATE.raw.view = "archive";
  STATE.raw.frameRange = "";
  STATE.raw.navigationMetric = "";
  saveCpuRoute();
  window.scrollTo(0, 0);
  renderApp();
}

function openCpuDetails(id, frames = "", marker = "", metric = "") {
  return navigateCpu("analyze", { id, frames, marker, metric });
}

async function refreshCpuNavigation() {
  if (cpuNavigation.loading) return cpuNavigation.loading;
  cpuNavigation.loading = apiGet("/api/cpu/workbench")
    .then(({ records }) => {
      if (!Array.isArray(records)) throw new Error(t("摘要响应格式不正确。", "Invalid summary response."));
      cpuNavigation.records = records;
      cpuNavigation.summaryError = "";
    })
    .catch(err => {
      cpuNavigation.records = [];
      cpuNavigation.summaryError = String(err.message || err);
    })
    .finally(() => { cpuNavigation.loading = null; });
  return cpuNavigation.loading;
}

const cpuUnknown = "__unknown__";
const cpuDateMs = a => Date.parse(a.captured_at_utc || "");
const cpuMetricNumber = v => typeof v === "number" && Number.isFinite(v);
const cpuGroups = ["platform", "tier", "device"];
const cpuFilterKey = (a, k) => k === "device" ? (a.device_model ? a.platform + "\u241f" + a.device_model : cpuUnknown) : a[k] || cpuUnknown;
const cpuDateLabel = a => trendDate(a)?.full ?? t("采集时间未知","Unknown capture time");

function getCpuRecords() {
  const extra = new Map(cpuNavigation.records.map(r => [r.artifact_id, r]));
  return STATE.raw.artifacts.map(a => {
    const m = a.payload || {};
    const r = extra.get(a.artifact_id);
    return { ...a, ...r, ...(r ? {} : {
      device_model: null, tier: null, captured_at_utc: m.captured_at_utc??null, rule_version: null,
      metrics: [
        { id:"fps", label:"FPS", stat:"mean", unit:"FPS", value:m.avg_fps ?? null },
        { id:"frame_time", label:t("整帧耗时", "Frame Time"), stat:"p95", unit:"ms", value:m.p95_frame_ms ?? null },
      ],
    }) };
  }).sort((a, b) => (cpuDateMs(b) || 0) - (cpuDateMs(a) || 0) || a.artifact_id.localeCompare(b.artifact_id));
}

function matchCpuFilter(a, filters, keys = cpuGroups) {
  return keys.every(k => !filters[k]?.length || filters[k].includes(cpuFilterKey(a, k)));
}

function visibleCpuRecords(records, filters) {
  const now = new Date();
  const age = filters.time === "7" ? 7 : filters.time === "30" ? 30 : 0;
  const start = age ? new Date(now.getFullYear(), now.getMonth(), now.getDate() - age + 1).getTime() :
    filters.time === "custom" && filters.start ? new Date(filters.start + "T00:00:00").getTime() : -Infinity;
  const end = filters.time === "custom" && filters.end ? new Date(filters.end + "T23:59:59.999").getTime() : Infinity;
  return records.filter(a => {
    const captured = Date.parse(a.captured_at_utc || "");
    return matchCpuFilter(a, filters) && ((start === -Infinity && end === Infinity) || (captured >= start && captured <= end));
  });
}

function cpuFilterLabel(k, v) {
  if (v === cpuUnknown) return k === "tier" ? t("未分档", "Untiered") : t("未知", "Unknown");
  if (k === "tier") {
    const tiers = { extreme:t("极高","Extreme"), high:t("高","High"), mid:t("中","Medium"), medium:t("中","Medium"), low:t("低","Low"), "极高":t("极高","Extreme"), "高":t("高","High"), "中":t("中","Medium"), "低":t("低","Low") };
    return tiers[v] || v;
  }
  return k === "device" ? v.replace("\u241f", " · ") : v;
}

function syncCpuFilterOptions(records,fs=cpuNavigation.filters) {
  for (const k of cpuGroups) {
    const avail = new Set(records.filter(a => matchCpuFilter(a, fs, cpuGroups.slice(0,cpuGroups.indexOf(k)))).map(a => cpuFilterKey(a,k)));
    fs[k] = fs[k].filter(v => avail.has(v));
  }
}

function cpuMetricLabel(m) {
  const stat = { mean:t("平均","Mean"), min:t("最小","Min"), max:t("最大","Max"), p95:"P95" }[m.stat] || m.stat;
  return m.id === "fps" ? t("平均 FPS", "Average FPS") : m.label + " · " + stat;
}
const cpuIndicator = (a, id, stat) => a.metrics?.find(m => m.id === id && m.stat === stat);
const cpuFmt = (v, unit) => cpuMetricNumber(v) ? v.toFixed(unit?.toLowerCase() === "fps" ? 1 : 2) + (unit ? " " + (unit.toLowerCase()==="fps" ? "FPS" : unit) : "") : "—";

async function reindexVisibleCpuRecords(body, ids) {
  if (cpuNavigation.reindexing || !ids.length) return;
  cpuNavigation.reindexing = true;
  cpuNavigation.reindexResult = t("正在补算摘要…", "Rebuilding summaries…");
  renderCpuList(body);
  let indexed = 0, failed = 0;
  try {
    for (let i = 0; i < ids.length; i += 50) {
      const batch = ids.slice(i, i + 50);
      const res = await apiPost("/api/cpu/reindex", { ids: batch });
      const complete = new Set((res.results || []).filter(r => r.status === "indexed" && batch.includes(r.artifact_id)).map(r => r.artifact_id));
      indexed += complete.size;
      failed += batch.length - complete.size;
    }
    cpuNavigation.reindexResult = t(`已补算 ${indexed} 条，失败 ${failed} 条。`, `Rebuilt ${indexed}, failed ${failed}.`);
  } catch (err) {
    cpuNavigation.reindexResult = t(`补算中断，已完成 ${indexed} 条：`, `Reindex stopped after ${indexed}: `) + String(err.message || err);
  } finally {
    cpuNavigation.reindexing = false;
    await refreshCpuNavigation();
    if (body.isConnected && STATE.module === "raw" && STATE.raw.view === "archive") renderCpuList(body);
  }
}

function renderCpuList(body, keepMenu = "") {
  if (!body) return;
  renderCaptureList(body,{module:"raw",nav:cpuNavigation,records:getCpuRecords(),detail:"analyze",
    title:t("CPU 采集记录","CPU Captures"),headers:["FPS","P95",t("预算","Budget")],cells:cpuListMetrics},keepMenu);
}

function cpuListMetrics(a){
  const statuses=(a.metrics||[]).filter(m=>m.budget!=null).map(m=>m.status);
  const status=statuses.includes("fail")?["crit",t("有超标","Over budget")]:
    statuses.length&&statuses.every(s=>s==="pass")?["ok",t("合格","Pass")]:
    statuses.length?["warn",t("数据不足","Insufficient data")]:["warn",t("未评估","Not evaluated")];
  return `<td>${cpuFmt(cpuIndicator(a,"fps","mean")?.value,"FPS")}</td><td>${cpuFmt(cpuIndicator(a,"frame_time","p95")?.value,"ms")}</td>
            <td><span class="badge b-${status[0]}">${status[1]}</span></td>`;
}

function renderCaptureList(body,config,keepMenu=""){
  const {module:mod,nav,records,detail,headers}=config,fs=nav.filters;
  const raw=mod==="raw",om=mod==="omem";
  const groups=raw||om?cpuGroups:cpuGroups.filter(k=>k==="platform"?!["native","android"].includes(mod):records.some(a=>cpuFilterKey(a,k)!==cpuUnknown));
  const refresh=menu=>{if(raw)saveCpuRoute();renderCaptureList(body,config,menu);};
  const open=id=>{
    if(raw)return openCpuDetails(id);
    if(om)return omRoute("analyze",{activeId:id});
    if(mod==="alt")STATE.alt.seq=null;
    switchModuleView(detail,id);
  };
  const searchLabel=config.search||t("搜索采集、场景或设备","Search capture, scene or device");
  const search=nav.search?.trim().toLowerCase();
  if(config.extra&&!config.extra.values.includes(nav.extra))nav.extra="";
  const scoped=records.filter(a=>(!config.accept||config.accept(a,nav.extra))&&
    matchesCapture(a,search));
  syncCpuFilterOptions(records,fs);
  const {filtered,included,pages,page,baseline}=captureScope(scoped,nav,records);
  config.onFilter?.(filtered);
  const canCompare=records.filter(a=>a.blob_available).length>=2;
  const pending = !raw || nav.summaryError ? [] : filtered.filter(a=>a.blob_available &&
    (a.metrics?.some(m=>m.status==="pending") || (a.platform==="iOS" && !a.device_model)));
  const labels = { platform:t("平台","Platform"), tier:t("档位","Tier"), device:t("设备","Device") };
  body.innerHTML = `
    <div class="panel cpu-record-list" data-capture-list="${mod}">
      <div class="panel-hdr"><h2 class="panel-title">${esc(config.title)}</h2>
        <div class="chip-row">
          ${pending.length && !nav.reindexing ? `<button id="cpuReindexPending" class="btn">${t("补算摘要","Rebuild summaries")} (${pending.length})</button>` : ""}
          <button id="${om?"omTrendOpen":"cpuViewTrend"}" data-list-trend class="btn btn-primary" ${included.length ? "" : "disabled"}>${t("查看趋势","View trends")}</button>
        </div></div>
      ${nav.summaryError ? `<p class="cpu-compare-warning" role="status">${t("预算摘要读取失败，基础采集数据仍可浏览：","Budget summaries unavailable; basic captures are still available: ")} ${esc(nav.summaryError)}</p>` : ""}
      ${nav.reindexResult ? `<p class="cpu-date-note" role="status">${esc(nav.reindexResult)}</p>` : ""}
      <div class="chip-row cpu-record-filters">
        ${searchLabel?`<input data-search type="search" aria-label="${esc(searchLabel)}" placeholder="${esc(searchLabel)}" value="${esc(nav.search||"")}">`:""}
        ${config.extra?`<select data-extra aria-label="${esc(config.extra.label)}"><option value="">全部${esc(config.extra.label)}</option>${config.extra.values.map(v=>`<option value="${esc(v)}" ${v===nav.extra?"selected":""}>${esc(config.extra.name?.(v)||v)}</option>`).join("")}</select>`:""}
        ${groups.map((k,i) => {
          const options = [...new Set(records.filter(a => matchCpuFilter(a, fs, groups.slice(0,i))).map(a => cpuFilterKey(a,k)))].sort((a,b) => cpuFilterLabel(k,a).localeCompare(cpuFilterLabel(k,b)));
          return `<details class="cpu-facet" data-facet="${k}" ${keepMenu===k?"open":""}><summary>${labels[k]} · ${fs[k].length || t("全部","All")}</summary><div class="cpu-facet-menu">
            ${options.map(v => `<label><input type="checkbox" value="${esc(v)}" ${fs[k].includes(v)?"checked":""} /> ${esc(cpuFilterLabel(k,v))}</label>`).join("") || t("没有匹配项","No options")}
          </div></details>`;
        }).join("")}
        <label>${config.timeLabel||t("采集时间","Captured")} <select data-cpu-filter="time">${[["all",t("全部时间","All time")],["7",t("最近 7 天","Last 7 days")],["30",t("最近 30 天","Last 30 days")],["custom",t("自定义","Custom")]].map(([v,l]) => `<option value="${v}" ${fs.time===v?"selected":""}>${l}</option>`).join("")}</select></label>
        ${fs.time==="custom" ? `<label>${t("开始","Start")} <input type="date" data-cpu-filter="start" value="${esc(fs.start)}" /></label><label>${t("结束","End")} <input type="date" data-cpu-filter="end" value="${esc(fs.end)}" /></label>` : ""}
        <button data-clear-filters class="chip">${t("清除筛选","Clear filters")}</button>
      </div>
      ${fs.time!=="all" && records.some(a=>matchCpuFilter(a,fs)&&!a.captured_at_utc)?`<p class="cpu-date-note">${t("时间范围仅匹配有采集时间的记录，不使用入库时间代替。","Time ranges match verified capture dates, not ingest dates.")}</p>`:""}
      <div class="cpu-list-state" aria-live="polite">
        <label><input type="checkbox" id="cpuIncludeAll" ${included.length===filtered.length&&filtered.length?"checked":""} ${filtered.length?"":"disabled"} /> ${t("纳入趋势","Included in trend")}: ${included.length} / ${filtered.length}</label>
        ${baseline ? `<span>${t("已设基线","Baseline")}: <strong>${esc(baseline.original_filename)}</strong> · ${t("请选择第二条","Choose the second capture")} <button class="chip" id="cpuClearBaseline">${t("取消","Clear")}</button></span>` : ""}
      </div>
      ${!canCompare?`<p class="cpu-date-note">${t("对比至少需要两份可用记录","Comparison requires two available captures")}</p>`:""}
      <div class="scroll-box"><table class="data">
        <thead><tr><th scope="col">${t("趋势","Trend")}</th><th scope="col">${t("采集 / 场景","Capture / Scene")}</th><th scope="col">${t("时间","Time")}</th><th scope="col">${t("平台 / 设备","Platform / Device")}</th>${groups.includes("tier")?`<th scope="col">${t("档位","Tier")}</th>`:""}${headers.map(h=>`<th scope="col">${esc(h)}</th>`).join("")}<th scope="col">${t("操作","Actions")}</th></tr></thead>
        <tbody>${page.map(a => {
          const id=esc(a.artifact_id);
          return `<tr data-cpu-row="${id}" ${om?`data-om-record="${id}"`:""} class="${a.blob_available?"clickable":""}">
            <td><input type="checkbox" aria-label="${esc(t("纳入趋势：","Include in trend: ")+a.original_filename)}" data-cpu-include="${id}" ${om?`data-om-include="${id}"`:""} ${nav.excluded.includes(a.artifact_id)?"":"checked"}/></td>
            <td>${a.blob_available?`<a ${om?`data-om-open="${id}"`:""} href="#/${mod}/${detail}/${encodeURIComponent(a.artifact_id)}" data-cpu-open="${id}">${esc(a.original_filename)}</a>`:`<strong>${esc(a.original_filename)}</strong><small>${t("原文件已清理","Raw file pruned")}</small>`}
              <small>${[a.project,a.scene,a.app_version].filter(Boolean).map(esc).join(" · ")}</small></td>
            <td>${esc(cpuDateLabel(a))}</td>
            <td>${esc(a.platform || "—")}<small>${esc(a.device_model || t("未知机型","Unknown device"))}</small></td>
            ${groups.includes("tier")?`<td>${esc(cpuFilterLabel("tier", a.tier || cpuUnknown))}</td>`:""}
            ${config.cells(a)}
            <td><button class="chip" data-cpu-compare="${id}" ${canCompare?"":"disabled"} ${om?`data-om-compare="${id}"`:""} ${!a.blob_available || a.artifact_id===nav.baseline?"disabled":""}>${a.artifact_id===nav.baseline?t("基线","Baseline"):t("对比","Compare")}</button> ${config.actions?.(a)||""}</td></tr>`;
        }).join("") || `<tr><td colspan="${5+Number(groups.includes("tier"))+headers.length}">${t("没有符合条件的采集记录。","No matching captures.")}</td></tr>`}</tbody>
      </table></div>
      ${pages>1?`<nav class="cpu-pager" aria-label="${t("分页","Pagination")}"><button class="btn" data-cpu-page="-1" ${nav.page===0?"disabled":""}>‹</button><span>${nav.page+1} / ${pages}</span><button class="btn" data-cpu-page="1" ${nav.page===pages-1?"disabled":""}>›</button></nav>`:""}
    </div>`;
  const rebuild = body.querySelector("#cpuReindexPending");
  if (rebuild) rebuild.onclick = () => reindexVisibleCpuRecords(body, pending.map(a=>a.artifact_id));
  const query=body.querySelector("[data-search]");
  if(query)query.oninput=()=>{
    const pos=query.selectionStart;
    nav.search=query.value;nav.page=0;refresh();
    const input=body.querySelector("[data-search]");
    input.focus();input.setSelectionRange(pos,pos);
  };
  const extra=body.querySelector("[data-extra]");
  if(extra)extra.onchange=()=>{nav.extra=extra.value;nav.page=0;refresh();};
  body.querySelector("[data-clear-filters]").onclick=()=>{
    nav.search=nav.extra="";
    Object.assign(fs,{platform:[],tier:[],device:[],time:"all",start:"",end:""});nav.page=0;refresh();
  };
  body.querySelectorAll("[data-pin]").forEach(el=>el.onclick=()=>togglePinArtifact(el.dataset.pin,el.getAttribute("aria-pressed")!=="true"));
  body.querySelectorAll("[data-facet] input").forEach(el=>el.onchange=()=>{
    const key=el.closest("[data-facet]").dataset.facet;
    fs[key]=el.checked?[...fs[key],el.value]:fs[key].filter(v=>v!==el.value);
    nav.page=0;refresh(key);
  });
  body.querySelectorAll("[data-cpu-filter]").forEach(el=>el.onchange=()=>{
    const key=el.dataset.cpuFilter;fs[key]=el.value;
    if(fs.start&&fs.end&&fs.start>fs.end)fs[key==="start"?"end":"start"]=el.value;
    nav.page=0;refresh();
  });
  const all=body.querySelector("#cpuIncludeAll");
  all.indeterminate=included.length>0&&included.length<filtered.length;
  all.onchange=()=>{includeCaptures(nav,filtered,all.checked);refresh();};
  body.querySelectorAll("[data-cpu-include]").forEach(el=>el.onchange=()=>{
    includeCaptures(nav,[{artifact_id:el.dataset.cpuInclude}],el.checked);refresh();
  });
  body.querySelectorAll("[data-cpu-open]").forEach(el=>el.onclick=ev=>{
    if(ev.ctrlKey||ev.metaKey||ev.shiftKey||ev.altKey) return;
    ev.preventDefault(); open(el.dataset.cpuOpen);
  });
  const canOpen = new Set(page.filter(a=>a.blob_available).map(a=>a.artifact_id));
  body.querySelectorAll("[data-cpu-row]").forEach(row=>row.onclick=ev=>{
    if (!ev.target.closest("a, input, button, label") && canOpen.has(row.dataset.cpuRow)) open(row.dataset.cpuRow);
  });
  body.querySelectorAll("[data-cpu-compare]").forEach(el=>el.onclick=()=>{
    compareCapture(nav,baseline,el.dataset.cpuCompare,(compLeft,compRight)=>{
      if(om)return omRoute("compare",{compLeft,compRight});
      if(raw){
        Object.assign(STATE.raw,{compLeft,compRight,compFramesA:"",compFramesB:"",compShowUnchanged:false,compareUi:null});
        return navigateCpu("compare");
      }
      Object.assign(STATE[mod],{compLeft,compRight,compareSub:"diff"});
      switchModuleView("compare");
    });
    if(!baseline)refresh();
  });
  const clear=body.querySelector("#cpuClearBaseline");
  if(clear)clear.onclick=()=>{nav.baseline="";refresh();};
  body.querySelector("[data-list-trend]").onclick=()=>{
    if(!raw){
      const ids=included.map(a=>a.artifact_id);
      if(om){omNav.trendIds=ids;return omRoute("trend");}
      STATE[mod].trendIds=ids;return switchModuleView("trend");
    }
    nav.trendFilters=JSON.parse(JSON.stringify(fs));
    nav.trendSearch=search;
    nav.trendExcluded=nav.excluded.filter(id=>filtered.some(a=>a.artifact_id===id));
    navigateCpu("trend");
  };
  body.querySelectorAll("[data-cpu-page]").forEach(el=>el.onclick=()=>{
    nav.page+=Number(el.dataset.cpuPage);refresh();
  });
}

function cpuSeriesKey(m) { return JSON.stringify([m.id,m.stat,m.unit]); }

// Reorder whole metric cards, not time series or the per-card capture sequence.
function mountTrendOrder(host, scope) {
  if(!host)return;
  bindTrendTips(host);
  const key="uprof.trend-chart-order.v1."+scope;
  const cards=[...host.children].filter(el=>el.matches("[data-trend-item]"));
  const byId=new Map(cards.map(el=>[el.dataset.trendItem,el]));
  if(cards.length<2)return;
  let saved=[];
  try { const prev=JSON.parse(localStorage.getItem(key)||"[]");if(Array.isArray(prev))saved=[...new Set(prev.filter(x=>typeof x==="string"))]; } catch {}
  let order=[...saved.filter(x=>byId.has(x)),...byId.keys()].filter((x,i,a)=>a.indexOf(x)===i);
  const status=document.createElement("div");
  status.className="trend-order-status";status.setAttribute("aria-live","polite");host.before(status);
  const labels=new Map(cards.map(el=>[el.dataset.trendItem,el.querySelector("h2,h3")?.textContent.trim()]));
  const label=id=>labels.get(id)||id;
  function persist(){
    const known=new Set(order);
    let j=0;
    saved=saved.map(id=>known.has(id)?order[j++]:id).concat(order.slice(j));
    try{localStorage.setItem(key,JSON.stringify(saved));}catch{}
  }
  function apply(focus){
    for(const id of order)host.appendChild(byId.get(id));
    if(focus!==undefined){
      const card=byId.get(focus), n=order.indexOf(focus)+1;
      status.textContent=t(`${label(focus)} 已移到第 ${n} 个图表`,`${label(focus)} moved to chart ${n}`);
      card.querySelector(".trend-order-handle")?.focus({preventScroll:true});
      card.scrollIntoView({block:"nearest"});
    }
  }
  function move(id,at){
    const next=order.filter(x=>x!==id);
    next.splice(at,0,id);
    if(next.every((x,i)=>x===order[i]))return;
    order=next;persist();apply(id);
  }
  let drag=null;
  const paint=()=>{
    if(!drag?.active)return;
    drag.preview.style.top=Math.max(0,Math.min(innerHeight-40,drag.y+10))+"px";
    const others=order.filter(id=>id!==drag.id);
    const idx=others.findIndex(id=>{const r=byId.get(id).getBoundingClientRect();return drag.y<r.top+r.height/2;});
    drag.at=idx<0?others.length:idx;
    const node=byId.get(others[idx<0?others.length-1:idx]);
    if(drag.target!==node || drag.after!==(idx<0)){
      drag.target?.classList.remove("trend-drop-before","trend-drop-after");
      drag.target=node;drag.after=idx<0;node?.classList.add(drag.after?"trend-drop-after":"trend-drop-before");
    }
  };
  const tick=()=>{
    if(!drag?.active)return;
    if(!host.isConnected){finish(false);return;}
    const pad=105, top=50;
    if(drag.y<top+pad)window.scrollBy(0,-Math.min(34,Math.ceil((top+pad-drag.y)/3)));
    else if(drag.y>innerHeight-pad)window.scrollBy(0,Math.min(34,Math.ceil((drag.y-innerHeight+pad)/3)));
    paint();drag.raf=requestAnimationFrame(tick);
  };
  function finish(commit){
    if(!drag)return;
    const d=drag;drag=null;
    cancelAnimationFrame(d.raf);
    d.preview?.remove();
    d.target?.classList.remove("trend-drop-before","trend-drop-after");
    byId.get(d.id)?.classList.remove("trend-drag-source");
    if(d.handle.hasPointerCapture(d.pointer))d.handle.releasePointerCapture(d.pointer);
    if(commit&&d.active){move(d.id,d.at); d.handle.blur();}
  }
  for(const el of cards){
    const id=el.dataset.trendItem, h=el.querySelector("h2,h3");
    if(!h)continue;
    const btn=document.createElement("button");btn.type="button";btn.className="trend-order-handle";
    btn.textContent="⠿";
    btn.title=t("拖动调整图表顺序；键盘使用 ↑ ↓ 或 Home / End","Drag to reorder; keyboard: ↑ ↓ or Home / End");
    btn.setAttribute("aria-label",t(`调整 ${label(id)} 的显示顺序`,`Reorder ${label(id)}`));
    h.classList.add("trend-order-heading");h.prepend(btn);
    btn.onkeydown=e=>{
      const from=order.indexOf(id), to=({ArrowUp:from-1,ArrowDown:from+1,Home:0,End:order.length-1})[e.key];
      if(to!==undefined&&!drag){e.preventDefault();move(id,Math.max(0,Math.min(order.length-1,to)));}
    };
    el.onkeydown=e=>{if(e.key==="Escape")finish(false);};
    el.onpointerdown=e=>{
      if(e.target.closest(".trend-legend,a,input,select,textarea,[data-artifact],[role=button],button") && !btn.contains(e.target))return;
      if(e.pointerType==="touch"&&!h.contains(e.target))return;
      if(e.button!==0 || drag || !e.isPrimary)return;
      drag={id,handle:el,pointer:e.pointerId,y:e.clientY,initial:e.clientY,at:order.indexOf(id)};
      el.setPointerCapture(e.pointerId);
    };
    el.onpointermove=e=>{
      if(!drag||drag.pointer!==e.pointerId)return;
      drag.y=e.clientY;
      if(!drag.active&&Math.abs(drag.y-drag.initial)>=5){
        drag.active=true;
        btn.focus({preventScroll:true});
        drag.preview=document.createElement("div");
        drag.preview.className="trend-preview";
        drag.preview.textContent=label(id);
        document.body.append(drag.preview);
        el.classList.add("trend-drag-source");tick();
      }
      paint();
    };
    el.onpointerup=e=>{if(drag?.pointer===e.pointerId){drag.y=e.clientY;paint();finish(true);}};
    el.onpointercancel=el.onlostpointercapture=e=>{if(drag?.pointer===e.pointerId)finish(false);};
  }
  apply();
}

function renderCpuTrend(body) {
  const omitted = new Set(cpuNavigation.trendExcluded);
  const records = visibleCpuRecords(getCpuRecords(),cpuNavigation.trendFilters || cpuNavigation.filters)
    .filter(a => matchesCapture(a,cpuNavigation.trendSearch)&&!omitted.has(a.artifact_id)).sort(trendCaptureOrder);
  const keys = new Map();
  const pickerKey = m => JSON.stringify([m.id,m.unit]);
  function insert(m) {
    if (!keys.has(pickerKey(m))) keys.set(pickerKey(m),new Map());
    const stats = keys.get(pickerKey(m));
    if (!stats.has(m.stat)) stats.set(m.stat,m.id==="health"?{...m,label:t("健康分","Health score")}:m);
  }
  for (const a of records) for (const m of a.metrics || []) {
    if (m.id !== "frame_time" || m.stat === "mean") insert(m);
  }
  const order = id => id==="fps"?0:id==="frame_time"?1:id==="health"?2:3;
  const metricGroups = [...keys.values()].sort((a,b) => order(a.values().next().value.id)-order(b.values().next().value.id));
  body.innerHTML = `${trendHeader(records.length,"raw")}
    ${cpuNavigation.summaryError ? `<p class="cpu-compare-warning" role="status">${t("预算摘要读取失败，仅展示基础趋势：","Budget summaries unavailable; only core trends are displayed: ")} ${esc(cpuNavigation.summaryError)}</p>` : ""}
    <div class="trend-grid" id="cpuTrendPlots"></div>`;
  const plots = body.querySelector("#cpuTrendPlots");
  if (!metricGroups.length || !records.length) {
    plots.textContent = t("没有可用的趋势记录。","No trend records.");
    return;
  }
  for (const stats of metricGroups) {
    const definitions = [...stats.values()], first = definitions[0];
    const block = document.createElement("section");
    block.className = "panel trend-card cpu-trend-metric";
    block.dataset.cpuTrendMetric = first.id;
    block.dataset.trendItem = pickerKey(first);
    renderCpuTrendGroup(block,records,definitions);
    plots.appendChild(block);
  }
  mountTrendOrder(plots,"cpu");
}

function renderCpuTrendGroup(panel,rows,definitions) {
  const {label,unit}=definitions[0];
  const W=880,H=176,L=90,R=30,T=21,B=30;
  const color = ["#60d5ff","#fca65a","#96e076","#e2a5ff","#ffd469","#fb7185"];
  const sets = definitions.map((m,j) => ({
    m, color:color[j%color.length],
    points:rows.map(a => {
      const found = a.metrics?.find(v=>v.id===m.id&&v.stat===m.stat&&v.unit===m.unit);
      return {a,value:found?.value,budget:found?.budget,op:found?.op,
        revision:m.id==="fps"||m.id==="frame_time"?"built-in":(a.metric_versions?.[m.id]||found?.version||a.rule_version||null)};
    }),
  }));
  if(sets.every(s=>s.points.filter(p=>cpuMetricNumber(p.value)).length<2)){
    const readings=sets.map(({m,points})=>(sets.length>1?esc(cpuMetricLabel(m)):"")+trendSingle(rows,points.map(p=>p.value),v=>cpuFmt(v,m.unit))).join("");
    panel.innerHTML=trendHeading(label,readings,unit);
    panel.querySelectorAll("[data-artifact]").forEach(el=>el.onclick=()=>openCpuDetails(el.dataset.artifact));
    return;
  }
  const present = sets.flatMap(s=>s.points).flatMap(p=>[p.value,p.budget]).filter(cpuMetricNumber);
  const x = i => trendX(i,rows.length,L,W-R);
  const ymax = Math.max(...present,.01)*1.13, ymin = Math.min(0,...present);
  const y = k => T+(1-(k-ymin)/(ymax-ymin))*(H-T-B);
  const dates = trendTicks(rows,x,H-10);
  function guide(points) {
    const p=points[0];
    return trendSameScope(rows)&&cpuMetricNumber(p.budget)&&points.every(o=>o.budget===p.budget&&o.op===p.op)?p.budget:null;
  }
  const legend=sets.map(({m,points,color})=>{
    const value=guide(points);
    return trendLegend(cpuMetricLabel(m),value==null?null:cpuFmt(value,m.unit),color,sets.length>1?color:undefined);
  }).join("");
  panel.innerHTML = `${trendHeading(label,legend,unit)}
    <svg class="cpu-series-svg" viewBox="0 0 ${W} ${H}" aria-label="${esc(label)}">
    ${[0,.5,1].map(i=>{const n=ymin+(ymax-ymin)*i;return `<line class="grid" x1="${L}" y1="${y(n)}" x2="${W-R}" y2="${y(n)}"/><text x="${L-7}" y="${y(n)+3}" text-anchor="end">${n.toFixed(2)}</text>`;}).join("")}
    ${sets.map(({points,color})=>{const g=guide(points);return g!=null?`<line class="budget" style="stroke:${sets.length>1?color:"#fca65a"}" x1="${L}" y1="${y(g)}" x2="${W-R}" y2="${y(g)}"/>`:"";}).join("")}
    ${sets.map(({m,points,color},j)=>points.map((p,i)=>{
      const ok=cpuMetricNumber(p.value), prev=points[i-1];
      const line=ok&&prev&&cpuMetricNumber(prev.value)&&(m.id!=="health"||p.revision===prev.revision)?`<line class="measured" style="stroke:${color}" x1="${x(i-1)}" y1="${y(prev.value)}" x2="${x(i)}" y2="${y(p.value)}" />`:"";
      const evaluated=ok && cpuMetricNumber(p.budget) && (p.op==="lte"||p.op==="gte");
      const delta=evaluated?(p.op==="gte"?p.budget-p.value:p.value-p.budget):null;
      const failed=evaluated && delta>0;
      const cx=x(i), cy=ok?y(p.value):0;
      const attrs=`data-artifact="${esc(p.a.artifact_id)}" data-cpu-stat="${esc(cpuSeriesKey(m))}" ${p.a.blob_available?'role="button" tabindex="0"':""}`;
      const tip=ok?`<title>${esc(trendPoint(p.a,cpuMetricLabel(m)+" · "+cpuFmt(p.value,m.unit)))}${evaluated?" · "+esc(t("预算 ","Budget ")+cpuFmt(p.budget,m.unit)+(failed?" · "+t("未达标，差额 ","Outside budget by ")+cpuFmt(delta,m.unit):"")):""}${p.a.blob_available?"":" · "+t("原文件已清理","Raw file pruned")}</title>`:"";
      const point=!ok?`<circle class="missing-point" style="stroke:${color}" cx="${cx}" cy="${H-B+4*j}" r="3"><title>${esc(trendPoint(p.a,cpuMetricLabel(m)+" · "+t("缺测或待计算","Missing or pending")))}</title></circle>`
       :failed?`<path class="measured-point budget-fail" d="M ${cx} ${cy-7} L ${cx+7} ${cy} L ${cx} ${cy+7} L ${cx-7} ${cy} Z" ${attrs}>${tip}</path>`
       :`<circle class="measured-point" style="fill:${color}" cx="${cx}" cy="${cy}" r="5" ${attrs}>${tip}</circle>`;
      return line+point;
    }).join("")).join("")}
    ${dates}</svg>`;
  panel.querySelectorAll(".measured-point[role=button]").forEach(el=>{
    const open=()=>openCpuDetails(el.dataset.artifact,"","",el.dataset.cpuStat);
    el.onclick=open;
    el.onkeydown=e=>{if(e.key==="Enter"||e.key===" "){e.preventDefault();open();}};
  });
}

async function renderRawWorkspace(app) {
  const rs=STATE.raw;
  const view=["archive","analyze","compare","trend"].includes(rs.view)?rs.view:"archive";
  const label=view==="compare"?t("采集对比","Compare captures"):t("单份采集详情","Capture detail");
  app.innerHTML=`${view==="archive"||view==="trend"?"":`<div class="ws-bar cpu-route-header"><button class="btn" onclick="returnCpu()">← ${t("返回","Back")}</button><strong>${label}</strong></div>`}<div id="rawBody"></div>`;
  const body=app.querySelector("#rawBody");
  if(!rs.artifacts.length&&view!=="trend"){body.innerHTML=renderEmptyFormatHero("raw");return;}
  if (view==="archive" || view==="trend") {
    await refreshCpuNavigation();
    if(!body.isConnected)return;
    if(view==="archive") renderCpuList(body);
    else renderCpuTrend(body);
  } else if (view==="analyze") {
    const a=rs.artifacts.find(x=>x.artifact_id===rs.activeId);
    if(!a?.blob_available){body.innerHTML=`<div class="panel">${t("原始录制不存在或已清理，可返回采集记录。","Recording missing or pruned. Return to captures.")}</div>`;return;}
    await renderRawAnalyzeView(body,a.artifact_id);
  } else await renderRawCompareView(body);
}

function setRawFrameRange(range) {
  STATE.raw.frameRange = (range || "").trim();
  STATE.raw.focusFrame = null;
  STATE.raw.focusMarker = null;
  STATE.raw.swimStart = null;
  STATE.raw.swimEnd = null;
  syncHash();
  renderApp();
}

function clearRawFilters() {
  STATE.raw.frameRange = "";


  STATE.raw.parentFilter = "";
  STATE.raw.swimStart = null;
  STATE.raw.swimEnd = null;
  syncHash();
  renderApp();
}

function selectRawThread(thread, search="") {
  if(!thread)return;
  Object.assign(STATE.raw,{detailThread:thread.id,flameMode:"left_heavy",flameSearch:search,
    markerSelection:null,focusMarker:null,detailInspect:null});
  renderApp().then(()=>document.getElementById("cpuFlamePanel")?.scrollIntoView({block:"nearest"}));
}

let cpuDetailRenderEpoch = 0;
const cpuDetailData = { id: null, full: null, report: null, budget: null, threads: [] };

function cpuDetailQuery(id, frames, extra={}) {
  return new URLSearchParams({id, ...(frames ? {frames} : {}), ...extra});
}

function cpuStatusStamp(metric) {
  const status = metric?.status;
  if (status === "pass" || status === "passed") return '<span class="cpu-stamp pass">'+t("合格","Pass")+'</span>';
  if (status === "fail" || status === "failed") return '<span class="cpu-stamp fail">'+t("不合格","Fail")+'</span>';
  if (["missing","pending","insufficient","insufficient_data","data_insufficient","unavailable"].includes(status)) return '<span class="cpu-stamp">'+t("数据不足","Insufficient data")+'</span>';
  return '<span class="cpu-stamp">'+t("未评估","Not evaluated")+'</span>';
}

function cpuBudgetText(m) {
  const b = m?.budget;
  if (b == null) return "—";
  const op = b.op || m.op;
  return (op === "min" || op === "gte" || op === ">=" ? "≥ " : "≤ ")+Number(b.value ?? b).toLocaleString(undefined,{maximumFractionDigits:3});
}

function cpuFrameSelection(timeline, range) {
  if (!range) return timeline;
  const parts=String(range).split("..").map(Number);
  const [lo,hi=lo]=parts;
  return timeline.filter(p => p.frame_index >= lo && p.frame_index <= hi);
}

// Work in sample-index order, not frame-number arithmetic (captures may have gaps).
function cpuEditSelection(ids, lo, hi, field, value) {
  if (!Number.isSafeInteger(value) || !ids.length) return null;
  if (field === "count") {
    if (value<1 || value>ids.length) return null;
    hi=lo+value-1;
    if (hi>=ids.length) { hi=ids.length-1; lo=hi-value+1; }
  } else {
    const idx=ids.indexOf(value);
    if (idx<0) return null;
    if (field==="start") lo=idx; else hi=idx;
    if (lo>hi) return null;
  }
  return {start:ids[lo],end:ids[hi],count:hi-lo+1};
}

async function renderRawAnalyzeView(container, artId) {
  const rs=STATE.raw, epoch=++cpuDetailRenderEpoch;
  cpuDetailBandPaint=null;
  if (cpuDetailData.id!==artId) {
    Object.assign(cpuDetailData,{id:artId,full:null,report:null,budget:null,threads:[]});
    rs.focusFrame=null; rs.detailViewport=null; rs.detailThread=null; rs.markerSelection=null; rs.swimRowsByThread=null; rs.detailInspect=null; rs.budgetExpanded=false;
  }
  const query = cpuDetailQuery(artId, rs.frameRange);
  const [full,res,budget,threads] = await Promise.all([
    cpuDetailData.full || apiGet("/api/cpu/deep?"+cpuDetailQuery(artId,"",{top:"200"})),
    rs.frameRange ? apiGet("/api/cpu/deep?"+query) : null,
    apiGet("/api/cpu/budget?"+query).catch(err=>({error:err.message||String(err)})),
    cpuDetailData.threads.length ? cpuDetailData.threads : apiGet("/api/cpu/threads?"+cpuDetailQuery(artId,"")).then(x=>x.threads??x),
  ]);
  if (epoch!==cpuDetailRenderEpoch || !container.isConnected) return;
  const report=res||full, d=report.deep.distribution;
  Object.assign(cpuDetailData,{full,report,budget,threads});
  window.__lastCpuDeep=report;
  const timeline=full.deep.distribution.timeline;
  const selected=cpuFrameSelection(timeline,rs.frameRange);
  if (rs.focusFrame!=null && !selected.some(p=>p.frame_index===rs.focusFrame)) rs.focusFrame=null;
  const compareFocus=rs.compareFocus?.art===artId?rs.compareFocus:null;
  if(compareFocus && timeline.some(p=>p.frame_index===compareFocus.frame)) {
    rs.focusFrame=compareFocus.frame;
    rs.focusMarker={id:compareFocus.id,thread:compareFocus.thread,calls:compareFocus.calls};
    if(compareFocus.thread)rs.detailThread=compareFocus.thread;
    if(compareFocus.id!=null)rs.markerSelection={id:compareFocus.id,thread:compareFocus.thread,name:compareFocus.name};
    rs.flameMode="left_heavy";
    rs.compareFocus=null;
  }
  if (!threads.some(th=>th.id===rs.detailThread)) rs.detailThread=threads.find(th=>th.role==="main")?.id ?? null;
  const target=Number(budget?.target_fps)>0?Number(budget.target_fps):null;
  const reference=target?1000/target:null;
  const metrics=budget?.metrics||[];
  const findMetric=(id,stat)=>metrics.find(m=>m.id===id&&(!stat||m.stat===stat));
  const fps=findMetric("fps","mean")||findMetric("fps"), frameMean=findMetric("frame_time","mean");
  const budgetRows=metrics.filter(m=>m.stat==="mean"&&m.budget!=null);
  const metricAttr=m=>m ? ' data-cpu-budget-metric="'+esc(JSON.stringify([m.id,m.stat,m.unit]))+'"' : '';
  const line=m=>m?.budget!=null?t("预算 ","Budget ")+cpuBudgetText(m)+" "+m.unit:t("未匹配指标预算","No metric budget");
  const ctx={id:artId, report, threads, selected,timeline,reference};
  cpuDetailData.ctx=ctx;
  const frameHint=reference!=null
    ? t(`参考：${target} FPS = ${reference.toFixed(2)} ms。绿：未超过参考线；橙：超过。箭头表示超过显示量程，悬停看真实耗时。`,`Reference: ${target} FPS = ${reference.toFixed(2)} ms. Green within target; amber over. Arrow marks a clipped display, hover for actual time.`)
    : t("未匹配目标 FPS，柱子用中性色。拖选帧段；滚轮只缩放横轴。","No target FPS; bars are neutral. Drag to select; wheel zooms time only.");
  const budgetDelta=m=> {
    if(m.value==null||m.budget==null)return "—";
    const v=m.op==="gte"?m.budget-m.value:m.value-m.budget;
    return (v>0?"+":"")+v.toFixed(3)+" "+m.unit;
  };
  const rsIsFlame=rs.flameMode!=="swimlanes";
  const fmt=val=>val==null?"—":Number(val).toFixed(2);
  const health=budget?.health;
  const healthLabels={fps:t("帧率","FPS"),module_budget:t("模块预算","Module budget"),gc_alloc:"GC.Alloc",jank:"Jank"};
  const healthDetails=health?.components?.length ? `<details class="panel" id="cpuHealthDetails"><summary class="panel-title">${t("健康分明细","Health score breakdown")}</summary>
    <p>${t("达标得满分，超出按比例扣分；缺测不补零，也不重新分配权重。","Within target earns full points. Overruns lose proportional points. Missing data is not zero or reweighted.")}</p>
    <div class="scroll-box"><table class="data"><thead><tr><th>${t("指标","Metric")}</th><th>${t("得分","Points")}</th><th>${t("满分","Weight")}</th></tr></thead><tbody>${health.components.map(c=>`<tr><td>${esc(healthLabels[c.metric]||findMetric(c.metric,"mean")?.label||c.metric)}</td><td>${c.points==null?t("数据不足","Insufficient data"):fmt(c.points)}</td><td>${fmt(c.weight)}</td></tr>`).join("")}</tbody></table></div></details>`:"";
  container.innerHTML=`
    ${budget?.error?`<p role="alert" class="cpu-budget-error">${t("预算读取失败","Could not read budget")}: ${esc(budget.error)}</p>`:""}
    <div class="kpis cpu-core">
      <div class="kpi" data-cpu-health data-cpu-budget-metric='["health","mean",""]'><div class="lbl">${t("健康分","Health score")}</div><div class="val">${health?.score==null?"—":fmt(health.score)+" / 100"}</div><div class="sub">${health?.score!=null?t("按当前档位预算计算","Based on matched tier budgets"):health?.status==="insufficient_data"?t("数据不足，未评分","Insufficient data"):t("未配置评分","Scoring not configured")}</div></div>
      <div class="kpi"${metricAttr(fps)}>${cpuStatusStamp(fps)}<div class="lbl">Avg FPS</div><div class="val">${fmt(d.avg_fps)}</div><div class="sub">${target!=null ? t("目标 ","Target ")+target+" FPS" : line(fps)}</div></div>
      <div class="kpi"${metricAttr(frameMean)}>${cpuStatusStamp(frameMean)}<div class="lbl">${t("平均帧耗时","Mean frame time")}</div><div class="val">${fmt(d.mean_ms)} ms</div><div class="sub">${line(frameMean)}</div></div>
      <div class="kpi"><div class="lbl">${t("波动卡顿 / 大卡顿","Diagnostic jank / Big jank")}</div><div class="val">${d.jank_count} / ${d.big_jank_count}</div><div class="sub">${d.frame_count} ${t("有效帧","valid frames")}</div></div>
    </div>
    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title"><span title="${esc(frameHint)}" tabindex="0">${t("逐帧耗时筛选时间轴","Frame Time Timeline")} ⓘ</span></h3>
        <div class="chip-row" id="cpuRangeControls">
          <label>${t("开始帧","Start")} <input aria-label="Start frame" data-frame-field="start" inputmode="numeric" style="width:72px"></label>
          <label>${t("结束帧","End")} <input aria-label="End frame" data-frame-field="end" inputmode="numeric" style="width:72px"></label>
          <label>${t("帧数","Count")} <input aria-label="Frame count" data-frame-field="count" inputmode="numeric" style="width:72px"></label>
          <span id="cpuFocusedFrame"></span><button type="button" id="cpuClearSelection" class="chip">${t("清除选区","Clear selection")}</button>
          <button type="button" class="chip" data-cpu-spike>${t("定位最慢帧","Locate slowest frame")} #${d.max_frame_index}</button>
          <button type="button" id="cpuFullScale" class="chip">${t("完整量程","Full scale")}</button><span role="status" id="cpuRangeFeedback"></span>
        </div>
      </div>
      <canvas id="cvFrameTimeline" class="viz" height="155"></canvas>
    </div>
    ${budgetRows.length ? `<details class="panel" id="cpuBudgetDetails"${rs.budgetExpanded ? " open" : ""}><summary class="panel-title">${t("预算明细","Budget metrics")}</summary><p>${esc([budget?.platform,budget?.device_model,budget?.tier,budget?.match_source].filter(Boolean).join(" · "))}</p>
      <div class="scroll-box"><table class="data"><thead><tr><th>${t("指标","Metric")}</th><th>${t("口径","Statistic")}</th><th>${t("实测","Actual")}</th><th>${t("预算","Budget")}</th><th>${t("超出量","Over target")}</th><th>${t("结果","Status")}</th></tr></thead><tbody>${budgetRows.map(m=>`<tr${metricAttr(m)}><td>${esc(m.label)}</td><td>${m.id==="jank"?t("卡顿帧占比","Jank frame ratio"):t("帧平均","Per-frame mean")}</td><td>${fmt(m.value)} ${esc(m.unit)}</td><td>${esc(cpuBudgetText(m))}</td><td>${esc(budgetDelta(m))}</td><td>${cpuStatusStamp(m)}</td></tr>`).join("")}</tbody></table></div></details>`:""}
    ${healthDetails}
    <div class="panel" id="cpuFlamePanel">
      <div class="panel-hdr"><div class="subtabs" id="cpuFlameSubtabs">
        <button type="button" data-fm="left_heavy" class="${rsIsFlame?"active":""}">${t("聚合火焰图","Aggregated Flamegraph")}</button>
        <button type="button" data-fm="swimlanes" class="${!rsIsFlame?"active":""}">Timeline ${t("多线程泳道","Thread Swimlanes")}</button>
      </div><div id="cpuFlameOptions" class="chip-row"></div></div>
      <div id="cpuFlameBox"></div><div id="cpuInspector"></div>
    </div>
    <div class="panel" id="cpuMarkerTimelinePanel">
      <div class="panel-hdr"><h3 class="panel-title">${t("Marker 逐帧自耗时","Marker self time per frame")}</h3></div><div id="cpuMarkerSummary" class="cpu-marker-summary" role="status"></div><canvas id="cvMarkerSeries" class="viz" height="248"></canvas>
    </div>
        <div class="grid-equal">
      <div class="panel">
        <div class="panel-hdr" style="margin-bottom:10px">
          <h3 class="panel-title">💡 ${t("CPU 瓶颈行动建议 & 最慢尖峰帧 (点击帧号全局聚焦该帧)", "CPU Recommendations & Worst Spike Frames")}</h3>
          ${rs.frameRange ? `<button class="chip active" onclick="setRawFrameRange('')">↺ ${t("恢复全部帧", "All Frames")} (${esc(rs.frameRange)})</button>` : ""}
        </div>
        ${(report.recommendations || []).map((r, rIdx) => `<div style="margin-bottom:10px;padding:8px 10px;background:#090e1a;border-radius:6px;border-left:3px solid #f59e0b">
          <div style="display:flex;justify-content:space-between;align-items:center;gap:8px">
            <div><span class="badge b-warn">${esc(r.severity)}</span> <strong>${esc(t(r.title_zh, r.title_en))}</strong></div>
            <button class="chip" onclick="investigateRawRecommendation(${eventValue(artId)},${rIdx})">🔍 ${t("定位排查", "Investigate")}</button>
          </div>
          <div style="font-size:11.5px;color:var(--muted);margin-top:4px">${esc(t(r.recommendation_zh, r.recommendation_en))}</div>
        </div>`).join("") || `<div style="color:#22c55e;margin-bottom:10px">${t("当前帧区间无显著 CPU 退化告警。", "No critical CPU bottlenecks flagged.")}</div>`}
        <div class="scroll-box" style="max-height:215px"><table class="data"><thead><tr><th>Frame</th><th>Total</th><th>Main / Render</th><th>GC.Alloc</th><th>Dominant Self</th></tr></thead><tbody>
          ${(report.worst_frames || []).map(wf => {
            const isActiveSpike = rs.frameRange === `${wf.frame_index}..${wf.frame_index}` || rs.frameRange === String(wf.frame_index);
            return `<tr class="clickable ${isActiveSpike ? 'selected-row' : ''}" onclick="jumpRawToSpikeFrame(${eventValue(artId)},${wf.frame_index})">
              <td style="white-space:nowrap"><code>#${wf.frame_index}</code></td>
              <td style="white-space:nowrap"><strong style="color:${wf.frame_ms > 20 ? '#f59e0b' : '#e2e8f0'}">${wf.frame_ms.toFixed(2)} ms</strong></td>
              <td style="white-space:nowrap">${wf.main_busy_ms.toFixed(2)} / ${wf.render_busy_ms.toFixed(2)} ms</td>
              <td style="white-space:nowrap">${wf.gc_alloc_bytes > 0 ? fmtBytes(wf.gc_alloc_bytes) : "-"}</td>
              <td><code class="cell-trunc" style="max-width:190px" title="${esc(wf.dominant_marker)}">${esc(wf.dominant_marker)}</code></td>
            </tr>`;
          }).join("")}
        </tbody></table></div>
      </div>

      <div class="panel">
        <h3 class="panel-title" style="margin-bottom:10px">🧵 ${t("活跃线程负载 & GC.Alloc 分配热点", "Active Threads & GC.Alloc Hotspots")}</h3>
        <div class="scroll-box" style="max-height:155px;margin-bottom:10px"><table class="data"><thead><tr><th>Thread</th><th>Group</th><th>Busy ms/f</th><th>Wait ms/f</th><th>Max Busy</th><th>GC</th></tr></thead><tbody>
          ${(report.threads || []).map((th,index) => `<tr class="clickable" data-thread-index="${index}">
            <td><code class="cell-trunc" style="max-width:140px">${esc(th.thread_name)}</code></td><td>${esc(th.group_name || "-")}</td>
            <td style="white-space:nowrap"><strong>${th.avg_busy_ms.toFixed(2)} ms</strong></td><td style="white-space:nowrap;color:var(--muted)">${th.avg_wait_ms.toFixed(2)} ms</td>
            <td style="white-space:nowrap">${th.max_busy_ms.toFixed(2)} ms</td><td style="white-space:nowrap">${th.gc_alloc_bytes > 0 ? fmtBytes(th.gc_alloc_bytes) : "-"}</td>
          </tr>`).join("")}
        </tbody></table></div>
        <h4 style="margin:8px 0 6px;font-size:12px;color:#c084fc">GC.Alloc ${t("分配调用栈热点 (点击进 Sandwich 追查调用者)", "Allocation Hotspots (Click for Sandwich)")}</h4>
        <div class="scroll-box" style="max-height:145px"><table class="data"><thead><tr><th>Caller &rarr; GC.Alloc</th><th>Avg/Frame</th><th>Total</th><th>Count</th></tr></thead><tbody>
          ${(report.gc_hotspots || []).map(g => `<tr class="clickable" onclick="jumpRawToSandwich(${eventValue(g.marker_name)})"><td><code class="cell-trunc" style="max-width:250px" title="${esc(g.marker_name)}">${esc(g.marker_name)}</code></td><td style="white-space:nowrap"><strong>${fmtBytes(g.avg_bytes_per_frame)}</strong></td><td style="white-space:nowrap">${fmtBytes(g.total_bytes)}</td><td>${g.alloc_count}</td></tr>`).join("") || `<tr><td colspan="4" style="color:#22c55e">Zero GC.Alloc!</td></tr>`}
        </tbody></table></div>
      </div>
    </div>
  `;
  const budgetDetails = container.querySelector("#cpuBudgetDetails");
  budgetDetails?.addEventListener("toggle", () => {
    if (budgetDetails.isConnected) rs.budgetExpanded = budgetDetails.open;
  });
  for(const row of container.querySelectorAll("[data-thread-index]")){
    const summary=report.threads[row.dataset.threadIndex];
    const name=[summary.group_name,summary.thread_name].filter(Boolean).join(".");
    const thread=threads.find(x=>x.name===name&&Number(x.id)===summary.thread_id);
    if(!thread){row.classList.remove("clickable");continue;}
    row.classList.toggle("selected-row",thread.id===rs.detailThread);
    row.onclick=()=>selectRawThread(thread);
  }
  bindCpuDetailControls(ctx);
  await Promise.all([renderCpuFlameSubView(artId),renderCpuMarkerSeries(ctx)]);
}

function updateCpuFocusedFrame(ctx) {
  const el=document.getElementById("cpuFocusedFrame");
  if (el) {
    const rs=STATE.raw, matched=rs.focusMarker;
    const note=matched?.calls===0?t(" · Marker 未出现"," · Marker did not run"):
      matched?.calls===null?t(" · Marker 数据不足"," · Marker data unavailable"):"";
    el.textContent=rs.focusFrame==null?"":t("当前查看：第 ","Focus: #")+rs.focusFrame+t(" 帧","")+note;
  }
  ctx.revealFrame?.(STATE.raw.focusFrame);
  ctx.redrawTimeline?.();
  cpuDetailBandPaint?.();
}

function focusCpuFrame(ctx,frame,marker) {
  if (!ctx.timeline.some(p=>p.frame_index===frame)) return;
  cpuInspectEpoch++;
  document.getElementById("cpuInspector")?.replaceChildren();
  STATE.raw.focusFrame=frame;
  STATE.raw.focusMarker=marker??null;
  updateCpuFocusedFrame(ctx);
  renderCpuFlameSubView(ctx.id).catch(showCpuDetailError);
}

function showCpuDetailError(error) {
  const el=document.getElementById("cpuInspector")||document.getElementById("cpuMarkerSummary");
  if (el) el.textContent=String(error.message||error);
}

function bindCpuDetailControls(ctx) {
  const rs=STATE.raw, ids=ctx.timeline.map(p=>p.frame_index);
  const lo=ctx.selected.length?ids.indexOf(ctx.selected[0].frame_index):0, hi=ctx.selected.length?ids.indexOf(ctx.selected.at(-1).frame_index):ids.length-1;
  const setInputs=()=>{
    const values={start:ids[lo],end:ids[hi],count:Math.max(0,hi-lo+1)};
    document.querySelectorAll("[data-frame-field]").forEach(i=>{i.value=values[i.dataset.frameField]??"";});
  };
  setInputs();
  document.querySelectorAll("[data-frame-field]").forEach(el=>el.addEventListener("keydown",ev=>{
    if(ev.key==="Escape") {setInputs();return;}
    if(ev.key!=="Enter")return;
    ev.preventDefault();
    const n=/^\d+$/.test(el.value.trim())?Number(el.value):NaN;
    const result=cpuEditSelection(ids,lo,hi,el.dataset.frameField,n);
    if(!result){setInputs();document.getElementById("cpuRangeFeedback").textContent=t(`范围无效（共 ${ids.length} 个有效帧）。`,`Invalid range (${ids.length} valid frames).`);return;}
    setRawFrameRange(`${result.start}..${result.end}`);
  }));
  document.getElementById("cpuClearSelection").onclick=()=>setRawFrameRange("");
  document.getElementById("cpuFullScale").onclick=e=>{
    rs.fullTimelineScale=!rs.fullTimelineScale;
    e.currentTarget.textContent=rs.fullTimelineScale?t("常用量程","Default scale"):t("完整量程","Full scale");ctx.redrawTimeline?.();
  };
  document.querySelector("[data-cpu-spike]").onclick=()=>focusCpuFrame(ctx,ctx.report.deep.distribution.max_frame_index);
  document.querySelectorAll("#cpuFlameSubtabs button").forEach(b=>b.onclick=()=>{
    rs.flameMode=b.dataset.fm;rs.detailInspect=null;renderCpuFlameSubView(ctx.id).catch(showCpuDetailError);
  });
  drawBrushableFrameTimeline(document.getElementById("cvFrameTimeline"),ctx);
  updateCpuFocusedFrame(ctx);
}

function jumpRawToSandwich(markerName) {
  const ctx=cpuDetailData.ctx;
  if(!ctx || ctx.id!==STATE.raw.activeId) return;
  const label=String(markerName||"").replace(/\s*->\s*GC\.Alloc$/i,"").trim();
  openCpuSandwich(ctx,label,STATE.raw.detailThread);
}

function jumpRawToSpikeFrame(artId,frameIndex) {
  const ctx=cpuDetailData.ctx;
  if(!ctx || ctx.id!==artId) return;
  focusCpuFrame(ctx,frameIndex);
  document.getElementById("cpuFlamePanel")?.scrollIntoView({block:"nearest"});
}

function jumpRawToJankOrSpike(artId) {
  const res = window.__lastCpuDeep;
  if (!res) return;
  const tl = res.deep.distribution.timeline || [];
  const janks = tl.filter(p => p.is_big_jank || p.is_jank);
  if (janks.length) {
    const worst = janks.slice().sort((a, b) => b.frame_ms - a.frame_ms)[0];
    jumpRawToSpikeFrame(artId, worst.frame_index);
  } else {
    jumpRawToSpikeFrame(artId, res.deep.distribution.max_frame_index);
  }
}

function investigateRawRecommendation(artId, idx) {
  const res = window.__lastCpuDeep;
  const r = res && res.recommendations && res.recommendations[idx];
  if (!r) return;
  const text = `${r.title_en || ""} ${r.title_zh || ""} ${r.recommendation_en || ""}`.toLowerCase();
  if (text.includes("gc") && res.gc_hotspots && res.gc_hotspots.length) {
    jumpRawToSandwich(res.gc_hotspots[0].marker_name);
  } else if (text.includes("render") || text.includes("gpu") || text.includes("draw")) {
    selectRawThread(cpuDetailData.threads.find(x=>x.role==="render")||cpuDetailData.threads.find(x=>x.role==="main"),"Render");
  } else if (text.includes("ui") || text.includes("canvas") || text.includes("script") || text.includes("update")) {
    selectRawThread(cpuDetailData.threads.find(x=>x.role==="main"),/ui|canvas/.test(text)?"Canvas":"Update");
  } else {
    jumpRawToSpikeFrame(artId, res.deep.distribution.max_frame_index);
  }
}

let __cpuFlameEpoch=0, cpuMarkerEpoch=0, cpuInspectEpoch=0, cpuDetailBandPaint=null;

function cpuViewRange() {
  const rs=STATE.raw;
  return rs.focusFrame!=null ? `${rs.focusFrame}..${rs.focusFrame}` : rs.frameRange;
}
function cpuThreadOptions(threads,selected,primaryOnly=false) {
  return threads.filter(th=>!primaryOnly||["main","render"].includes(th.role))
    .map(th=>`<option value="${esc(th.id)}" ${th.id===selected?"selected":""}>${esc(th.name)}</option>`).join("");
}
function selectCpuDetailMarker(ctx,id,thread,name) {
  if(id==null||!thread)return;
  const rs=STATE.raw, prev=rs.markerSelection;
  if(prev?.id===id&&prev.thread===thread)return;
  rs.markerSelection={id,thread,name};
  renderCpuMarkerSeries(ctx).catch(showCpuDetailError);
}

async function renderCpuFlameSubView(artId) {
  const ctx=cpuDetailData.ctx, rs=STATE.raw;
  const box=document.getElementById("cpuFlameBox"),opt=document.getElementById("cpuFlameOptions");
  if(!ctx||ctx.id!==artId||!box||!opt)return;
  const ep=++__cpuFlameEpoch, valid=()=>ep===__cpuFlameEpoch&&box.isConnected;
  const swim=rs.flameMode==="swimlanes";
  const range=cpuViewRange();
  cpuInspectEpoch++;document.getElementById("cpuInspector")?.replaceChildren();
  document.querySelectorAll("#cpuFlameSubtabs button").forEach(b=>b.classList.toggle("active",swim ? b.dataset.fm==="swimlanes" : b.dataset.fm==="left_heavy"));
  if(swim) {
    opt.innerHTML=`<button type="button" class="chip" id="swimZoomIn" aria-label="${t("放大时间轴","Zoom in time")}">＋</button>
      <button type="button" class="chip" id="swimZoomOut" aria-label="${t("缩小时间轴","Zoom out time")}">－</button>
      <button type="button" class="chip" id="swimReset">${t("重置视图","Reset view")}</button>
      <button type="button" class="chip" id="swimClearMeasure" disabled>${t("清除测量","Clear measurement")}</button>`;
    const sq=cpuDetailQuery(artId,"",{max_frames:"12"});
    const bounds=cpuFrameSelection(ctx.timeline,range);
    if(bounds.length) {sq.set("start",bounds[0].frame_index);sq.set("end",bounds.at(-1).frame_index);}
    const lanes=await apiGet("/api/cpu/swimlanes?"+sq);
    if(!valid())return;
    box.innerHTML=`<div class="crumb-bar"><strong>${t("泳道显示帧","Swimlane window")}: #${lanes.frame_start}–#${lanes.frame_end}</strong>
      <output id="swimMeasurement" role="status"></output></div>
      <p class="cpu-swim-help">${t("左栏分隔线调整下方泳道高度；右侧滚轮缩放时间，Shift + 拖动平移，左键拖动测时，单击查看样本。","Drag a left divider to resize the lane below. Scroll over the track to zoom in time; Shift + drag to pan; drag to measure, click to inspect.")}</p>
      <div class="scroll-box cpu-swim-scroll" id="cpuSwimScroller"><canvas id="cvSwim" class="viz" height="360" tabindex="0" aria-label="${t("线程泳道与时间测量","Thread timeline and time measurement")}"></canvas><div id="cpuSwimSpacer" aria-hidden="true"></div></div>`;
    mountSwimlaneCanvas(document.getElementById("cvSwim"),lanes,
      {rows:rs.swimRowsByThread??=Object.create(null),markerId:rs.focusMarker?.id,thread:rs.focusMarker?.thread,onPick:(span,lane)=>{
        selectCpuDetailMarker(ctx,span.marker_id,lane.thread_key,span.marker_name);
        showCpuSampleInspector(ctx,span,lane).catch(showCpuDetailError);
      }});
  } else {
    opt.innerHTML=`<label>${t("线程","Thread")} <select id="cpuFlameThread" aria-label="Flamegraph thread">${cpuThreadOptions(ctx.threads,rs.detailThread)}</select></label>
      <label>${t("方向","Direction")} <select id="cpuFlameDirection" aria-label="Flamegraph direction"><option value="forward">${t("正向","Forward")}</option><option value="inverted" ${rs.invertedFlame?"selected":""}>${t("倒置","Inverted")}</option></select></label>`;
    document.getElementById("cpuFlameThread").onchange=ev=>{
      rs.detailThread=ev.target.value;
      if(rs.markerSelection&&rs.markerSelection.thread!==rs.detailThread){
        rs.markerSelection=null;
        renderCpuMarkerSeries(ctx).catch(showCpuDetailError);
      }
      renderCpuFlameSubView(artId).catch(showCpuDetailError);
    };
    document.getElementById("cpuFlameDirection").onchange=ev=>{rs.invertedFlame=ev.target.value==="inverted";renderCpuFlameSubView(artId).catch(showCpuDetailError);};
    const hasRender=ctx.threads.some(x=>x.role==="render");
    if(!hasRender)opt.insertAdjacentHTML("beforeend",`<span class="sub">${t("未采到独立渲染线程","No separate render thread captured")}</span>`);
    if(rs.detailThread==null){box.textContent=t("未采到主线程","Main thread not captured");return;}
    const tree=await apiGet("/api/cpu/flame?"+cpuDetailQuery(artId,range,{tid:rs.detailThread,inverted:rs.invertedFlame?"1":"0"}));
    if(!valid())return;
    box.innerHTML=`<div class="crumb-bar"><div id="flameCrumbs"></div><div class="chip-row">
      <input id="flameSearchInp" aria-label="Highlight Marker" placeholder="${t("搜索高亮","Search highlight")}" value="${esc(rs.flameSearch||"")}" style="width:220px" />
      <span class="cpu-flame-help">${t("滚轮横向缩放 · Shift 拖动平移","Wheel to zoom X · Shift drag to pan")}</span>
      <button type="button" class="chip" id="flameResetBtn">${t("重置缩放","Reset zoom")}</button></div></div>
      <div class="scroll-box" style="max-height:420px"><canvas id="cvFlame" class="viz" height="320"></canvas></div>`;
    mountInteractiveFlameCanvas(document.getElementById("cvFlame"),tree,false,document.getElementById("flameCrumbs"),document.getElementById("flameResetBtn"),document.getElementById("flameSearchInp"),null,{
      horizontal:true,markerId:rs.focusMarker?.thread===rs.detailThread?rs.focusMarker.id:null,onPick:node=>{
        selectCpuDetailMarker(ctx,node.marker_id,rs.detailThread,node.name);
        showCpuPathInspector(ctx,node,rs.detailThread,range,rs.invertedFlame).catch(showCpuDetailError);
      }
    });
  }
}

function cpuMarkerStats(points){
  let count=0,hits=0,sum=0,min=Infinity,max=-Infinity;
  for(const {self_ms:value,calls} of points){
    if(!Number.isFinite(value))continue;
    count++;
    if(calls>0)hits++;
    sum+=value;
    min=Math.min(min,value);
    max=Math.max(max,value);
  }
  return {count,hits,total:points.length,average:count?sum/count:null,min,max};
}

function cpuMarkerRow(name,stats,{side="",color="",thread=""}={}){
  const {average,min,max,hits,count,total}=stats;
  const ms=value=>Number.isFinite(value)?value.toFixed(3)+" ms":"—";
  const cell=(label,value)=>`<td>${label} <b>${esc(value)}</b></td>`;
  const rate=count?` (${(hits*100/count).toFixed(1)}%)`:"";
  return `<tr>
    ${side?`<th scope="row" style="color:${color}">● ${side}</th>`:""}
    <td><strong title="${esc(name)}">${esc(name)}</strong></td>
    ${thread?`<td><span title="${esc(thread)}">${esc(thread)}</span></td>`:""}
    ${cell(t("平均","Mean"),ms(average))}
    ${cell(t("峰值","Peak"),ms(max))}
    ${cell(t("最小","Min"),ms(min))}
    ${cell(t("出现帧","Active"),count?`${hits}/${count}${rate}`:"—")}
    ${cell(t("覆盖","Coverage"),`${count}/${total}`)}
  </tr>`;
}

async function renderCpuMarkerSeries(ctx) {
  const rs=STATE.raw, ep=++cpuMarkerEpoch, cv=document.getElementById("cvMarkerSeries"), summary=document.getElementById("cpuMarkerSummary");
  if(!cv||!summary)return;
  const selection=rs.markerSelection;
  cv.hidden=true;
  cv.onmousemove=cv.onmouseleave=cv.onclick=null;
  cpuDetailBandPaint=null;
  if(!selection){
    summary.textContent=t("在上方火焰图或 Timeline 选择 Marker。","Select a marker in the flamegraph or Timeline above.");
    return;
  }
  const {id,thread,name}=selection;
  summary.textContent=t("读取 Marker 数据…","Loading marker series…");
  const series=await apiGet("/api/cpu/marker-series?"+cpuDetailQuery(ctx.id,rs.frameRange,{tid:thread,marker:id}));
  if(ep!==cpuMarkerEpoch||!cv.isConnected)return;
  const points=(series.points||series).map(p=>({frame:p.frame_index,value:p.self_ms,calls:p.calls}));
  cv.hidden=false;
  const stats=cpuMarkerStats(series.points||series);
  const {average,max}=stats;
  const threadName=ctx.threads.find(th=>th.id===selection.thread)?.name||selection.thread;
  summary.innerHTML=`<table class="cpu-marker-lines"><tbody>${cpuMarkerRow(name||`#${id}`,stats,{thread:threadName})}</tbody></table>`;
  let hover=null;
  let ruler={};
  const draw=()=>{
    const {ctx:g,w,h}=setupHiDpiCanvas(cv);
    const axes=cpuMarkerAxes(g,w,h,points.length,max>0?max:.001,t("采集帧号","Recorded frame"),i=>"#"+points[i].frame);
    const {L,R,T,B,x,y}=axes;
    ruler={L,R};
    cv.dataset.xTicks=String(axes.xTicks);cv.dataset.yTicks=String(axes.yTicks);
    cv.dataset.meanSeries=average==null?"0":"1";
    g.strokeStyle="#38bdf8";g.lineWidth=1.5;g.beginPath();let active=false;
    points.forEach((p,i)=>{if(p.value==null){active=false;return;}if(active)g.lineTo(x(i),y(p.value));else g.moveTo(x(i),y(p.value));active=true;});g.stroke();
    cpuMarkerMean(g,axes,average,"#fbbf24",t("平均","Mean"));
    g.fillStyle="#38bdf8";
    points.forEach((p,i)=>{
      if(p.value!=null&&(points.length<=32||(points[i-1]?.value==null&&points[i+1]?.value==null))){
        g.beginPath();g.arc(x(i),y(p.value),3,0,Math.PI*2);g.fill();
      }
    });
    const focus=points.findIndex(p=>p.frame===rs.focusFrame);
    for(const i of new Set([hover,focus]))if(i!=null&&i>=0&&points[i]){
      g.strokeStyle=i===hover?"#94a3b8":"#fbbf24";g.beginPath();g.moveTo(x(i),T);g.lineTo(x(i),B);g.stroke();
      if(points[i].value!=null){g.fillStyle="#38bdf8";g.beginPath();g.arc(x(i),y(points[i].value),3.5,0,Math.PI*2);g.fill();}
    }
  };
  const hit=ev=>Math.max(0,Math.min(points.length-1,Math.round((ev.clientX-cv.getBoundingClientRect().left-ruler.L)/Math.max(1,ruler.R-ruler.L)*(points.length-1))));
  cv.onmousemove=ev=>{hover=hit(ev);const p=points[hover];if(p)showTip(ev,`#${p.frame} · ${p.value==null?t("未采到","No measurement"):p.value.toFixed(3)+" ms"} · ${p.calls??"—"} calls`);draw();};
  cv.onmouseleave=()=>{hover=null;hideTip();draw();};
  cv.onclick=ev=>{const p=points[hit(ev)];if(p){focusCpuFrame(ctx,p.frame,{id,thread,calls:p.calls});draw();}};
  cpuDetailBandPaint=draw;
  draw();
  if(!cv.redrawMarker){
    window.__canvasRedraws.push(()=>{if(cv.isConnected&&!cv.hidden)cv.redrawMarker();});
  }
  cv.redrawMarker=draw;
}

function cpuMetadataRows(fields) {
  return (fields||[]).map(f=>`<tr><td>${esc(f.name)}</td><td>${esc(f.data_type)}${f.wire_tag==null?"":` · #${esc(f.wire_tag)}`}</td><td>${esc(f.unit??"")}</td><td><code>${esc(f.value??"—")}</code></td></tr>`).join("");
}
function cpuInspectPanel(title,render) {
  const box=document.getElementById("cpuInspector");
  if(!box)return null;
  box.innerHTML=`<div class="panel"><div class="panel-hdr"><h3 class="panel-title">${esc(title)}</h3><div class="chip-row" id="cpuInspectorTools"><button type="button" class="chip" data-close-cpu-inspect>${t("关闭","Close")}</button></div></div>${render}</div>`;
  box.querySelector("[data-close-cpu-inspect]").onclick=()=>{cpuInspectEpoch++;box.replaceChildren();};
  return box;
}
function addCpuInspectAction(box,label,run) {
  const el=document.createElement("button");el.type="button";el.className="chip";el.textContent=label;el.onclick=()=>Promise.resolve().then(run).catch(showCpuDetailError);box.querySelector("#cpuInspectorTools").append(el);
}
async function copyCpuRows(rows) {
  const value=rows.map(x=>JSON.stringify(x)).join("\n");
  const box=document.getElementById("cpuInspector");
  if(!box)return;
  let copied=false;
  try {if(navigator.clipboard){await navigator.clipboard.writeText(value);copied=true;}} catch {}
  if(!box.isConnected)return;
  if(!copied) {
    const area=document.createElement("textarea");
    area.value=value;area.readOnly=true;area.rows=6;area.style.width="100%";box.append(area);
    area.focus();area.select();
    const note=document.createElement("p");
    note.textContent=t("浏览器未允许直接复制，已选中文字，可手动复制。","Browser blocked direct clipboard access. Copy the selected text manually.");box.append(note);
    return;
  }
  const e=box.querySelector("#cpuInspectorTools");if(e){const n=document.createElement("span");n.setAttribute("role","status");n.textContent=t("已复制采样明细","Sample rows copied");e.append(n);}
}
async function showCpuSampleInspector(ctx,span,lane) {
  const ep=++cpuInspectEpoch;
  const rec=await apiGet("/api/cpu/sample?"+cpuDetailQuery(ctx.id,"",{tid:lane.thread_key,frame:span.frame_index,sample:span.sample_index}));
  if(ep!==cpuInspectEpoch||cpuDetailData.ctx!==ctx)return;
  const b=cpuInspectPanel(rec.marker_name,`<p>#${rec.frame_index} · ${esc(lane.thread_name)} · ${rec.total_ms.toFixed(3)} ms · Self ${rec.self_ms.toFixed(3)} ms</p>
    ${rec.related_object?`<p>${esc(rec.related_object)}</p>`:""}${rec.instance_id!=null?`<p>Instance ID: <code>${esc(rec.instance_id)}</code></p>`:""}
    ${rec.fields?.length?`<div class="scroll-box"><table class="data"><thead><tr><th>Field</th><th>Type</th><th>Unit</th><th>Value</th></tr></thead><tbody>${cpuMetadataRows(rec.fields)}</tbody></table></div>`:`<p>${t("这次调用没有采到额外字段。","This sample has no captured metadata fields.")}</p>`}`);
  if(b){addCpuInspectAction(b,t("查看上下游","Callers & callees"),()=>openCpuSandwich(ctx,rec.marker_name,lane.thread_key,rec.marker_id));addCpuInspectAction(b,t("复制采样明细","Copy sample"),()=>copyCpuRows([rec]));}
}
async function showCpuPathInspector(ctx,node,tid,range,inverted) {
  const ep=++cpuInspectEpoch, path=node.path;
  if(!path?.length)return;
  const base={tid,path:path.join(","),inverted:inverted?"1":"0",limit:"100"};
  const getPage=offset=>apiGet("/api/cpu/path-metadata?"+cpuDetailQuery(ctx.id,range,{...base,offset}));
  const meta=await getPage(0);
  if(ep!==cpuInspectEpoch||cpuDetailData.ctx!==ctx)return;
  const focus=node.name;
  const b=cpuInspectPanel(focus,`<p>${meta.matched_calls} ${t("次匹配调用","matching calls")}</p>
      <div class="scroll-box" style="max-height:240px"><table class="data"><thead><tr><th>Field</th><th>Coverage</th><th>Unique</th><th>Common values</th></tr></thead><tbody>
      ${meta.fields.map(f=>`<tr><td>${esc(f.name)} · ${esc(f.data_type)} ${esc(f.unit??"")}</td><td>${f.present} / ${meta.matched_calls}</td><td>${f.unique}</td><td>${f.top.map(v=>esc(v.value)+" × "+v.count).join(" · ")}</td></tr>`).join("")}</tbody></table></div>
      <details><summary>${t("查看前 100 条原始记录","First 100 original samples")}</summary><pre style="max-height:230px;overflow:auto">${esc(meta.records.map(row=>JSON.stringify(row)).join("\n"))}</pre></details>`);
  if(b){
    addCpuInspectAction(b,t("查看上下游","Callers & callees"),()=>openCpuSandwich(ctx,focus,tid,node.marker_id));
    addCpuInspectAction(b,t("复制采样明细","Copy samples"),async()=>{
      const out=[...meta.records];let offset=out.length;
      while(offset<meta.matched_calls){const next=await getPage(offset);if(!next.records.length)throw new Error("Incomplete metadata export");out.push(...next.records);offset+=next.records.length;}
      await copyCpuRows(out);
    });
  }
}
async function openCpuSandwich(ctx,marker,tid,markerId=null) {
  if(!marker||!tid)return;
  const ep=++cpuInspectEpoch;
  const data=await apiGet("/api/cpu/sandwich?"+cpuDetailQuery(ctx.id,cpuViewRange(),{focus:marker,tid,...(markerId!=null?{marker:markerId}:{})}));
  if(ep!==cpuInspectEpoch||cpuDetailData.ctx!==ctx)return;
  const tab=(rows,title)=>`<div><h4>${title}</h4><div class="scroll-box" style="max-height:240px"><table class="data"><thead><tr><th>Marker</th><th>Total ms</th><th>Share</th><th>Calls</th></tr></thead><tbody>
    ${(rows||[]).map(r=>`<tr><td>${esc(r.marker_name)}</td><td>${r.total_ms.toFixed(3)}</td><td>${r.share_pct.toFixed(1)}%</td><td>${r.calls}</td></tr>`).join("")}</tbody></table></div></div>`;
  cpuInspectPanel(marker+" · "+t("查看上下游","Callers & callees"),`<div class="grid-equal">${tab(data.callers,t("调用方","Callers"))}${tab(data.callees,t("子调用","Callees"))}</div>`);
}

const cpuCompareCache=new Map();
function cpuCompareScope(id, range, extras={}) {
  const endpoint="/api/compare/cpu/scope?"+cpuDetailQuery(id,range,extras);
  if(!extras.timeline)return apiGet(endpoint);
  if(!cpuCompareCache.has(id)) {
    if(cpuCompareCache.size>=6)cpuCompareCache.delete(cpuCompareCache.keys().next().value);
    cpuCompareCache.set(id,apiGet(endpoint).catch(e=>{cpuCompareCache.delete(id);throw e;}));
  }
  return cpuCompareCache.get(id);
}
const cpuCmpEmpty="—";
const cpuCmpNs=x=>BigInt(x?.total_ns||0);
const cpuCmpCalls=x=>BigInt(x?.calls||0);
const cpuCmpNumeric=(x,decimals=3,signed=false)=>x==null||!Number.isFinite(x)?cpuCmpEmpty:
  ((x>0&&Number(x.toFixed(decimals))!==0&&signed?"+":"")+(Number(x.toFixed(decimals))===0 ? (0).toFixed(decimals) : x.toFixed(decimals)));
function cpuCmpPairing(a,b,path=[]) {
  const key=JSON.stringify(path);
  const m=new Map();
  for(const [which,root] of [["a",a],["b",b]])for(const n of root?.children||[]){
    const step=JSON.stringify([n.name,n.category]);
    let p=m.get(step);
    if(!p)m.set(step,p={});
    p[which]=n;
  }
  return {a,b,key,path,name:a?.name||b?.name||"Root",category:a?.category||b?.category||"Root",
    children:[...m].map(([step,p])=>cpuCmpPairing(p.a,p.b,[...path,JSON.parse(step)]))};
}
// Compute the signed numerator before converting to a decimal; no early rounding
// or precision loss when almost-equal nanosecond totals differ.
function cpuCmpValues(node, counts, coverage, root) {
  const [a,b]=[cpuCmpNs(node.a),cpuCmpNs(node.b)];
  const [ca,cb]=[cpuCmpCalls(node.a),cpuCmpCalls(node.b)];
  const [fa,fb]=counts.map(BigInt), both=coverage.every(Boolean)&&fa>0n&&fb>0n;
  const dn=b-a, avgDiff=b*fa-a*fb;
  const rootDn=cpuCmpNs(root.b)-cpuCmpNs(root.a), rootAvg=cpuCmpNs(root.b)*fa-cpuCmpNs(root.a)*fb;
  const aMs=coverage[0]?Number(a)/1e6:null,bMs=coverage[1]?Number(b)/1e6:null;
  return [
    both?Number(dn)/1e6:null,
    both?Number(avgDiff)/Number(fa*fb)/1e6:null,
    both?cb-ca:null,
    both&&rootDn!==0n?Number(dn)/Number(rootDn)*100:null,
    both&&rootAvg!==0n?Number(avgDiff)/Number(rootAvg)*100:null,
    aMs,bMs,
    Number(fa),Number(fb),
    coverage[0]?ca:null,coverage[1]?cb:null,
    aMs==null||fa===0n?null:aMs/Number(fa),bMs==null||fb===0n?null:bMs/Number(fb),
    aMs==null||ca===0n?null:aMs/Number(ca),bMs==null||cb===0n?null:bMs/Number(cb),
  ];
}

async function renderRawCompareView(container) {
  const rs=STATE.raw;
  const pair=[rs.compLeft,rs.compRight];
  const captures=pair.map(id=>rs.artifacts.find(a=>a.artifact_id===id&&a.blob_available));
  if(!captures.every(Boolean)||pair[0]===pair[1]){
    container.innerHTML=`<div class="panel">${t("请回到采集列表依次选择两份原始录制。","Select two distinct recordings from the capture list.")}</div>`;return;
  }
  const pairKey=JSON.stringify([...pair].sort());
  if(rs.compareUi?.pair!==pairKey)rs.compareUi={pair:pairKey,view:"tree",role:"main",inverted:false,scale:"mean",sort:1,descending:true,expanded:{},selected:"",scroll:0,viewports:{},full:{}};
  const ui=rs.compareUi;
  const findRecord=id=>getCpuRecords().find(a=>a.artifact_id===id);
  // Direct links can reach compare without first opening the list.
  const [sourceA,sourceB]=await Promise.all([
    ...pair.map(id=>cpuCompareScope(id,"",{timeline:"1"})),refreshCpuNavigation(),
  ]);
  if(!container.isConnected||rs.view!=="compare")return;
  const sources=[sourceA,sourceB], records=pair.map(findRecord);
  const colors=["#60a5fa","#fb923c"];
  const sides=["A","B"];
  let request=0, markerRequest=0, treeRoot=null, scopeResults=[], selectedRow=null;
  let budgets=[]; const budgetCache=new Map();
  let restoreScroll=ui.scroll;
  const getRange=i=>i?rs.compFramesB:rs.compFramesA;
  const setRange=(i,range)=>{if(i)rs.compFramesB=range;else rs.compFramesA=range;};
  const threads=()=>sources.map(s=>s.threads.filter(th=>th.role===ui.role));
  const chosenThreads=()=>threads().map(list=>list[0]||null);
  const warningKeys=[["project",t("项目","project")],["platform",t("平台","platform")],["device_model",t("机型","device")],["scene",t("场景","scene")],["target_fps",t("预算目标 FPS","budget target FPS")]];
  const differences=warningKeys.filter(([k])=>records[0]?.[k]!=null&&records[1]?.[k]!=null&&records[0][k]!==records[1][k]);
  container.innerHTML=`
    <div class="panel cpu-compare-head">

      ${differences.length?`<p class="cpu-compare-warning">${t("采集条件不同：","Different capture conditions: ")}${esc(differences.map(([,label])=>label).join(" · "))}</p>`:""}
    </div>
    ${sides.map((side,i)=>`<section class="panel" id="cpuCompareSide${side}">
      <div class="panel-hdr"><h3 class="panel-title" style="color:${colors[i]}">${i?t("对照 B","Candidate B"):t("基线 A","Baseline A")} · ${esc(captures[i].original_filename)}</h3>
        <div class="chip-row">
          <label>${t("开始帧","Start")} <input aria-label="${side} Start frame" data-frame-field="start" inputmode="numeric" size="7"></label>
          <label>${t("结束帧","End")} <input aria-label="${side} End frame" data-frame-field="end" inputmode="numeric" size="7"></label>
          <label>${t("帧数","Count")} <input aria-label="${side} Frame count" data-frame-field="count" inputmode="numeric" size="6"></label>
          <button type="button" class="chip" data-restore>${t("全部帧","All frames")}</button>
          <button type="button" class="chip" data-scale>${t("完整量程","Full scale")}</button>
          <button type="button" class="chip" id="cpuOpen${side}">${t("打开详情","Open capture")}</button>
          <span role="status" data-feedback></span>
        </div>
      </div>
      <canvas id="cvCompareTimeline${side}" class="viz" height="135" aria-label="${side} frame timeline"></canvas>
    </section>`).join("")}
    <div id="rawCompBox"></div>
    <div class="panel">
      <div class="panel-hdr">
        <div class="subtabs" id="cpuCompareTabs"><button data-view="tree">${t("调用树","TreeList")}</button><button data-view="flame">${t("火焰图","Flame")}</button></div>
        <div class="chip-row">
          <label>${t("线程","Thread")} <select id="cpuCompareThread"><option value="main">${t("主线程","Main thread")}</option><option value="render">${t("渲染线程","Render thread")}</option></select></label>
          <label>${t("方向","Direction")} <select id="cpuCompareDirection"><option value="0">${t("正向","Forward")}</option><option value="1">${t("倒置","Inverted")}</option></select></label>
          <label id="cpuCompareScaleLabel">${t("块宽","Width")} <select id="cpuCompareScale"><option value="mean">${t("每帧","Per frame")}</option><option value="total">${t("总量","Total")}</option></select></label>
        </div>
      </div>
      <p class="sub" id="cpuCompareCoverage"></p>
      <div id="cpuCompareCallView"></div>
    </div>
    <div class="panel" id="cpuCompareMarker"><h3 class="panel-title">${t("Marker 逐帧自耗时","Marker self time per frame")}</h3>
      <div id="cpuCompareMarkerPlot"></div></div>`;
  const pick=id=>container.querySelector("#"+id);
  for(let i=0;i<2;i++){
    const side=sides[i], el=pick("cpuCompareSide"+side);
    const cv=pick("cvCompareTimeline"+side), id=pair[i], timeline=sources[i].timeline;
    const ref=records[i]?.target_fps>0?1000/records[i].target_fps:null;
    const inputs=[...el.querySelectorAll("[data-frame-field]")];
    const edit=value=>{el.querySelector("[data-feedback]").textContent=value;};
    const draw=()=>{
      const range=getRange(i), selected=cpuFrameSelection(timeline,range);
      if(!selected.length)edit(t("选区没有实际采集帧","No captured frames in this range"));
      for(const [f,v] of [["start",selected[0]?.frame_index],["end",selected.at(-1)?.frame_index],["count",selected.length]])el.querySelector(`[data-frame-field=${f}]`).value=v??"";
      const view={frameRange:range,focusFrame:null,
        get detailViewport(){return ui.viewports[id];},set detailViewport(v){ui.viewports[id]=v;},
        get fullTimelineScale(){return ui.full[id];}};
      const ctx={timeline,selected,reference:ref,precision:3};
      drawBrushableFrameTimeline(cv,ctx,view,apply);
      const sb=el.querySelector("[data-scale]");sb.textContent=ui.full[id]?t("常用量程","Default scale"):t("完整量程","Full scale");
    };
    const apply=range=>{setRange(i,range);edit("");saveCpuRoute();draw();load();};
    const ids=timeline.map(f=>f.frame_index);
    for(const input of inputs)input.onkeydown=e=>{
      if(e.key!=="Enter")return;
      const selected=cpuFrameSelection(timeline,getRange(i)), lo=ids.indexOf(selected[0]?.frame_index), hi=ids.indexOf(selected.at(-1)?.frame_index);
      const n=/^\d+$/.test(input.value.trim())?Number(input.value):NaN;
      const next=cpuEditSelection(ids,Math.max(0,lo),hi<0?ids.length-1:hi,input.dataset.frameField,n);
      if(!next){draw();edit(t("选区无效","Invalid captured frame range"));return;}
      apply(`${next.start}..${next.end}`);
    };
    el.querySelector("[data-restore]").onclick=()=>apply("");
    el.querySelector("[data-scale]").onclick=()=>{ui.full[id]=!ui.full[id];draw();saveCpuRoute();};
    pick("cpuOpen"+side).onclick=()=>openCpuDetails(id,getRange(i));
    draw();
  }
  const treeLabels=[t("总耗时 Δ (ms)","Total Δ (ms)"),t("均帧 Δ (ms)","Per-frame Δ (ms)"),"Count Δ",
    t("总耗时变化贡献率","Total Δ contribution"),t("均帧变化贡献率","Per-frame Δ contribution"),"A Total (ms)","B Total (ms)",
    "A Frames","B Frames","A Count","B Count","A ms/frame","B ms/frame","A ms/call","B ms/call"];
  const formatCell=(n,i)=>n==null?cpuCmpEmpty:typeof n==="bigint"?((i===2&&n>0n?"+":"")+n.toString()):
    cpuCmpNumeric(n,[7,8].includes(i)?0:i===3||i===4?2:3,i<5)+([3,4].includes(i)?"%":"");
  const threadSelect=pick("cpuCompareThread"), direction=pick("cpuCompareDirection"), scale=pick("cpuCompareScale");
  threadSelect.value=ui.role;direction.value=ui.inverted?"1":"0";scale.value=ui.scale;
  threadSelect.querySelector('option[value="render"]').disabled=!sources.some(s=>s.threads.some(th=>th.role==="render"));
  if(threadSelect.selectedOptions[0]?.disabled){ui.role="main";threadSelect.value="main";}
  threadSelect.onchange=()=>{ui.role=threadSelect.value;ui.selected="";ui.expanded={};load();};
  direction.onchange=()=>{ui.inverted=direction.value==="1";ui.selected="";ui.expanded={};load();};
  scale.onchange=()=>{ui.scale=scale.value;drawCallView();saveCpuRoute();};
  pick("cpuCompareTabs").querySelectorAll("button").forEach(el=>el.onclick=()=>{
    ui.view=el.dataset.view;restoreScroll=ui.scroll;drawCallView();saveCpuRoute();
  });

  function buildMetrics(){
    const rows=[["health",t("健康分","Health score")],["fps","FPS"],["mean_ms",t("平均帧耗时 (ms)","Mean frame (ms)")],["median_ms","Median (ms)"],["p95_ms","P95 (ms)"],
      ["low_fps","1% Low FPS"],["jank","Jank"],["big_jank","Big Jank"],["gc_per_frame","GC.Alloc (B/frame)"]];
    pick("rawCompBox").innerHTML=`<div class="kpis">${rows.map(([k,title])=>{
      const [a,b]=scopeResults.map((s,i)=>k==="health"?budgets[i]?.health?.score??null:s.frames?s.stats[k]:null), d=a==null||b==null?null:b-a, p=["jank","big_jank"].includes(k)?0:3;
      return `<div class="kpi"><div class="lbl">${esc(title)}</div><div class="val">${cpuCmpNumeric(d,p,true)}</div>
        <div class="sub">A ${cpuCmpNumeric(a,p)} · B ${cpuCmpNumeric(b,p)}</div></div>`;
    }).join("")}</div>`;
  }
  function drawCallView(){
    const box=pick("cpuCompareCallView");if(!box||!treeRoot)return;
    pick("cpuCompareScaleLabel").hidden=ui.view!=="flame";
    pick("cpuCompareTabs").querySelectorAll("button").forEach(b=>b.classList.toggle("active",b.dataset.view===ui.view));
    const counts=scopeResults.map(s=>s.frames), coverage=scopeResults.map(s=>!!s.tree&&s.thread_frames===s.frames);
    if(!treeRoot.children.length){box.textContent=t("所选线程没有可画的样本。","No samples on the selected thread.");return;}
    const get=n=>cpuCmpValues(n,counts,coverage,treeRoot);
    const choose=n=>{if(n.path.length){ui.selected=n.key;selectedRow=n;saveCpuRoute();loadMarker();}};
    if(ui.view==="flame"){
      box.innerHTML=`<div class="cpu-compare-flame">
        <div class="chip-row" aria-label="${t("火焰图图例","Flame legend")}">
          ${sides.map((side,i)=>`<span style="color:${colors[i]}">● ${i?t("对照 B","Candidate B"):t("基线 A","Baseline A")}</span>`).join("")}
          <span class="sub">${ui.scale==="total"?t("块宽 = A + B · 总耗时 (ms)","Width = A + B · total (ms)"):t("块宽 = A + B · 各自选区均帧耗时 (ms/帧)","Width = A + B · per frame (ms/frame)")}</span>
        </div>
        <div class="scroll-box" style="max-height:350px"><canvas class="viz" id="cvCompareFlame" height="210" aria-label="${t("合并 A/B 火焰图","Unified A/B flame graph")}"></canvas></div></div>`;
      const weight=(n,i)=>{
        if(!scopeResults[i].tree || scopeResults[i].thread_frames!==counts[i])return null;
        const base=Number(cpuCmpNs(i?n.b:n.a))/1e6;
        return ui.scale==="total"?base:counts[i]>0?base/counts[i]:null;
      };
      mountCpuCompareFlame(pick("cvCompareFlame"),treeRoot,weight,colors,choose,ui.selected);
      return;
    }
    const sortValue=n=>ui.sort<0?n.name:get(n)[ui.sort];
    const compare=(a,b)=>{
      const x=sortValue(a),y=sortValue(b);
      if(x==null||y==null)return x==null?(y==null?0:1):-1;
      const sign=typeof x==="string"?x.localeCompare(y):x<y?-1:x>y?1:0;
      return (ui.descending?-sign:sign)||a.key.localeCompare(b.key);
    };
    const flat=[];
    const visit=(n,depth,parent)=>{
      const item={n,depth,parent,name:n.name,kids:!!n.children.length,open:!depth||!!ui.expanded[n.key]};
      flat.push(item);
      if(item.open)[...n.children].sort(compare).forEach(c=>visit(c,depth+1,item));
    };
    visit(treeRoot,0);
    const label=(title,i)=>`<th aria-sort="${ui.sort===i?(ui.descending?"descending":"ascending"):"none"}"><button type="button" class="chip" data-sort="${i}">${esc(title)}${ui.sort===i?(ui.descending?" ↓":" ↑"):""}</button></th>`;
    const focused=box.contains(document.activeElement);
    box.innerHTML=`<div class="scroll-box cpu-compare-tree"><table class="data"><thead><tr>${label("Marker",-1)}${treeLabels.map(label).join("")}</tr></thead><tbody></tbody></table></div>`;
    const sc=box.firstElementChild, body=sc.querySelector("tbody"), ncols=treeLabels.length+1, h=32;
    const renderRows=()=>{
      const start=Math.min(flat.length,Math.max(0,Math.floor(sc.scrollTop/h)-10)), end=Math.min(flat.length,start+Math.ceil(sc.clientHeight/h)+22);
      const spacer=n=>n>0?`<tr aria-hidden="true" class="cpu-compare-spacer"><td colspan="${ncols}" style="height:${n*h}px"></td></tr>`:"";
      body.innerHTML=spacer(start)+flat.slice(start,end).map(({n,depth},i)=>`<tr data-row="${start+i}" class="clickable ${(ui.treeCursor??ui.selected)===n.key?"selected-row":""}">
          <td><div class="cpu-path"><span class="marker-name" style="padding-left:${depth*13}px" title="${esc(n.name)}">${n.children.length&&depth?`<button type="button" class="chip" data-branch aria-expanded="${!!ui.expanded[n.key]}">${ui.expanded[n.key]?"▾":"▸"}</button>`:'<i aria-hidden="true"></i>'} ${esc(n.name)}</span></div></td>
          ${get(n).map((v,j)=>`<td>${formatCell(v,j)}</td>`).join("")}
        </tr>`).join("")+spacer(flat.length-end);
    };
    renderRows();
    sc.scrollTop=restoreScroll||0;
    sc.onscroll=()=>{ui.scroll=sc.scrollTop;renderRows();};
    const nav=stackNavigation(sc,13,h);
    const sync=()=>nav.sync(flat,flat.find(r=>r.n.key===ui.treeCursor),activate,{draw:renderRows});
    function activate(item,toggle){
      const {n,depth}=item;
      sc.focus({preventScroll:true});
      ui.treeCursor=n.key;
      if(toggle&&depth){
        ui.expanded[n.key]=!ui.expanded[n.key];restoreScroll=sc.scrollTop;drawCallView();saveCpuRoute();
      }else{choose(n);renderRows();sync();}
    }
    body.onclick=e=>{
      const row=e.target.closest("tr[data-row]");
      if(row)activate(flat[row.dataset.row],!!e.target.closest("[data-branch]"));
    };
    if(focused)sc.focus({preventScroll:true});
    sync();
    sc.querySelectorAll("[data-sort]").forEach(btn=>btn.onclick=()=>{
      const col=+btn.dataset.sort;ui.descending=col===ui.sort?!ui.descending:col!==-1;ui.sort=col;
      restoreScroll=0;ui.scroll=0;drawCallView();saveCpuRoute();
    });
    renderRows();
  }
  function querySide(i,extra={}){
    const thread=chosenThreads()[i];
    return cpuCompareScope(pair[i],getRange(i),{...(thread?{tid:thread.id}:{}),inverted:ui.inverted?"1":"0",...extra});
  }
  function budgetSide(i){
    const key="/api/cpu/budget?"+cpuDetailQuery(pair[i],getRange(i));
    if(!budgetCache.has(key)){
      if(budgetCache.size>=16)budgetCache.delete(budgetCache.keys().next().value);
      budgetCache.set(key,apiGet(key).catch(()=>null));
    }
    return budgetCache.get(key);
  }
  async function load(){
    const token=++request;
    markerRequest++;
    try {
      const [results,computedBudgets]=await Promise.all([Promise.all(sides.map((_,i)=>querySide(i))),Promise.all(sides.map((_,i)=>budgetSide(i)))]);
      if(token!==request||!container.isConnected)return;
      scopeResults=results;budgets=computedBudgets;treeRoot=cpuCmpPairing(results[0].tree,results[1].tree);
      const selected=ui.selected;
      const find=n=>n.key===selected?n:n.children.map(find).find(Boolean);
      selectedRow=selected?find(treeRoot):null;
      pick("cpuCompareCoverage").textContent=results.map((s,i)=>`${sides[i]}: ${chosenThreads()[i]?.name||t("未采到该线程","Thread unavailable")} · ${s.frames} ${t("帧","frames")}${s.thread_frames!==s.frames&&s.tree?` (${s.thread_frames} ${t("帧含该线程","with this thread")})`:""}`).join(" · ");
      buildMetrics();drawCallView();loadMarker();
    }catch(e){if(token===request&&container.isConnected)pick("rawCompBox").textContent=e.message;}
  }
  async function loadMarker(){
    const box=pick("cpuCompareMarkerPlot"), row=selectedRow, ep=++markerRequest, th=chosenThreads();
    if(!row?.path.length){box.textContent=t("在调用树或火焰图中选择 Marker。","Select a marker in the tree or flame.");return;}
    const [name,category]=row.path[ui.inverted?0:row.path.length-1];
    try{
      const plots=await Promise.all(sides.map((_,i)=>th[i]?querySide(i,{marker_name:name,category_name:category}):Promise.resolve({points:cpuFrameSelection(sources[i].timeline,getRange(i)).map(p=>({frame_index:p.frame_index,self_ms:null}))})));
      if(ep!==markerRequest||!box.isConnected)return;
      const rows=plots.map(({points},i)=>cpuMarkerRow(name,cpuMarkerStats(points),{
        side:sides[i],color:colors[i]
      })).join("");
      box.innerHTML=`<div class="cpu-marker-summary"><table class="cpu-marker-lines"><tbody>${rows}</tbody></table></div>
        <canvas id="cvCompareMarker" title="${t("右键打开实际帧","Right-click to open a recorded frame")}" class="viz" height="248"></canvas><div id="cpuCompareMarkerMenu" class="chip-row" role="group"></div>`;
      mountCpuCompareMarker(pick("cvCompareMarker"),plots.map(p=>p.points),colors,(points)=>{
        const menu=pick("cpuCompareMarkerMenu");menu.replaceChildren();
        points.forEach((p,i)=>{
          if(!p)return;
          const btn=document.createElement("button");btn.className="chip";btn.textContent=`${t("打开","Open")} ${sides[i]} · #${p.frame_index}`;
          btn.onclick=()=>navigateCpu("analyze",{id:pair[i],frames:getRange(i),marker:name,
            focus:{art:pair[i],frame:p.frame_index,thread:th[i]?.id||null,id:p.marker_id??null,name,calls:p.calls??null}});
          menu.append(btn);
        });
        menu.querySelector("button")?.focus();
      });
    }catch(e){if(ep===markerRequest&&box.isConnected)box.textContent=e.message;}
  }
  await load();
}

function mountCpuCompareFlame(cv,root,weight,colors,choose,selected){
  const hits=[], rowHeight=34;
  // Inclusive costs are additive on both sides. A single split block per
  // path therefore fits its children even when a hot branch changes sides.
  function paired(n){
    const values=[weight(n,0),weight(n,1)];
    const slot=(values[0]??0)+(values[1]??0);
    const children=n.children.map(paired).filter(c=>c.slot>0)
      .sort((a,b)=>b.slot-a.slot||a.n.key.localeCompare(b.n.key));
    return {n,values,children,slot,depth:1+children.reduce((m,c)=>Math.max(m,c.depth),0)};
  }
  const layout=paired(root);
  const parents=new WeakMap();
  let path=[layout];
  cv.height=Math.max(42,layout.depth*rowHeight+6);
  function render(){
    hits.length=0;const {ctx,w,h}=setupHiDpiCanvas(cv);
    const focus=path.at(-1), scale=Math.max(0,w-10)/(focus.slot||1);
    ctx.clearRect(0,0,w,h);
    function visit(cell,x,depth,context=false){
      const {n,values,children}=cell, unit=context?(w-10)/cell.slot:scale,width=cell.slot*unit;
      if(width<.7)return x+width;
      const y=3+depth*rowHeight;
      let start=x;
      values.forEach((value,i)=>{
        if(!value)return;
        ctx.fillStyle=colors[i];
        ctx.fillRect(start,y,value*unit,rowHeight-2);
        start+=value*unit;
      });
      ctx.save();
      ctx.strokeStyle=n.key===selected?"#fff":"#0f172a";
      ctx.lineWidth=n.key===selected?3:1;
      ctx.strokeRect(x,y,width,rowHeight-2);
      ctx.beginPath();ctx.rect(x+3,y,Math.max(0,width-6),rowHeight-2);ctx.clip();
      ctx.fillStyle="#081322";ctx.font="600 12px system-ui";
      const caption=values.map((v,i)=>(i?"B ":"A ")+(v==null?"—":cpuCmpNumeric(v))).join("  ");
      const label=n.name+"   "+caption;
      ctx.fillText(ctx.measureText(label).width+12<width?label:n.name,x+6,y+20);
      ctx.restore();
      hits.push({x,y,w:width,n,values,cell});
      if(context)return;
      let next=x;
      for(const child of children){parents.set(child,cell);next=visit(child,next,depth+1);}
      return x+width;
    }
    if(layout.slot>0){
      ctx.globalAlpha=.6;
      path.slice(0,-1).forEach((cell,i)=>visit(cell,4,i,true));
      ctx.globalAlpha=1;
      visit(focus,4,path.length-1);
    }
    else {
      ctx.fillStyle="#cbd5e1";
      ctx.fillText(t("无可绘制耗时，请检查选区和线程覆盖。","No time to plot. Check range and thread coverage."),8,24);
    }
    cv.dataset.compareGraph="unified";
    cv.dataset.pathSlots=String(hits.length);
  }
  function hit(e){
    const b=cv.getBoundingClientRect(),x=e.clientX-b.left,y=e.clientY-b.top;
    return hits.find(h=>x>=h.x&&x<h.x+h.w&&y>=h.y&&y<h.y+rowHeight);
  }
  cv.onclick=e=>{const found=hit(e);if(found){
    path=[];
    for(let cell=found.cell;cell;cell=parents.get(cell))path.push(cell);
    path.reverse();
    selected=found.n.key;choose(found.n);render();
  }};
  cv.onmousemove=e=>{
    const found=hit(e);if(!found){hideTip();return;}
    const detail=found.values.map((v,i)=>`${i?"B":"A"}: ${v==null?t("未采到","Unavailable"):cpuCmpNumeric(v)+" ms"}`).join(" · ");
    showTip(e,`${found.n.name}
${detail}`);
  };
  cv.onmouseleave=hideTip;render();window.__canvasRedraws.push(()=>{if(cv.isConnected)render();});
}

// Use readable steps on both charts; frame ordinals are shared by A/B without
// pretending that their absolute frame IDs or timestamps align.
function cpuMarkerAxes(g,w,h,n,max,xLabel,xText){
  g.font="12px system-ui";
  const tickWidth=n?Math.max(g.measureText(xText(0)).width,g.measureText(xText(n-1)).width):0;
  const L=70,R=w-Math.max(24,tickWidth/2+5),T=w<420?70:46,B=h-46;
  const raw=Math.max(.001,max)*1.12/4, power=10**Math.floor(Math.log10(raw));
  const step=[1,2,2.5,5,10].find(v=>v*power>=raw)*power;
  const cap=step*4;
  const x=i=>L+(n<=1?.5:i/(n-1))*Math.max(1,R-L), y=v=>B-v/cap*(B-T);
  g.clearRect(0,0,w,h);g.lineWidth=1;
  g.textAlign="right";g.textBaseline="middle";
  for(let i=0;i<=4;i++){
    const v=step*i, py=y(v);
    g.strokeStyle="#27354b";g.beginPath();g.moveTo(L,py);g.lineTo(R,py);g.stroke();
    g.fillStyle="#a8b6cb";g.fillText(v===0?"0":String(Number(v.toPrecision(4))),L-7,py);
  }
  g.strokeStyle="#64748b";g.beginPath();g.moveTo(L,T);g.lineTo(L,B);g.lineTo(R,B);g.stroke();
  g.fillStyle="#b6c4d7";g.textAlign="left";g.fillText("ms",L-26,T-19);
  const intervals=Math.min(8,Math.max(1,Math.floor((R-L)/Math.max(65,tickWidth+10))),n-1);
  const indices=n===0?[]:n===1?[0]:Array.from({length:intervals+1},(_,i)=>Math.round(i*(n-1)/intervals));
  for(const i of indices){
    const px=x(i);g.strokeStyle="#475569";g.beginPath();g.moveTo(px,B);g.lineTo(px,B+4);g.stroke();
    g.fillStyle="#a8b6cb";g.textAlign="center";g.fillText(xText(i),px,B+13);
  }
  g.fillStyle="#b6c4d7";g.textAlign="center";g.fillText(xLabel,(L+R)/2,h-8);
  g.textAlign="left";g.textBaseline="alphabetic";
  return {L,R,T,B,x,y,yTicks:5,xTicks:indices.length};
}
function cpuMarkerMean(g,axes,value,color,tag,side=0,last=null){
  if(!Number.isFinite(value))return;
  const {L,R,T,y,x}=axes, py=y(value);
  // A one-frame selection on the shorter side gets a short dash at its point.
  const right=last===0&&x(0)===L?L+16:last==null||last===0?R:x(last);
  // Opposite dash phases keep equal A/B means visible on the same ordinate.
  g.save();
  g.strokeStyle=color;g.lineWidth=2.6;g.setLineDash([6,10]);g.lineDashOffset=side*8;
  g.beginPath();g.moveTo(L,py);g.lineTo(right,py);
  g.save();g.lineWidth=4;g.strokeStyle="#090e1a";g.stroke();g.restore();
  g.stroke();
  const left=L+(T===70?0:side*176),top=15+(T===70?side*22:0);
  g.beginPath();g.moveTo(left,top);g.lineTo(left+30,top);g.stroke();
  g.fillStyle=color;g.font="600 12px system-ui";
  const ms=value>0&&value<.001?value.toPrecision(3):value.toFixed(3);
  g.fillText(tag+" "+ms+" ms",left+36,top+4);
  g.restore();
}

function mountCpuCompareMarker(cv,series,colors,openMenu){
  const n=Math.max(...series.map(s=>s.length),0);
  const ceiling=series.reduce((m,s)=>s.reduce((x,p)=>Math.max(x,p.self_ms||0),m),.001);
  const means=series.map(points=>cpuMarkerStats(points).average);
  let axes=null,cursor=null;
  function render(){
    const {ctx,w,h}=setupHiDpiCanvas(cv);
    axes=cpuMarkerAxes(ctx,w,h,n,ceiling,t("选区内帧序号","Frame in selection"),i=>String(i+1));
    const {x,y,T,B}=axes;
    series.forEach((points,i)=>{
      ctx.strokeStyle=colors[i];ctx.fillStyle=colors[i];ctx.lineWidth=2;ctx.beginPath();let prev=false;
      points.forEach((p,j)=>{if(p.self_ms==null){prev=false;return;}if(prev)ctx.lineTo(x(j),y(p.self_ms));else ctx.moveTo(x(j),y(p.self_ms));prev=true;});ctx.stroke();
      points.forEach((p,j)=>{if(p.self_ms!=null&&(points.length<=32||(points[j-1]?.self_ms==null&&points[j+1]?.self_ms==null))){
        ctx.beginPath();ctx.arc(x(j),y(p.self_ms),2.5,0,Math.PI*2);ctx.fill();
      }});
    });
    means.forEach((mean,i)=>cpuMarkerMean(ctx,axes,mean,colors[i],(i?"B ":"A ")+t("平均","Mean"),i,series[i].length-1));
    if(cursor!=null){
      ctx.strokeStyle="#94a3b8";ctx.lineWidth=1;ctx.beginPath();ctx.moveTo(x(cursor),T);ctx.lineTo(x(cursor),B);ctx.stroke();
      series.forEach((s,i)=>{const p=s[cursor];if(p?.self_ms!=null){ctx.fillStyle=colors[i];ctx.beginPath();ctx.arc(x(cursor),y(p.self_ms),4,0,Math.PI*2);ctx.fill();}});
    }
    cv.dataset.xTicks=String(axes.xTicks);cv.dataset.yTicks=String(axes.yTicks);
    cv.dataset.meanSeries=String(means.filter(v=>v!=null).length);
  }
  const index=e=>Math.max(0,Math.min(n-1,Math.round((e.clientX-cv.getBoundingClientRect().left-axes.L)/Math.max(1,axes.R-axes.L)*(n-1))));
  cv.onmousemove=e=>{
    cursor=index(e);render();
    const points=series.map(s=>s[cursor]);const label=points.map((p,i)=>p?`${i?"B":"A"} · #${p.frame_index} · ${cpuCmpNumeric(p.self_ms)} ms`:"").filter(Boolean).join("\n");
    if(label)showTip(e,label);
  };
  cv.onmouseleave=()=>{cursor=null;hideTip();render();};
  cv.oncontextmenu=e=>{e.preventDefault();const j=index(e);openMenu(series.map(s=>s[j]));};
  render();window.__canvasRedraws.push(()=>{if(cv.isConnected)render();});
}

// ============================================================================
// WORKSPACE 2: 🧩 OBJECT MEMORY (.omem) — Unity Take Sample Dual-Pane Paradigm
// ============================================================================

// Object Memory browse, trends, single capture and comparison.
// Object indices identify entries only within one capture; never match them across A/B.
const omNav = {
  filters: {platform:[],tier:[],device:[],time:"all",start:"",end:""},
  excluded: [], baseline:"", trendIds:null, page:0, records:[],
  views: new Map(), origin:null, epoch:0, apiCache:new Map(), inspectorCollapsed:false,
};
const omLenses = () => ({
  category:t("五大分类树","Category tree"), references:t("引用链聚合","Reference rollup"),
  orphans:t("孤儿资产候选","Orphan candidates"), duplicates:t("疑似重复驻留","Possible duplicate residency"),
});
const omFinite = n => typeof n === "number" && Number.isFinite(n);
const omBytes = n => omFinite(n) ? fmtBytes(n) : "—";
const omDelta = n => omFinite(n) ? fmtSignedBytes(n) : "—";
const omInt = n => omFinite(n) ? n.toLocaleString() : "—";
const omSigned = n => omFinite(n) ? (n>0?"+":"") + n.toLocaleString() : "—";
function omApi(path, query) {
  const qs=new URLSearchParams(query || {});
  return apiGet("/api/omem/"+path+(qs.size?"?"+qs:""));
}
function omCached(path, query) {
  const key=path+"?"+new URLSearchParams(query);
  let task=omNav.apiCache.get(key);
  if (!task) {
    task=omApi(path,query).catch(err=>{omNav.apiCache.delete(key);throw err;});
    omNav.apiCache.set(key,task);
    if(omNav.apiCache.size>12) omNav.apiCache.delete(omNav.apiCache.keys().next().value);
  }
  return task;
}
function omUrl() {
  const s=STATE.omem, q=new URLSearchParams();
  if(s.view==="compare"){q.set("left",s.compLeft);q.set("right",s.compRight);}
  if(s.view==="trend" && omNav.trendIds) for(const id of omNav.trendIds) q.append("id",id);
  return "#/omem/"+s.view+(s.view==="analyze"&&s.activeId?"/"+encodeURIComponent(s.activeId):"")+(q.size?"?"+q:"");
}
function omRoute(view, props={}) {
  Object.assign(STATE.omem,props,{view});
  syncHash(true);
  window.scrollTo(0,0);
  return renderApp();
}
function omReturn() { return returnCapture(); }
function omRecords() {
  const matches = new Map(omNav.records.map(r=>[r.artifact_id,r]));
  return STATE.omem.artifacts.map(a=>{
    const r=matches.get(a.artifact_id);
    return r ? {...a,...r} : {...a,device_model:null,tier:null,metrics:[],health:null};
  }).sort((a,b)=>(cpuDateMs(b)||0)-(cpuDateMs(a)||0)||a.artifact_id.localeCompare(b.artifact_id));
}
function omDate(a) {
  const ts=Date.parse(a?.captured_at_utc || "");
  return Number.isFinite(ts)?new Date(ts).toLocaleString():"—";
}
function omRenderArchive(body){
  renderCaptureList(body,{
    nav:omNav,records:omRecords(),module:"omem",detail:"analyze",
    title:t("Object Memory 采集记录","Object Memory captures"),
    headers:[t("追踪总量","Total tracked")],
    cells:a=>`<td>${omBytes(omTotal(a)?.value??a.payload?.total_tracked_bytes)} ${omStamp(omTotal(a))}</td>`,
  });
}
function omTotal(a) {
  return a.metrics?.find(m=>["total","total_tracked","total_tracked_bytes","tracked_total"].includes(m.id));
}
function omStamp(m) {
  if(!m) return "";
  const s=m.status;
  if(s==="pass")return `<span class="cpu-stamp pass">${t("合格","Pass")}</span>`;
  if(s==="fail")return `<span class="cpu-stamp fail">${t("不合格","Over budget")}</span>`;
  if(s==="insufficient_data"||s==="pending")return `<span class="cpu-stamp">${t("数据不足","Insufficient data")}</span>`;
  return `<span class="cpu-stamp">${t("未评估","Not evaluated")}</span>`;
}
const omMetricValue = (m,v) => m?.unit==="score" ? (omFinite(v)?v.toFixed(2):"—") : m?.unit==="count" ? omInt(v) : omBytes(v);
function omRenderTrend(body) {
  const ids=omNav.trendIds?new Set(omNav.trendIds):null;
  const ordered=omRecords().filter(a=>!ids||ids.has(a.artifact_id)).sort(trendCaptureOrder);
  const defs=new Map();
  for(const a of ordered) {
    if(omFinite(a.health?.score)) defs.set("health",{id:"health",label:t("健康分","Health score"),unit:"score"});
    for(const m of a.metrics||[]) if(omFinite(m.budget)||m===omTotal(a)) defs.set(JSON.stringify([m.id,m.unit]),m);
  }
  const get=(a,m)=>m.id==="health"?{value:a.health?.score}:a.metrics?.find(x=>x.id===m.id&&x.unit===m.unit);
  function graph(rows,m) {
    const W=880,H=176,L=90,R=30,T=21,B=30;
    const pts=rows.map(a=>[a,get(a,m)]);
    const readings=pts.map(([,v])=>v?.value);
    const card=(legend,plot)=>trendCard(m.id,m.label,legend,plot,`data-om-chart="${esc(m.id)}"`);
    if(readings.filter(Number.isFinite).length<2)return card(trendSingle(rows,readings,v=>omMetricValue(m,v),"data-om-point"));
    const values=pts.flatMap(([,r])=>[r?.value,r?.budget]).filter(omFinite);
    const top=Math.max(1,...values)*1.13;
    const x=i=>trendX(i,rows.length,L,W-R);
    const y=v=>T+(H-T-B)*(1-v/top);
    const first=pts[0]?.[1]?.budget, guide=trendSameScope(rows)&&omFinite(first)&&pts.every(([,v])=>v?.budget===first)?first:null;
    let svg="";
    for(let i=0;i<=2;i++){
      const val=top*i/2, yy=y(val);
      svg+=`<line class="om-plot-grid" x1="${L}" x2="${W-R}" y1="${yy}" y2="${yy}"/><text x="${L-8}" y="${yy+4}" text-anchor="end">${esc(omMetricValue(m,val))}</text>`;
    }
    if(guide!=null) svg+=`<line class="om-plot-guide" x1="${L}" x2="${W-R}" y1="${y(guide)}" y2="${y(guide)}"><title>${esc(t("预算","Budget")+" "+omMetricValue(m,guide))}</title></line>`;
    pts.forEach(([a,v],i)=>{
      if(!omFinite(v?.value))return;
      const prev=pts[i-1], measured=v.value, xx=x(i), yy=y(measured);
      if(omFinite(prev?.[1]?.value) && (m.id!=="health"||(prev[0].rules_version||prev[0].rule_version)===(a.rules_version||a.rule_version))) svg+=`<line class="om-plot-line" x1="${x(i-1)}" x2="${xx}" y1="${y(prev[1].value)}" y2="${yy}"/>`;
      const fail=omFinite(v.budget)&&measured>v.budget;
      const budget=omFinite(v.budget)?` · ${t("预算","Budget")} ${omMetricValue(m,v.budget)} · ${omDelta(measured-v.budget)}`:"";
      svg+=`<g ${a.blob_available?`data-om-point="${esc(a.artifact_id)}" role="button" tabindex="0"`:""} class="${fail?"om-plot-over":"om-plot-point"}"><title>${esc(trendPoint(a,omMetricValue(m,measured)+budget))}</title>${fail?`<path d="M ${xx} ${yy-7} L ${xx+7} ${yy} L ${xx} ${yy+7} L ${xx-7} ${yy} Z"/>`:`<circle cx="${xx}" cy="${yy}" r="5"/>`}</g>`;
    });
    svg+=trendTicks(rows,x,H-5);
    return card(trendLegend(t("实测","Measured"),guide==null?null:omMetricValue(m,guide)),
      `<div class="om-plot"><svg viewBox="0 0 ${W} ${H}" aria-label="${esc(m.label)}">${svg}</svg></div>`);
  }
  body.innerHTML=`${trendHeader(ordered.length,"omem")}
    ${omNav.summaryError?`<p class="cpu-compare-warning">${t("预算摘要暂不可用","Budget summaries unavailable")}</p>`:""}
    <div class="trend-grid" id="omTrendPlots">${[...defs.values()].map(m=>graph(ordered,m)).join("")||`<p>${t("没有可绘制的预算数据。","No budget data available to plot.")}</p>`}</div>`;
  mountTrendOrder(body.querySelector("#omTrendPlots"),"omem");
  body.querySelectorAll("[data-om-point]").forEach(el=>{
    const open=()=>omRoute("analyze",{activeId:el.dataset.omPoint});
    el.onclick=open;el.onkeydown=e=>{if(["Enter"," "].includes(e.key)){e.preventDefault();open();}};
  });
}

function omHealthValue(r) {return omFinite(r?.health?.score)?r.health.score.toFixed(2)+"/100":"—";}
function omMetricCards(a,b,deep) {
  const keys=new Map();
  for(const m of [...(a?.metrics||[]),...(b?.metrics||[])]) if(!keys.has(m.id))keys.set(m.id,m);
  for(const [id,label,field] of [
    ["total_tracked",t("总追踪内存","Total tracked"),"total_tracked_bytes"],
    ["unity_objects",t("Unity 对象","Unity objects"),"unity_objects_bytes"],
    ["serialized_files",t("SerializedFile 包头","SerializedFile headers"),"serialized_files_bytes"],
    ["native_subsystems",t("原生子系统","Native subsystems"),"native_subsystem_bytes"],
  ]) if(!keys.has(id) && (omFinite(a?.payload?.[field])||omFinite(b?.payload?.[field])))keys.set(id,{id,label,unit:"bytes",field});
  const scoreA=a?.health?.score,scoreB=b?.health?.score;
  const status=r=>r?.health?.status==="insufficient_data"?t("数据不足","Insufficient data"):t("未评估","Not evaluated");
  const cards=[`<div class="kpi" data-om-health><div class="lbl">${t("健康分","Health score")}${b?" / 100":""}</div>${b
    ?`<div class="om-card-matrix"><span>A <b>${omFinite(scoreA)?scoreA.toFixed(2):"—"}</b></span><span>B <b>${omFinite(scoreB)?scoreB.toFixed(2):"—"}</b></span><span>Δ <b>${omFinite(scoreA)&&omFinite(scoreB)?(scoreB>scoreA?"+":"")+(scoreB-scoreA).toFixed(2):"—"}</b></span></div>`
    :`<div class="val">${omHealthValue(a)}</div><div class="sub">${omFinite(scoreA)?omStamp(omTotal(a)):status(a)}</div>`}</div>`];
  for(const m of keys.values()) {
    const ma=a?.metrics?.find(x=>x.id===m.id),mb=b?.metrics?.find(x=>x.id===m.id);
    const av=ma?.value??a?.payload?.[m.field],bv=mb?.value??b?.payload?.[m.field],cd=omFinite(av)&&omFinite(bv)?bv-av:null;
    cards.push(`<div class="kpi"><div class="lbl">${esc(m.label)}</div>${b?`<div class="om-card-matrix"><span>A <b>${omMetricValue(m,av)}</b></span><span>B <b>${omMetricValue(m,bv)}</b></span><span>Δ <b>${m.unit==="count"?omSigned(cd):omDelta(cd)}</b></span></div>`:`<div class="val">${omMetricValue(m,av)}</div><div class="sub">${omStamp(ma)} ${omFinite(ma?.budget)?esc(t("预算","Budget")+" "+omMetricValue(m,ma.budget)):""}</div>`}</div>`);
  }
  if(!b && deep?.deep && deep?.report) {
    const d=deep.deep, rep=deep.report;
    cards.push(`<div class="kpi"><div class="lbl">${t("孤儿资产候选","Orphan candidates")}</div><div class="val">${omBytes(d.orphan_native_assets_bytes)}</div><div class="sub">${omInt(d.orphan_native_assets_count)} ${t("项候选","candidates")}</div></div>
    <div class="kpi"><div class="lbl">${t("疑似重复驻留","Possible duplicate residency")}</div><div class="val">${omInt(rep.duplicate_clusters?.length)}</div><div class="sub">${t("并非已证实可回收字节","Not verified reclaimable bytes")}</div></div>`);
  }
  return `<div class="kpis om-kpis">${cards.join("")}</div>`;
}
function omBudgetDetail(r) {
  const sourceNames={model_override:t("机型专属配置","Model override"),exact_model:t("机型对应档位","Device tier"),manual_model:t("手动机型","Manual model"),soc:t("按 SoC 匹配","Matched by SoC"),manual_soc:t("手动 SoC","Manual SoC"),cpu:t("按 CPU 匹配","Matched by CPU"),manual_cpu:t("手动 CPU","Manual CPU"),manual_tier:t("手动档位","Manual tier"),unclassified:t("未匹配配置","No matching configuration"),conflict:t("匹配冲突","Conflicting matches")};
  return `<details id="omBudgetDetails" class="panel"><summary>${t("预算明细","Budget detail")}</summary>
    <p>${esc([r.platform,cpuFilterLabel("tier",r.tier||cpuUnknown),r.device_model,sourceNames[r.match_source]||r.match_source].filter(Boolean).join(" · "))}</p>
    <div class="scroll-box"><table class="data"><thead><tr><th>${t("指标","Metric")}</th><th>${t("实测","Actual")}</th><th>${t("上限","Limit")}</th><th>Δ</th><th>${t("结果","Status")}</th></tr></thead><tbody>
    ${(r.metrics||[]).map(m=>`<tr><td>${esc(m.label)}</td><td>${omMetricValue(m,m.value)}</td><td>${omMetricValue(m,m.budget)}</td><td>${omFinite(m.value)&&omFinite(m.budget)?omDelta(m.value-m.budget):"—"}</td><td>${omStamp(m)}</td></tr>`).join("")||`<tr><td colspan="5">${t("无已配置的预算","No configured budgets")}</td></tr>`}
    </tbody></table></div></details>`;
}
// Render an ordered projection. Sorting and search never use the viewport as a data limit.
function omWindow(host, columns, rows, opts={}) {
  const rowH=opts.rowHeight||34, over=9;
  if(!opts.tree&&host.pathNav){
    host.pathNav.dispose();delete host.pathNav;delete host.focusKey;
  }
  const cssCols=columns.map(c=>c.fr||"minmax(85px,1fr)").join(" ");
  host.innerHTML=`<div class="om-table" role="table" aria-rowcount="${rows.length+1}" style="--om-cols:${cssCols}">
    <div class="om-table-head om-table-row" role="row">${columns.map(c=>`<div role="columnheader" ${opts.sort?.key===c.key?`aria-sort="${opts.sort.asc?"ascending":"descending"}"`:""}>${c.key?`<button data-om-sort="${esc(c.key)}" type="button">${esc(c.title)}${opts.sort?.key===c.key?(opts.sort.asc?" ↑":" ↓"):""}</button>`:esc(c.title)}</div>`).join("")}</div>
    <div class="om-table-sizer" role="rowgroup" style="height:${Math.max(rows.length,1)*rowH}px">${rows.length?"":`<p class="om-empty">${t("没有符合条件的记录。","No matching rows.")}</p>`}</div></div>`;
  const sizer=host.querySelector(".om-table-sizer");
  function draw(){
    if(!host.isConnected||!rows.length)return;
    const start=Math.max(0,Math.floor(host.scrollTop/rowH)-over),end=Math.min(rows.length,Math.ceil((host.scrollTop+host.clientHeight)/rowH)+over);
    if(draw.last===start+":"+end) return;draw.last=start+":"+end;
    sizer.innerHTML=rows.slice(start,end).map((row,i)=>`<div class="om-table-row om-window-row ${opts.selected?.(row)?"selected-row":""}" role="row" aria-rowindex="${start+i+2}" data-om-row="${start+i}" data-om-entry="${esc(row.key??row.id??row.index??"")}" style="top:${(start+i)*rowH}px;">${columns.map(c=>`<div role="cell">${c.cell(row)}</div>`).join("")}</div>`).join("");
  }
  host.scrollTop=opts.scroll||0;
  host.onscroll=()=>{opts.onScroll?.(host.scrollTop);draw();};
  host.onclick=e=>{
    const sort=e.target.closest("[data-om-sort]");
    if(sort){opts.onSort?.(sort.dataset.omSort);return;}
    const row=e.target.closest("[data-om-row]");
    if(!row)return;
    const item=rows[Number(row.dataset.omRow)];
    if(opts.tree){
      host.focus({preventScroll:true});
      host.focusKey=opts.tree(item).key;
    }
    opts.onClick?.(item,e);
    if(opts.tree&&host.syncFocus)host.syncFocus();

  };
  draw();
  const view={draw:()=>{draw.last=null;draw();}};
  if(opts.tree){
    const nav=host.pathNav??=stackNavigation(host,opts.step||15,rowH);
    const parents=[];
    const paths=rows.map((r,i)=>{
      const item={...opts.tree(r),depth:r.depth,index:i,parent:parents[r.depth-1]};
      parents[r.depth]=item;
      return item;
    });
    const move=(item,toggle)=>{
      host.focusKey=item.key;
      const i=item.index;
      if(i*rowH<host.scrollTop)host.scrollTop=i*rowH;
      if((i+2)*rowH>host.scrollTop+host.clientHeight)host.scrollTop=(i+2)*rowH-host.clientHeight;
      draw();
      const row=sizer.querySelector(`[data-om-row="${i}"]`);
      if(!toggle&&opts.onFocus){opts.onFocus(rows[i]);host.syncFocus();return;}
      if(!toggle&&opts.groupOnly&&item.kids){host.syncFocus();return;}
      row?.querySelector(toggle?'button.om-toggle':'button.om-link')?.click();
    };
    host.syncFocus=()=>{
      const item=paths.find(r=>r.key===host.focusKey)??paths.find(r=>opts.selected?.(rows[r.index]));
      nav.sync(paths,item,move,view);
      if(opts.groupOnly)for(const el of sizer.children)el.classList.toggle('focused-path',Number(el.dataset.omRow)===item?.index);
    };
    host.syncFocus();
  }
  return view;
}
const omName = o => o?.name || t("未命名","Unnamed");
const omRetainerHint = () => t("这份快照的引用图只记录已采到的关系，并非完整持有证明。","The snapshot reports captured references, not proof of ownership or reclaimability.");
function omLeafCols(){
  return [
    {key:"name",title:t("名称","Name"),fr:"minmax(155px,2fr)",cell:o=>`<button class="om-link" title="${esc(omName(o))}">${esc(omName(o))}</button>`},
    {key:"instance_id",title:"Instance ID",cell:o=>esc(o.instance_id??"—")},
    {key:"class_name",title:t("类型","Type"),cell:o=>esc(o.class_name||"—")},
    {key:"bytes",title:"Size",cell:o=>omBytes(o.bytes)},
    {key:"refs",title:t("入引用","In refs"),cell:o=>omInt(o.referenced_by_count)},
  ];
}
function omSortRows(xs,s,value,stable){
  return xs.sort((a,b)=>{
    const va=value(a,s.key),vb=value(b,s.key);
    if((va==null)!==(vb==null))return va==null?1:-1;
    let n=0;
    if(s.key==="instance_id"&&va!=null&&vb!=null&&/^-?\d+$/.test(String(va))&&/^-?\d+$/.test(String(vb))){
      const [ia,ib]=[BigInt(va),BigInt(vb)];n=ia===ib?0:ia<ib?-1:1;
    }else if(typeof va==="number"&&typeof vb==="number")n=va-vb;
    else if(va!=null)n=String(va).localeCompare(String(vb),undefined,{numeric:true});
    return (s.asc?n:-n)||stable(a,b);
  });
}
function omObjectValue(o,k){return k==="refs"?o.referenced_by_count:o[k];}
function omQuery(o,q){
  if(!q)return true;
  if(q.startsWith("id:"))return String(o.instance_id??"")===q.slice(3).trim();
  if(q.startsWith("#"))return String(o.index)===q.slice(1).trim();
  return [o.name,o.class_name,o.instance_id].some(v=>v!=null&&String(v).toLocaleLowerCase().includes(q));
}
function omTreeModel(data,compare){
  const objA=new Map((data.objects_a||data.objects||[]).map(o=>[o.index,o]));
  const objB=new Map((data.objects_b||[]).map(o=>[o.index,o]));
  const list=data.nodes||[];
  const byId=new Map(list.map(n=>[n.id,n])),children=new Map();
  for(const n of list){const k=n.parent_id??null;if(!children.has(k))children.set(k,[]);children.get(k).push(n);}
  const getObjects=(n,side)=>((compare?n[side.toLowerCase()]?.self_objects:n.self_objects)||[]).map(i=>(side==="B"?objB:objA).get(i)).filter(Boolean);
  return {list,byId,children,objA,objB,getObjects};
}
function omTreeRows(model,v,compare){
  const {byId,children}=model, q=v.query.trim().toLocaleLowerCase(),keep=new Set(),matching=new Set();
  function nodeMatch(n){
    if(!q)return true;
    if(n.label.toLocaleLowerCase().includes(q))return true;
    return [...model.getObjects(n,"A"),...model.getObjects(n,"B")].some(o=>omQuery(o,q));
  }
  if(q)for(const n of model.list)if(nodeMatch(n)){
    matching.add(n.id);let x=n;
    while(x&&!keep.has(x.id)){keep.add(x.id);x=byId.get(x.parent_id);}
  }
  const stack=[],out=[];
  const sorted=parent=>omSortRows([...(children.get(parent)||[])],v.sort,(n,k)=>{
    if(k==="label")return n.label;
    if(k==="instance_id"||k==="class_name"||k==="refs"){
      const o=model.getObjects(n,"A")[0];return o?omObjectValue(o,k):null;
    }
    if(k[1]==="."&&k[0]==="a")return n.a?.[k.slice(2)]??null;
    if(k[1]==="."&&k[0]==="b")return n.b?.[k.slice(2)]??null;
    return n[k];
  },(a,b)=>a.id-b.id);
  for(const n of sorted(null).reverse())stack.push([n,0]);
  while(stack.length){
    const [node,depth]=stack.pop();
    if(q&&!keep.has(node.id))continue;
    const kids=children.has(node.id), expanded=kids&&(q||v.expanded.has(node.id));
    out.push({node,depth,kids,expanded,key:node.id,matched:matching.has(node.id)});
    if(expanded)for(const child of sorted(node.id).reverse())stack.push([child,depth+1]);
  }
  return out;
}
function omNodeLabel(n) {
  if(n.kind==="group" && n.label==="No incoming references")return t("无入引用","No incoming references");
  if(n.kind==="group" && n.label==="Cycles without an observed root")return t("未找到根的引用环","Cycles without an observed root");
  return n.label;
}
function omTreeColumns(tab,model,compare){
  const first={key:"label",title:t("名称","Name"),fr:"minmax(205px,2.3fr)",cell:({node,depth,kids,expanded})=>`<span class="om-tree-label" style="padding-left:${depth*15}px">${kids?`<button class="om-toggle" data-om-expand aria-label="${expanded?t("折叠","Collapse"):t("展开","Expand")}" aria-expanded="${!!expanded}">${expanded?"▾":"▸"}</button>`:"<span class=om-toggle> </span>"}<button class="om-link" title="${esc(omNodeLabel(node))}">${esc(omNodeLabel(node))}</button></span>`};
  if(compare) {
    const deltaCount={key:"delta_count",title:t("数量 Δ","Count Δ"),cell:r=>omSigned(r.node.delta_count)};
    const deltaBytes={key:"delta_bytes",title:t("总量 Δ","Total Δ"),cell:r=>omDelta(r.node.delta_bytes)};
    const cols=[first,deltaBytes,deltaCount];
    if(tab==="references")cols.push(
      {key:"delta_self_bytes",title:"Self Δ",cell:r=>omDelta(r.node.delta_self_bytes)},
      {key:"delta_child_bytes",title:"Children Δ",cell:r=>omDelta(r.node.delta_child_bytes)},
    );
    for(const side of ["a","b"]){
      const l=side.toUpperCase();
      cols.push({key:side+".total_bytes",title:l+t(" 总量"," total"),cell:r=>r.node[side]?omBytes(r.node[side].total_bytes):"—"},
        {key:side+".count",title:l+t(" 数量"," count"),cell:r=>r.node[side]?omInt(r.node[side].count):"—"});
      if(tab==="references")cols.push({key:side+".self_bytes",title:l+" Self",cell:r=>omBytes(r.node[side]?.self_bytes)},
        {key:side+".child_bytes",title:l+" Children",cell:r=>omBytes(r.node[side]?.child_bytes)});
    }
    return cols;
  }
  if(tab==="references")return [first,
    {key:"total_bytes",title:"Total",cell:r=>omBytes(r.node.total_bytes)},
    {key:"self_bytes",title:"Self",cell:r=>omBytes(r.node.self_bytes)},
    {key:"child_bytes",title:"Children",cell:r=>omBytes(r.node.child_bytes)},
    {key:"count",title:t("对象数","Objects"),cell:r=>omInt(r.node.count)},
  ];
  const object=n=>n.kind==="object"?model.getObjects(n,"A")[0]:null;
  return [first,
    {key:"instance_id",title:"Instance ID",cell:r=>esc(object(r.node)?.instance_id??"—")},
    {key:"class_name",title:t("类型","Type"),cell:r=>esc(object(r.node)?.class_name||"—")},
    {key:"total_bytes",title:"Size",cell:r=>omBytes(r.node.total_bytes)},
    {key:"count",title:t("对象数","Objects"),cell:r=>omInt(r.node.count)},
    {key:"refs",title:t("入引用","In refs"),cell:r=>omInt(object(r.node)?.referenced_by_count)},
  ];
}
const omNextSort=(s,key)=>({key,asc:s.key===key?!s.asc:["label","name","class_name","instance_id"].includes(key)});
function omTabsState(a,b) {
  const key=b?"compare:"+a.artifact_id+":"+b.artifact_id:"single:"+a.artifact_id;
  if(!omNav.views.has(key)){
    omNav.views.set(key,{tab:"category",lenses:{},budgetOpen:false});
    if(omNav.views.size>40) omNav.views.delete(omNav.views.keys().next().value);
  }
  return omNav.views.get(key);
}
function omLensState(view,tab,compare){
  const table=tab==="category"||tab==="references";
  return view.lenses[tab] ||= {
    query:"",sort:{key:table?(compare?"delta_bytes":"total_bytes"):(tab==="duplicates"?"bytes":"bytes"),asc:false},
    expanded:new Set(),scroll:0,selfScroll:0,selectedNode:null,selfSelected:null,selfSort:{key:"bytes",asc:false},
    side:"A",inspect:null,inspectBack:[],initialized:false,
  };
}
async function omInspect(box,v,records,ref,opts={}){
  if(!box)return;
  if(!ref){v.inspect=null;box.innerHTML=`<p class="om-empty">${t("选择一个具体对象查看详情。","Select an object to inspect it.")}</p>`;return;}
  const same=v.inspect && v.inspect.artifact===ref.artifact && v.inspect.q===ref.q;
  if(!opts.fromBack && !opts.refresh && !same && v.inspect){
    v.inspectBack.push(v.inspect);
    if(v.inspectBack.length>30)v.inspectBack.shift();
  }
  v.inspect=ref;
  const token=(v.inspectEpoch||0)+1;v.inspectEpoch=token;
  if(omNav.inspectorCollapsed && !opts.refresh)return;
  const current=()=>box.isConnected&&v.inspect===ref&&v.inspectEpoch===token;
  box.textContent=t("正在加载对象详情…","Loading object details…");
  try{
    const info=await omApi("inspect",{id:ref.artifact,q:ref.q});
    if(!current())return;
    const n=info.node, parents=info.referenced_by||[], kids=info.references_to||[], chains=info.root_retention_chains||[];
    const btn=(r,detail="")=>`<button class="om-link om-inspect-link" data-om-inspect-index="${r.index}">${esc([r.class_name||r.kind,omName(r)].filter(Boolean).join(" · "))}</button>${detail}`;
    box.innerHTML=`<div class="panel-hdr"><h3 class="panel-title">${esc(omName(n))}</h3><span class="badge b-omem">${omBytes(n.bytes)}</span></div>
    <div class="om-context">${ref.side?esc(ref.side+" · "):""}${esc(records.find(a=>a.artifact_id===ref.artifact)?.original_filename||"")}</div>
    <p>Instance ID: <code>${esc(n.instance_id??"—")}</code> · ${esc(n.class_name||n.kind||"—")}<br>${esc(n.reason||"")}</p>
    ${v.inspectBack.length?`<button data-om-inspect-back class="chip">← ${t("上一个对象","Previous object")}</button>`:""}
    <h4>${t("根引用路径","Root reference paths")} (${chains.length})</h4>
    <div class="scroll-box om-inspect-scroll">${chains.map((chain,i)=>`<div class="om-chain"><small>#${i+1}</small>${chain.map((step,j)=>`<div style="padding-left:${Math.min(72,j*12)}px">${btn(step,` <small>${omBytes(step.bytes)}</small>`)}</div>`).join("")}</div>`).join("")||`<p class="om-empty">${t("无已记录根路径。","No recorded root path.")}</p>`}</div>
    <p class="om-context">${omRetainerHint()}</p>
    <div class="om-inspect-edges">${[[t("被引用","Referenced by"),parents],[t("引用","References to"),kids]].map(([title,edges])=>`<div><h4>${title} (${edges.length})</h4><div class="scroll-box om-inspect-scroll">${edges.map(e=>`<div>${btn(e)}</div>`).join("")||"—"}</div></div>`).join("")}</div>`;
    box.onclick=e=>{
      const back=e.target.closest("[data-om-inspect-back]");
      if(back && v.inspectBack.length)return omInspect(box,v,records,v.inspectBack.pop(),{fromBack:true});
      const link=e.target.closest("[data-om-inspect-index]");
      if(link)return omInspect(box,v,records,{...ref,q:"#"+link.dataset.omInspectIndex});
    };
  }catch(err){if(current())box.textContent=t("无法读取对象：","Could not load object: ")+err.message;}
}
async function omRenderLens(body,view,a,b,deep){
  const tab=view.tab, compare=!!b, v=omLensState(view,tab,compare),main=body.querySelector("#omemLeftBox"),ins=body.querySelector("#omemRightBox");
  const panel=body.querySelector(".om-lens"), lensToken=(panel.omLensToken||0)+1;panel.omLensToken=lensToken;
  const current=()=>panel.isConnected&&panel.omLensToken===lensToken;
  const getRecord=side=>side==="B"&&b?b:a;
  const inspect=(o,side="A",reselect=false)=>{
    if(!o)return omInspect(ins,v,[a,b].filter(Boolean),null);
    v.side=side;
    const ref={artifact:getRecord(side).artifact_id,side:compare?side:"",q:"#"+o.index};
    return omInspect(ins,v,[a,b].filter(Boolean),ref,reselect?{refresh:true}:{});
  };
  const selfWrap=body.querySelector("#omSelfPane"), tabNote=body.querySelector("#omLensNote");
  tabNote.textContent=tab==="references"
    ?t("仅计 Unity 对象，每个对象沿一条代表路径计一次；不含子系统汇总，也不表示可回收量。","Unity objects only, counted once along a representative path. Excludes subsystem totals; not reclaimable bytes.")
    :tab==="orphans"||tab==="duplicates"?omRetainerHint():"";
  selfWrap.hidden=true;main.textContent=t("正在加载…","Loading…");
  let tree, painter;
  try{
    if(tab==="category"||tab==="references"||tab==="orphans"){
      const kind=tab==="orphans"?"category":tab;
      const treeData=await (compare?omCached("tree-diff",{left:a.artifact_id,right:b.artifact_id,kind}):omCached("tree",{id:a.artifact_id,kind}));
      if(!current())return;tree=omTreeModel(treeData,compare);
    }
  }catch(err){if(current())main.textContent=err.message;return;}
  const queryInput=body.querySelector("#omSearch");
  let timer;
  queryInput.value=v.query;
  queryInput.oninput=()=>{
    clearTimeout(timer);
    timer=setTimeout(()=>{if(!current())return;v.query=queryInput.value;v.scroll=0;paint();},100);
  };
  queryInput.onkeydown=e=>{
    if(e.key==="Enter"){clearTimeout(timer);v.query=queryInput.value;v.scroll=0;paint();}
  };
  body.querySelector("#omSearchClear").onclick=()=>{clearTimeout(timer);v.query="";v.scroll=0;queryInput.value="";paint();};
  function self(n,reselect=false) {
    if(!n||!tree){selfWrap.hidden=true;return;}
    const poolA=tree.getObjects(n,"A"),poolB=tree.getObjects(n,"B");
    const show=tab==="references" || compare&&n.kind==="object";
    if(!show){selfWrap.hidden=true;return;}
    selfWrap.hidden=false;
    if(compare&&reselect==="node"){
      if(v.side==="A"&&!poolA.length&&poolB.length)v.side="B";
      else if(v.side==="B"&&!poolB.length&&poolA.length)v.side="A";
    }
    const side=compare?v.side:"A";
    const rows=omSortRows([...(side==="B"?poolB:poolA)],v.selfSort,omObjectValue,(x,y)=>x.index-y.index);
    const first=rows.find(o=>o.index===v.selfSelected)??rows[0];
    if(!first)v.selfSelected=null;
    selfWrap.innerHTML=`<div class="panel-hdr"><h4 class="panel-title">${t("当前节点的 Self 对象","Current node’s Self objects")}</h4>
      ${compare?`<div class="subtabs"><button data-om-side="A" class="${side==="A"?"active":""}">A (${poolA.length})</button><button data-om-side="B" class="${side==="B"?"active":""}">B (${poolB.length})</button></div>`:`<span>${poolA.length}</span>`}</div>
      <div class="om-virtual om-self-virtual"></div>`;
    omWindow(selfWrap.querySelector(".om-virtual"),omLeafCols(),rows,{
      scroll:v.selfScroll,sort:v.selfSort,selected:o=>o.index===v.selfSelected,
      onScroll:n=>{v.selfScroll=n;},
      onSort:key=>{v.selfSort=omNextSort(v.selfSort,key);v.selfScroll=0;self(n,false);},
      onClick:o=>{v.selfSelected=o.index;self(n,false);inspect(o,side);},
    });
    selfWrap.querySelectorAll("[data-om-side]").forEach(el=>el.onclick=()=>{v.side=el.dataset.omSide;v.selfSelected=null;v.selfScroll=0;self(n,true);});
    if(reselect){v.selfSelected=first?.index??null;inspect(first,side);if(first)self(n,false);}
  }
  function paint(){
    if(!current())return;
    if(tree && tab!=="orphans"){
      if(!v.initialized){
        for(const n of tree.children.get(null)||[]) if(n.kind==="root")v.expanded.add(n.id);
        v.initialized=true;
      }
      const rows=omTreeRows(tree,v,compare),cols=omTreeColumns(tab,tree,compare);
      painter=omWindow(main,cols,rows,{
        tree:r=>({key:r.node.id,name:omNodeLabel(r.node),open:!!r.expanded,kids:r.kids}),
        sort:v.sort,scroll:v.scroll,selected:r=>r.node.id===v.selectedNode,
        onScroll:n=>{v.scroll=n;},
        onSort:key=>{v.sort=omNextSort(v.sort,key);v.scroll=0;paint();},
        onClick:({node,kids},e)=>{
          if(e.target.closest("[data-om-expand]")){
            if(kids&&!v.query.trim()){if(v.expanded.has(node.id))v.expanded.delete(node.id);else v.expanded.add(node.id);paint();}
            return;
          }
          v.selectedNode=node.id;v.selfSelected=null;v.selfScroll=0;
          if(tab==="category"&&!compare){if(node.kind==="object")inspect(tree.getObjects(node,"A")[0]);else inspect(null);}
          else if(tab==="category"&&node.kind!=="object")inspect(null);
          self(node,"node");painter?.draw();
        },
      });
    }else if(tab==="orphans"){
      const q=v.query.trim().toLocaleLowerCase();
      const os=omSortRows([...tree.objA.values()].filter(o=>o.orphan_candidate&&omQuery(o,q)),v.sort,omObjectValue,(x,y)=>x.index-y.index);
      painter=omWindow(main,omLeafCols(),os,{sort:v.sort,scroll:v.scroll,selected:o=>o.index===v.selectedNode,onScroll:n=>{v.scroll=n;},
        onSort:key=>{v.sort=omNextSort(v.sort,key);v.scroll=0;paint();},onClick:o=>{v.selectedNode=o.index;inspect(o);painter?.draw();}});
    }else{
      const q=v.query.trim().toLocaleLowerCase();
      const groups=(deep?.report?.duplicate_clusters||[]).map((d,idx)=>({...d,key:idx,bytes:d.each_bytes}));
      const ds=omSortRows(groups.filter(d=>!q||[d.name,d.class_name].some(x=>String(x).toLocaleLowerCase().includes(q))),v.sort,(d,k)=>d[k],(x,y)=>x.key-y.key);
      const cols=[
        {key:"name",title:t("名称","Name"),fr:"minmax(160px,2fr)",cell:o=>`<button class="om-link">${esc(omName(o))}</button>`},
        {key:"class_name",title:t("类型","Type"),cell:o=>esc(o.class_name)},
        {key:"copies",title:t("候选副本","Candidate copies"),cell:o=>omInt(o.copies)},
        {key:"bytes",title:t("样本单份大小","Sample size"),cell:o=>omBytes(o.each_bytes)},
      ];
      painter=omWindow(main,cols,ds,{sort:v.sort,scroll:v.scroll,selected:d=>d.key===v.selectedNode,onScroll:n=>{v.scroll=n;},
        onSort:key=>{v.sort=omNextSort(v.sort,key);v.scroll=0;paint();},
        onClick:d=>{v.selectedNode=d.key;showDuplicates(d);painter?.draw();}});
    }
  }
  function showDuplicates(d,activate=true){
    const ids=(d.instance_ids||[]).map(String);
    if(!ids.length){inspect(null);return;}
    selfWrap.hidden=false;
    selfWrap.innerHTML=`<div class="panel-hdr"><h4>${t("同组候选对象","Candidate objects in this group")}</h4></div><div class="chip-row">${ids.map(x=>`<button class="chip" data-om-dup-id="${esc(x)}">Instance ID ${esc(x)}</button>`).join("")}</div>`;
    const open=id=>omInspect(ins,v,[a],{artifact:a.artifact_id,q:"id:"+id});
    selfWrap.querySelectorAll("[data-om-dup-id]").forEach(el=>el.onclick=()=>open(el.dataset.omDupId));
    if(activate)open(ids[0]);
  }
  paint();
  if(tree&&v.selectedNode!=null)self(tree.byId.get(v.selectedNode),false);
  if(tab==="duplicates"&&v.selectedNode!=null&&deep?.report?.duplicate_clusters?.[v.selectedNode])
    showDuplicates(deep.report.duplicate_clusters[v.selectedNode],false);
  omInspect(ins,v,[a,b].filter(Boolean),v.inspect,{refresh:true});
}
async function renderOmemWorkspace(app) {
  const os=STATE.omem, epoch=++omNav.epoch;
  const type=["archive","trend","analyze","compare"].includes(os.view)?os.view:"archive";
  if(type!==os.view)os.view=type;
  const title={archive:t("采集记录","Captures"),trend:t("趋势","Trends"),analyze:t("单份采集详情","Capture detail"),compare:t("对比详情","Compare captures")};
  app.innerHTML=`${type==="archive"||type==="trend"?"":`<div class="ws-bar om-route"><button class="btn" id="omReturn">← ${t("返回","Back")}</button><strong>${title[type]}</strong></div>`}<div id="omemBody"></div>`;
  const body=app.querySelector("#omemBody"); if(type!=="archive"&&type!=="trend")app.querySelector("#omReturn").onclick=()=>omReturn();
  if(!os.artifacts.length&&type!=="trend"){body.innerHTML=renderEmptyFormatHero("omem");return;}
  try {const listing=await omApi("workbench");if(epoch!==omNav.epoch||!body.isConnected)return;omNav.records=listing.records||[];omNav.summaryError="";}
  catch(err){if(epoch!==omNav.epoch||!body.isConnected)return;omNav.records=[];omNav.summaryError=err.message;}
  if(type==="archive"){omRenderArchive(body);return;}
  if(type==="trend"){omRenderTrend(body);return;}
  const records=omRecords(), compare=type==="compare";
  const find=id=>records.find(a=>a.artifact_id===id);
  const foundA=find(compare?os.compLeft:os.activeId),foundB=compare?find(os.compRight):null;
  if(!foundA?.blob_available||compare&&!foundB?.blob_available){
    body.textContent=t("原始快照不可用。请返回采集列表选择可用记录。","The original snapshot is unavailable. Return to the capture list to select an available record.");return;
  }
  const budget=r=>omApi("budget",{id:r.artifact_id}).then(x=>({...r,...(x.record||x)})).catch(()=>r);
  const [a,b,deep]=await Promise.all([budget(foundA),foundB?budget(foundB):null,compare?null:omCached("deep",{id:foundA.artifact_id}).catch(()=>null)]);
  if(epoch!==omNav.epoch||!body.isConnected)return;
  const view=omTabsState(a,b),lensLabels=omLenses();
  const tabs=compare?["category","references"]:["category","orphans","duplicates","references"];
  body.innerHTML=`<div class="panel om-capture-head"><div class="panel-hdr"><h2 class="panel-title">${esc(b?a.original_filename+"  ⇄  "+b.original_filename:a.original_filename)}</h2>
    ${b?`<div class="chip-row"><button class="chip" id="omOpenA">${t("打开 A","Open A")}</button><button class="chip" id="omOpenB">${t("打开 B","Open B")}</button></div>`:""}</div>
    <p>${[a,b].filter(Boolean).map((r,i)=>esc((b?(i?"B · ":"A · "):"")+[r.device_model,r.scene,r.app_version,omDate(r)].filter(Boolean).join(" · "))).join(" / ")}</p></div>
    ${omMetricCards(a,b,deep)}
    ${b?"":omBudgetDetail(a)}
    <div class="om-split ${omNav.inspectorCollapsed?"is-collapsed":""}">
      <section class="panel om-lens">
        <div class="panel-hdr"><div class="subtabs" id="omemLensTabs">${tabs.map(tab=>`<button data-om-tab="${tab}" class="${view.tab===tab?"active":""}">${lensLabels[tab]}</button>`).join("")}</div>
        <div class="chip-row"><input id="omSearch" placeholder="${t("搜索名称、类型或 Instance ID","Search name, type or Instance ID")}" aria-label="${t("搜索对象","Search objects")}"><button id="omSearchClear" class="chip">${t("清除","Clear")}</button></div></div>
        <p id="omLensNote" class="om-context"></p>
        <div class="om-virtual" id="omemLeftBox" tabindex="0"></div>
        <section id="omSelfPane" hidden></section>
      </section>
      <aside class="panel om-inspector"><div class="panel-hdr"><h3 class="panel-title">${t("对象详情","Object Inspector")}</h3>
      <button class="chip" id="omInspectorToggle" aria-expanded="${!omNav.inspectorCollapsed}" aria-controls="omemRightBox" title="${t("展开或收起对象详情","Toggle object inspection")}">${omNav.inspectorCollapsed?"←":"→"}</button></div>
        <div id="omemRightBox" ${omNav.inspectorCollapsed?"hidden":""}></div>
      </aside>
    </div>`;
  const split=body.querySelector(".om-split"), inspector=body.querySelector("#omemRightBox");
  body.querySelector("#omInspectorToggle").onclick=e=>{
    omNav.inspectorCollapsed=!omNav.inspectorCollapsed;
    split.classList.toggle("is-collapsed",omNav.inspectorCollapsed);
    inspector.hidden=omNav.inspectorCollapsed;e.target.textContent=omNav.inspectorCollapsed?"←":"→";
    e.target.setAttribute("aria-expanded",String(!omNav.inspectorCollapsed));
    if(!omNav.inspectorCollapsed) {
      const v=omLensState(view,view.tab,compare);
      omInspect(inspector,v,[a,b].filter(Boolean),v.inspect,{refresh:true});
    }
  };
  body.querySelectorAll("[data-om-tab]").forEach(el=>el.onclick=()=>{
    view.tab=el.dataset.omTab;
    for(const x of body.querySelectorAll("[data-om-tab]"))x.classList.toggle("active",x===el);
    inspector.textContent="";
    omRenderLens(body,view,a,b,deep);
  });
  if(compare){
    body.querySelector("#omOpenA").onclick=()=>omRoute("analyze",{activeId:a.artifact_id});
    body.querySelector("#omOpenB").onclick=()=>omRoute("analyze",{activeId:b.artifact_id});
  }else{
    const details=body.querySelector("#omBudgetDetails");
    details.open=view.budgetOpen;details.ontoggle=()=>{view.budgetOpen=details.open;};
  }
  await omRenderLens(body,view,a,b,deep);
}

// ============================================================================
// WORKSPACE 3: 🔬 MEMORY SNAPSHOT (.snap) — Full VM, Dominator, OQL & Heap Audit
// ============================================================================

async function renderSnapWorkspace(app) {
  const ss = STATE.snap;
  const arts = ss.artifacts;
  const activeArt = arts.find(a => a.artifact_id === ss.activeId);
  const inSingleLens = ["summary", "query", "waste_memmap"].includes(ss.view);

  app.innerHTML=`${inSingleLens?`<div class="ws-bar cpu-route-header">${archiveBack()}<strong>${t("单份采集详情","Capture detail")}</strong></div>`:""}<div id="snapBody"></div>`;

  const body = document.getElementById("snapBody");
  if(ss.view==="trend"){
    const chosen=arts.filter(a=>!ss.trendIds?.length||ss.trendIds.includes(a.artifact_id));
    body.innerHTML=`${trendHeader(chosen.length)}<div id="snapTrends"></div>`;
    return mountSnapTrends(body,chosen);
  }
  if (!arts.length && ss.view!=="archive") {
    body.innerHTML = archiveBack()+renderEmptyFormatHero("snap");
    return;
  }

  if (inSingleLens) {
    if (!activeArt || !activeArt.blob_available) {
      body.innerHTML = `<div class="panel">${t("该 .snap 原始包已被清理，请在快照库查看历史摘要或抓取新 .snap。", "Snapshot blob pruned; capture or import a new .snap.")}</div>`;
      return;
    }
    await renderSnapSummaryAndTreemap(body,activeArt.artifact_id);
  } else if (ss.view === "compare") {
    if(![ss.compLeft,ss.compRight].every(id=>arts.some(a=>a.artifact_id===id&&a.blob_available))){
      body.innerHTML=archiveBack()+" 对比记录不可用";return;
    }
    const pair=JSON.stringify([ss.compLeft,ss.compRight]);
    if(ss.diffPair!==pair){ss.diffPair=pair;ss.diffTab="refs";}
    if(ss.compareSub==="leak3")body.innerHTML=archiveBack()+'<div id="leakBody"></div>';
    await renderMemoryFormatCompareView(body.querySelector("#leakBody")||body, "snap");
  } else {
    await renderSnapArchiveAndGateView(body);
  }
}

function snapRefLabels(){return {
    handles:"GCHandle", managedRoots:t("托管根","Managed roots"), statics:t("静态入口","Static roots"),
    nativeRoots:t("原生根标记","Native root flags"), noIncoming:t("无入引用的 Unity 对象","Unity objects without incoming references"),
    unresolved:t("未解析入口的托管对象","Managed objects without resolved roots"),
    unrooted:t("无已知根的环及下游","Unrooted cycles and descendants"), cycle:t("引用环","Cycle")
  };
}

// Keep each analysis mounted so its selection, expansion and scroll survive tab changes.
function snapAnalysisTabs(split,inspector,artId){
  const root=split.parentElement;
  const lens=split.querySelector(".om-lens");
  const ledger=root.querySelector("[data-snap-ledger]");
  const diff=!artId;
  const entries=[
    ["dom",t("二维支配图","Dominator map"),lens.querySelector("canvas").closest(".panel")],
    ["refs",t("引用链聚合","Reference rollup"),lens.querySelector("#snapReferences,#snapRefDiff")],
    ["native",t("Native 分配","Native allocations"),lens.querySelector("#snapAllocations,#snapAllocDiff").closest(".panel")]
  ];
  if(!diff){
    for(const [key,label,load] of [
      ["query","OQL",renderSnapOqlAndNodeInspector],
      ["waste_memmap",t("虚拟内存段","VM map"),renderSnapWasteAndMemmap]
    ]){
      const panel=document.createElement("section");
      split.after(panel);
      entries.push([key,label,panel,load]);
    }
  }
  if(ledger)entries.push(["ledger",t("内存账本","Memory ledger"),ledger]);
  const bar=document.createElement("div");
  bar.className="snap-tools";
  const tabs=document.createElement("div");
  tabs.className="snap-analysis-tabs";
  tabs.setAttribute("role","tablist");
  tabs.setAttribute("aria-label",t("快照分析","Snapshot analysis"));
  bar.append(tabs);
  (ledger||split).before(bar);
  if(diff){
    const filter=document.createElement("label");
    filter.innerHTML=`<input type="checkbox" ${STATE.snap.compShowUnchanged?"checked":""}> ${t("显示未变化项","Show unchanged")}`;
    filter.firstChild.onchange=e=>{
      STATE.snap.compShowUnchanged=e.target.checked;
      renderApp();
    };
    bar.append(filter);
  }
  function activate(key,refresh=false){
    const entry=entries.find(row=>row[0]===key)||entries[1];
    const [active,,panel,load]=entry;
    if(diff)STATE.snap.diffTab=active;
    split.hidden=!lens.contains(panel);
    entries.forEach(([, ,p],i)=>{
      const visible=p===panel;
      p.hidden=!visible;
      tabs.children[i].setAttribute("aria-selected",String(visible));
      tabs.children[i].tabIndex=visible?0:-1;
    });
    if(active==="dom")split.redraw?.();
    panel.querySelectorAll(".om-virtual").forEach(el=>el.onscroll?.());
    if(panel.restoreSelection)panel.restoreSelection();
    else inspector.show(null);
    if(load&&(refresh||!panel.firstChild)){
      const host=document.createElement("div");
      host.textContent=t("加载中…","Loading…");
      panel.replaceChildren(host);
      load(host,artId).catch(err=>{host.textContent=err.message;});
    }else if(active==="waste_memmap"&&panel.querySelector("canvas"))renderSnapMemmapSection();
  }
  entries.forEach(([key,label,p],i)=>{
    p.id||="snapAnalysis-"+key;
    const b=document.createElement("button");
    b.id=p.id+"Tab";
    b.type="button";
    b.textContent=label;
    b.setAttribute("role","tab");
    b.setAttribute("aria-controls",p.id);
    p.setAttribute("role","tabpanel");
    p.setAttribute("aria-labelledby",b.id);
    b.onclick=()=>activate(key);
    b.onkeydown=e=>{
      const n=entries.length,next={ArrowLeft:(i+n-1)%n,ArrowRight:(i+1)%n,Home:0,End:n-1}[e.key];
      if(next==null)return;
      e.preventDefault();tabs.children[next].focus();activate(entries[next][0]);
    };
    tabs.append(b);
  });
  if(!diff){
    root.openAnalysis=key=>{
      activate(key,true);
      bar.scrollIntoView({block:"nearest"});
    };
    const initial=STATE.snap.view;
    if(initial!=="summary"){STATE.snap.view="summary";syncHash();}
    activate(initial);
  }else activate(STATE.snap.diffTab);
  return (panel,restore)=>{
    panel.restoreSelection=restore;
    if(!panel.hidden)restore();
  };
}

function snapOpenAnalysis(key){
  const body=document.getElementById("snapBody");
  if(body?.openAnalysis)body.openAnalysis(key);
  else switchModuleView(key);
}

function snapInspector(split, artId) {
  const box=split.querySelector("#snapObjectDetail");
  const toggle=split.querySelector("#snapInspectorToggle");
  let index=new Map(),side="",record=null;
  let current=null, version=0, ready=false;
  const link=(id,label)=>index.has(id)?
    `<button class="snap-peer" data-peer="${id}">#${id} ${esc(label)}</button>`:esc(label);
  function part(d){
    const nat=d.native_details, m=d.managed_details;
    const peers=(list,label)=>list?.length?`<details><summary>${label} (${list.length})</summary>
      ${list.map(p=>`<div><code>${esc(p.edge)}</code> ${link(p.node_id,p.display)}</div>`).join("")}</details>`:"";
    const chain=d.backtrace?.shortest_path_from_root||[];
    return `<section>
      <strong>${nat?"Native":"C#"} #${d.node_id} · ${fmtBytes(d.shallow_bytes)}</strong>
      <p>${esc(d.display)}</p>
      ${nat?`<div>Instance ID ${esc(String(nat.instance_id))} · ${esc(nat.address_hex)}</div>`:""}
      ${m?.assembly?`<div>${esc(m.assembly)}</div>`:""}
      ${peers(d.incoming_peers,t("直接入引用","Incoming"))}
      ${peers(d.outgoing_peers,t("直接出引用","Outgoing"))}
      ${chain.length?`<details><summary>${t("原始图最短链（含根与包装关联）","Raw shortest path incl. root and shell links")}</summary>
      ${chain.map(st=>`<div>${link(st.node_id,st.node_name)} <code>${esc(st.edge_to_next||"")}</code></div>`).join("")}</details>`:""}
      ${m?.fields?.length?`<details><summary>${t("字段","Fields")} (${m.fields.length})</summary>${m.fields.map(f=>`<div>${esc(f.name)} · ${esc(String(f.value))}</div>`).join("")}</details>`:""}
    </section>`;
  }
  async function show(id){
    current=id;
    record=null;
    const token=++version;
    if(box.hidden)return;
    const o=index.get(id);
    box.textContent=id==null?t("选择支配图对象或 Self 实例","Select a treemap object or Self instance"):t("加载中…","Loading…");
    if(!o){
      if(ready&&id!=null)box.textContent=t("该节点不是具体对象","No object for this node");
      return;
    }
    try{
      const parts=await Promise.all([o,...o.shells].map(m=>apiGet(`/api/snap/node?id=${encodeURIComponent(artId)}&target=%23${m.id}`)));
      if(version!==token||!box.isConnected)return;
      box.innerHTML=`<div class="snap-size">${side?side+" · ":""}Size · ${fmtBytes(o.bytes)} <small>(${omInt(o.bytes)} B)</small></div>${parts.map(part).join("")}`;
      box.scrollTop=0;
    }catch(err){if(version===token)box.textContent=err.message;}
  }
  box.onclick=e=>{const b=e.target.closest("[data-peer]");if(b)show(Number(b.dataset.peer));};
  function allocation(label,o){
    ++version;
    current=null;record={label,o};
    if(box.hidden)return;
    box.innerHTML=`<strong>${label} · Native #${o.id}</strong>
      <p>${esc(o.address)} · ${fmtBytes(o.bytes)} (${omInt(o.bytes)} B)</p>
      ${[o.root,o.region,o.site?"Site ID "+o.site:"",...(o.stack||[])].filter(Boolean).map(v=>`<div>${esc(v)}</div>`).join("")}`;
  }
  function resize(){
    const closed=!!STATE.snap.inspectorCollapsed;
    split.classList.toggle("is-collapsed",closed);
    box.hidden=closed;
    toggle.textContent=closed?"‹":"›";
    toggle.title=closed?t("展开对象详情","Open inspector"):t("收起对象详情","Collapse inspector");
    toggle.setAttribute("aria-label",toggle.title);
    toggle.setAttribute("aria-expanded",String(!closed));
  }
  resize();
  toggle.onclick=()=>{
    STATE.snap.inspectorCollapsed=!box.hidden;
    resize();
    split.redraw?.();
    if(!box.hidden){if(record)allocation(record.label,record.o);else show(current);}
  };
  show(null);
  return {show,record:allocation,fromSide(artifact,label,map,id){
    artId=artifact;side=label;index=map;ready=true;show(id);
  },bind(rows){
    for(const n of rows)for(const o of n.objects){
      index.set(o.id,o);
      for(const m of o.shells)index.set(m.id,o);
    }
    ready=true;
    if(current!=null)show(current);
  }};
}

async function mountSnapReferences(panel, artId, inspector) {
  const tree = panel.querySelector("#snapRefTree");
  const self = panel.querySelector("#snapRefSelf");
  const title = panel.querySelector("#snapRefTitle");
  const labels=snapRefLabels();
  let nodes;
  try {
    nodes = await apiGet(`/api/snap/references?id=${encodeURIComponent(artId)}`);
  } catch (err) {
    tree.textContent = err.message;
    return;
  }
  if (!panel.isConnected) return;
  inspector.bind(nodes);
  for (const [id,n] of nodes.entries()) {
    n.id=id;
    n.label=labels[n.kind] ? (labels[n.kind]+" "+n.label).trim() : (n.kind==="managed"?"C# ":"")+n.label;
    n.children=[];
    n.childBytes=n.total-n.self_bytes;
    n.selfCount=n.objects.length;
    if (n.parent!=null && n.count) nodes[n.parent].children.push(n);
  }
  // Use stable aggregate IDs, never visual row offsets, for selection.
  const state = STATE.snap;
  if (state.refView?.artId!==artId) {
    state.refView={artId,open:new Set([0]),selected:0,scroll:0,
      sort:{key:"total",asc:false}, objectSort:{key:"bytes",asc:false}};
  }
  const v=state.refView;
  if (!nodes[v.selected]) v.selected=0;
  const sort=(rows,s)=>omSortRows(rows,s,(r,k)=>r[k],(a,b)=>a.id-b.id);
  const toggle=(s,k)=>({key:k,asc:s.key===k?!s.asc:k==="label"||k==="name"});
  const bytes=k=>n=>`<span title="${n[k].toLocaleString()} B">${fmtBytes(n[k])}</span>`;
  const columns=[
    {key:"label",title:t("代表引用链","Representative path"),fr:"minmax(210px,2fr)",cell:n=>{
      const open=v.open.has(n.id);
      return `<span class="om-tree-label" style="padding-left:${n.depth*15}px">
        ${n.children.length?`<button class="om-toggle" aria-expanded="${open}" aria-label="${open?t("折叠","Collapse"):t("展开","Expand")} ${esc(n.label)}">${open?"▾":"▸"}</button>`:'<span class="om-toggle"></span>'}
        <button class="om-link" title="${esc(n.label)}">${esc(n.label)}</button></span>`;
    }},
    {key:"self_bytes",title:"Self",cell:bytes("self_bytes")},
    {key:"childBytes",title:"Children",cell:bytes("childBytes")},
    {key:"total",title:"Total",cell:bytes("total")},
    {key:"selfCount",title:t("自身对象","Self count"),fr:"76px",cell:n=>omInt(n.selfCount)},
    {key:"count",title:t("总对象","Count"),fr:"76px",cell:n=>omInt(n.count)}
  ];
  const search=panel.querySelector("#snapRefSearch");
  search.value=v.search||"";
  let matches=null;
  function filterPaths(){
    const q=search.value.trim().toLowerCase();
    matches=q?new Set([0]):null;
    if(!q)return;
    for (let i=nodes.length-1;i>0;i--){
      const n=nodes[i];
      if(!n.count)continue;
      if(n.label.toLowerCase().includes(q)||n.objects.some(o=>objectMatches(o,q)))matches.add(i);
      if(matches.has(i))matches.add(n.parent);
    }
  }
  function objectMatches(o,q){
    return q.startsWith("#")?("#"+o.id===q || o.shells.some(m=>"#"+m.id===q)):o.name.toLowerCase().includes(q);
  }
  function drawSelf(){
    const n=nodes[v.selected];
    const q=search.value.trim().toLowerCase();
    const objects=q && !n.label.toLowerCase().includes(q)?n.objects.filter(o=>objectMatches(o,q)):n.objects;
    title.textContent=`Self · ${n.label}  (${objects.length===n.selfCount?"":objects.length+" / "}${omInt(n.selfCount)})`;
    if (!objects.length) {
      inspector.show(null);v.object=null;
      self.hidden=true;
      title.textContent+=" · "+t("选择有自身对象的行查看实例","Select a row with Self objects");
      return;
    }
    self.hidden=false;
    for (const o of n.objects) o.managed=o.native==null?o.bytes:o.shells.length?o.bytes-o.native:null;
    sort(objects,v.objectSort);
    const active=objects.find(o=>o.id===v.object)||objects[0];
    v.object=active.id;
    inspector.show(active.id);
    const painter=omWindow(self,[
      {key:"id",title:"Node",fr:"72px",cell:o=>"#"+o.id},
      {key:"name",title:t("对象 · 点击查看详情","Object · inspect"),fr:"minmax(155px,4fr)",cell:o=>`<button class="om-link" title="${esc(o.name)}">${esc(o.name)} ↗</button>`},
      {key:"native",title:"Native",fr:"94px",cell:o=>o.native==null?"—":bytes("native")(o)},
      {key:"managed",title:"C# / Shell",fr:"122px",cell:o=>o.shells.length?
        `<button class="om-link"  title="${o.managed.toLocaleString()} B">${o.shells.length===1?"#"+o.shells[0].id:"×"+o.shells.length} · ${fmtBytes(o.managed)} ↗</button>`:
        o.native==null?bytes("bytes")(o):"—"},
      {key:"bytes",title:"Size",fr:"94px",cell:bytes("bytes")}
    ],objects,{selected:o=>o.id===v.object,
      sort:v.objectSort,onSort:k=>{v.objectSort=toggle(v.objectSort,k);drawSelf();},
      onClick:o=>{v.object=o.id;inspector.show(o.id);painter.draw();}
    });
  }
  function drawTree(){
    const stack=[nodes[0]], visible=[];
    while(stack.length){
      const n=stack.pop();
      n.depth=n.parent==null?0:nodes[n.parent].depth+1;
      visible.push(n);
      if(v.open.has(n.id)){
        const kids=sort(matches?n.children.filter(k=>matches.has(k.id)):n.children,v.sort);
        for(let i=kids.length-1;i>=0;i--)stack.push(kids[i]);
      }
    }
    omWindow(tree,columns,visible,{
      tree:n=>({key:n.id,name:n.label,open:v.open.has(n.id),kids:!!n.children.length}),
      sort:v.sort,selected:n=>n.id===v.selected,scroll:v.scroll,onScroll:y=>{v.scroll=y;},
      onSort:k=>{v.sort=toggle(v.sort,k);drawTree();},
      onClick:(n,e)=>{
        v.scroll=tree.scrollTop;
        if(e.target.closest("button.om-toggle")){
          if(v.open.has(n.id))v.open.delete(n.id);else v.open.add(n.id);
        }else{v.selected=n.id;v.object=null;drawSelf();}
        drawTree();
      }
    });
  }
  search.oninput=()=>{
    v.search=search.value;filterPaths();
    v.open=matches?new Set(matches):new Set([0]);
    v.selected=0;v.scroll=0;drawTree();drawSelf();
  };
  panel.querySelector("#snapRefReset").onclick=()=>{search.value="";search.oninput();};
  filterPaths();
  drawTree();
  drawSelf();
}

async function mountSnapAllocations(panel, artId) {
  let data;
  try {
    data=await apiGet(`/api/snap/allocations?id=${encodeURIComponent(artId)}`);
  } catch (err) {
    panel.textContent=err.message;
    return;
  }
  if (!panel.isConnected) return;
  const basis={
    roots:"NativeRootReferences · AccumulatedSize",
    allocators:"NativeAllocatorInfo · UsedSize",
    regions:"NativeMemoryRegions · AddressSize",
    missing:t("无可用汇总","No summary available")
  };
  const source={
    root:t("子系统","Subsystem"),label:t("内存标签","Memory label"),
    region:t("内存区域","Region"),unknown:t("未解析分类","Unresolved")
  };
  const size=r=>`<span title="${r.bytes.toLocaleString()} B">${fmtBytes(r.bytes)}</span>`;
  const box=document.createElement("div");
  const note=document.createElement("p");
  note.style.cssText="color:var(--muted);font-size:12px";
  panel.replaceChildren(note,box);
  if(data.mode!=="records"){
    note.textContent=(data.incomplete?t("逐笔字段不完整","Incomplete allocation columns"):t("未采集逐笔分配","Individual allocations unavailable"))+" · "+basis[data.mode];
    if(!data.groups.length)return;
    box.className="om-virtual";
    omWindow(box,[{title:basis[data.mode],fr:"minmax(240px,3fr)",cell:r=>esc(r.name)},
      {title:t("大小","Size"),cell:size}],data.groups,{sort:{key:null}});
    return;
  }
  note.textContent=`${omInt(data.count)} ${t("笔 · 按 NativeAllocations.Size 统计，不含额外开销与填充。与对象视图有重叠，请勿相加。","records · NativeAllocations.Size excludes overhead and padding. Do not add to object totals.")}`;
  box.className="scroll-box";
  box.style.maxHeight="480px";
  for(const g of data.groups){
    const details=document.createElement("details");
    details.style.cssText="border-bottom:1px solid var(--border);padding:8px 10px";
    details.innerHTML=`<summary style="cursor:pointer"><strong>${esc(g.name||source.unknown)}</strong>
      <span style="color:var(--muted)">${g.name?source[g.source]:""}</span>
      <span style="float:right;font-variant-numeric:tabular-nums">${omInt(g.records.length)} ${t("笔","records")} · ${size(g)}</span></summary>`;
    const host=document.createElement("div");
    host.className="om-virtual";
    host.style.height=Math.min(308,36+34*g.records.length)+"px";
    details.append(host);
    details.ontoggle=()=>{
      if(!details.open){host.replaceChildren();return;}
      const cols=[
        {title:t("地址","Address"),fr:"150px",cell:r=>esc(r.address)},
        {title:"Size",fr:"115px",cell:size},
        {title:"Root",fr:"minmax(180px,2fr)",cell:r=>`<span title="${esc(r.root||"")}">${esc(r.root||"—")}</span>`},
        {title:t("内存区域","Region"),fr:"minmax(160px,2fr)",cell:r=>esc(r.region||"—")}
      ];
      if(g.records.some(r=>r.site))cols.push({title:"Site ID",cell:r=>esc(r.site||"—")});
      if(g.records.some(r=>r.site&&data.stacks[r.site]))cols.push({title:t("调用栈","Stack"),cell:r=>data.stacks[r.site]?
        `<button class="om-link" title="${esc(data.stacks[r.site].join("\n"))}">${esc(data.stacks[r.site][0])}</button>`:"—"});
      omWindow(host,cols,g.records,{sort:{key:null},onClick:r=>{
        const stack=data.stacks[r.site];
        if(stack)window.alert(stack.join("\n"));
      }});
    };
    box.append(details);
  }
}

async function mountSnapBudget(container, artId){
  const score=container.querySelector("#snapHealth"), box=container.querySelector("#snapBudget");
  const none=t("未评估","Not evaluated");
  let b;
  try{b=await apiGet(`/api/snap/budget?id=${encodeURIComponent(artId)}`);}
  catch(e){box.textContent=t("无法读取 snap-budget.json，未评估","Cannot read snap-budget.json, not evaluated");return;}
  if(!box.isConnected)return;
  const reasons={
    unconfigured:t("未配置预算","No budget"),unmatched:t("未匹配机型或档位","No matching device or tier"),
    no_rule:t("评分规则不完整","Incomplete score rule"),incomplete:t("指标缺测或上限无效","Missing measurement or invalid limit"),
    conflict:t("设备配置冲突","Conflicting device configuration"),
    weighted_pass_rate:t("按权重统计达标率","Weighted pass rate")
  };
  const status={pass:t("达标","Pass"),fail:t("超限","Over"),missing:t("缺测","Missing"),invalid:t("上限无效","Invalid limit")};
  const amount=v=>v==null?"—":`<span title="${omInt(v)} B">${fmtBytes(v)}</span>`;
  score.textContent=b.score==null?none:b.score+"/100";
  score.nextElementSibling.textContent=b.tier||reasons[b.reason];
  box.innerHTML=`<summary style="cursor:pointer">${t("预算达标明细","Budget details")} · ${esc([b.project,b.platform,b.tier||reasons[b.reason]].join(" / "))}</summary>
    <p>${esc([b.model,b.manual?t("记录绑定","Record mapping"):"",b.note,reasons[b.reason]].filter(Boolean).join(" · "))}</p>
    ${b.cap!=null?`<p>${t("同口径分类按达标权重占比计分，驻留总量超限最高","Weighted share of passing resident categories. Over total resident limit, capped at")} ${b.cap}/100</p>`:""}
    ${b.metrics.length?`<div class="scroll-box"><table class="data"><thead><tr>
      <th>${t("来源 · 字节","Source · bytes")}</th><th>${t("实测","Measured")}</th><th>${t("上限","Limit")}</th><th>Δ</th><th>${t("状态","Status")}</th><th>${t("权重","Weight")}</th></tr></thead>
      <tbody>${b.metrics.map(m=>{
        const name=snapMetricLabel(m.source);
        return `<tr><td>${esc(name)}</td><td>${amount(m.value)}</td><td>${amount(m.limit)}</td><td>${m.value==null||!m.limit?"—":fmtSignedBytes(m.value-m.limit)}</td>
        <td><span class="badge ${m.status==="pass"?"b-ok":m.status==="fail"?"b-warn":""}">${status[m.status]}</span></td><td>${m.weight??(m.source==="resident"&&b.cap!=null?t("封顶","Cap"):t("不计分","Unscored"))}</td></tr>`;
      }).join("")}</tbody></table></div>`:""}
    <small>snap-budget.json · ${esc(artId)}</small>`;
}

async function renderSnapSummaryAndTreemap(container, artId) {
  const ov = await apiGet(`/api/snap/overview?id=${encodeURIComponent(artId)}`);
  if(!container.isConnected)return;
  window.__snapOverview = ov;
  const s = ov.summary, meta = ov.metadata || {};


  // A zero total can also mean the snapshot supplied no residency data.
  const residentValue = bytes => Number.isFinite(s.total_resident) && s.total_resident > 0 &&
    Number.isFinite(bytes) && bytes >= 0 ? fmtBytes(bytes) : "—";

  container.innerHTML = `
    <div class="kpis">
      <div class="kpi"><div class="lbl">${t("预算健康分","Budget health")}</div><div id="snapHealth" class="val">${t("未评估","Not evaluated")}</div><div class="sub"></div></div>
      <div class="kpi kpi-link" onclick="STATE.snap.memCatFilter='All';snapOpenAnalysis('waste_memmap')" title="${t("点击查看 64-bit 虚拟内存分布", "Click to inspect 64-bit VM Map")}"><div class="lbl">${t("快照统计驻留总量 ↗", "Snapshot resident total ↗")}</div><div class="val" style="color:#a78bfa">${residentValue(s.total_resident)}</div><div class="sub">${t("独立总内存不可得", "Separate total unavailable")}</div></div>
      <div class="kpi kpi-link" onclick="snapOpenAnalysis('waste_memmap')"><div class="lbl">${t("虚拟内存段","VM regions")}</div><div class="val">${meta.system_regions_count?.toLocaleString() ?? "—"}</div><div class="sub">${t("进入浪费审计 ↗","Open waste audit ↗")}</div></div>
      <div class="kpi kpi-link" onclick="STATE.snap.query='size:>256KB';STATE.snap.mergeTarget='size:>256KB';STATE.snap.offset=0;STATE.snap.selectedNode=null;snapOpenAnalysis('query')" title="${t("点击进入 OQL 对象图检视", "Click to query Object Graph")}"><div class="lbl">Native / Managed Objects ↗</div><div class="val">${(meta.native_objects_count || 0).toLocaleString()} / ${(meta.managed_objects_count || 0).toLocaleString()}</div><div class="sub">GCHandles: ${meta.gc_handles_count || 0}</div></div>
      <div class="kpi kpi-link" onclick="STATE.snap.query='leaked:true';STATE.snap.mergeTarget='leaked:true';STATE.snap.offset=0;STATE.snap.selectedNode=null;snapOpenAnalysis('query')" title="${t("点击排查 Leaked Shells", "Click to query Leaked Shells")}"><div class="lbl">Leaked Shells / Duplicates ↗</div><div class="val" style="color:${s.duplicate_groups_count > 0 ? '#f59e0b' : '#e2e8f0'}">${s.leaked_shells_count} / ${s.duplicate_groups_count}</div><div class="sub">${esc(s.scripting_backend)} (${meta.pointer_size || 8}-byte ptr) · ${esc(s.platform)}</div></div>
    </div>

    <div class="kpis" role="group" aria-label="${t("分类驻留量", "Resident by category")}">
      ${s.categories.map(c => `
        <div class="kpi">
          <div class="lbl" style="text-transform:none;white-space:normal">${esc(c.category)}</div>
          <div class="val">${residentValue(c.resident_bytes)} <span class="sub" style="font-weight:400">${t("驻留", "resident")}</span></div>
        </div>`).join("")}
    </div>

    <details id="snapBudget" class="panel"><summary>${t("预算达标明细","Budget details")}</summary></details>
    <div class="panel" data-snap-ledger>
      <h3 class="panel-title" style="margin-bottom:8px">${t("五大内存域账本 & Unity Object Class 分布", "5-Domain VM Ledger & Unity Object Classes")} (${ov.unity_objects.length})</h3>
      <table class="data" style="margin-bottom:12px">
        <thead><tr><th>Category</th><th>Committed</th><th>Resident</th><th style="width:115px">Resident %</th></tr></thead>
        <tbody>${s.categories.map(c => {
          const pct = c.committed_bytes > 0 ? Math.min(100, (c.resident_bytes / c.committed_bytes) * 100) : 0;
          const vmCat = ["Native", "Managed", "Graphics", "Executable", "Untracked"].find(k => String(c.category || "").toLowerCase().includes(k.toLowerCase())) || "All";
          return `<tr class="clickable" onclick="STATE.snap.memCatFilter='${vmCat}';snapOpenAnalysis('waste_memmap')" title="${t("点击查看该内存域的 64-bit 虚拟地址段", "Click to view 64-bit VM segments for this domain")}"><td><strong>${esc(c.category)}</strong></td><td style="white-space:nowrap">${fmtBytes(c.committed_bytes)}</td><td style="white-space:nowrap">${fmtBytes(c.resident_bytes)}</td>
            <td><div class="dual-bar-track" title="Resident ${pct.toFixed(1)}%"><div style="width:${pct.toFixed(1)}%;height:100%;background:#a78bfa"></div></div></td></tr>`;
        }).join("")}</tbody>
      </table>
      <div class="panel-hdr" style="margin-bottom:6px">
        <span style="font-weight:600;font-size:12px">${t("点击任意类型跳转 OQL 查看所有实例", "Click any class to query instances")}</span>
        <input placeholder="${t("过滤类型名...", "Filter class...")}" value="${esc(STATE.snap.uoSearch)}" oninput="STATE.snap.uoSearch=this.value;renderSnapUnityObjsTable()" />
      </div>
      <div class="scroll-box" style="max-height:205px" id="snapUoBox"></div>
    </div>

    <div class="om-split snap-split">
    <div class="om-lens">
    <div class="panel" id="snapReferences">
      <div class="panel-hdr"><h3 class="panel-title">${t("引用链聚合","Reference rollup")}</h3>
        <input id="snapRefSearch" type="search" placeholder="${t("类型、对象名或 #节点","Type, object or #node")}" title="${t("筛选路径，统计值保持全量","Filter paths, keep full totals")}">
        <button class="chip" id="snapRefReset">${t("收起到首层","Collapse to first level")}</button></div>
      <p class="sub" style="color:var(--muted);font-size:12px">${t("合并已确认的 Native 本体与 C# 壳后，按类型聚合。压缩环后选最长路径，并列取最小前驱编号。Root 仅合计对象自身大小。无入引用仅指快照未观察到，不代表可释放。","Confirmed shells merged with their Native object. Longest path after cycle compression, ties by lowest predecessor ID. Root sums shallow sizes only. No incoming reference observed does not imply reclaimability.")}</p>
      <div class="om-virtual" id="snapRefTree" style="height:min(374px,50vh)">${t("加载中…","Loading…")}</div>
      <h4 id="snapRefTitle" style="margin:12px 0 5px;overflow-wrap:anywhere"></h4>
      <div class="om-virtual om-self-virtual" id="snapRefSelf" hidden></div>
    </div>

    <div class="panel">
      <div class="panel-hdr"><h3 class="panel-title">🌳 ${t("二维平衡支配树保留内存热力图 (左键点击下钻，右键返回上级)", "2D Squarified Dominator Retained-Size Treemap")}</h3></div>
      <div class="crumb-bar"><div id="snapTreeCrumbs"></div><div class="chip-row"><button class="btn" id="snapTreeReset">↺ ${t("回到根节点", "Root")}</button></div></div>
      <canvas id="cvSnapTree" class="viz" height="360"></canvas>
    </div>

    <div class="panel">
      <h3 class="panel-title">${t("Native 分配","Native allocations")}</h3>
      <div id="snapAllocations">${t("加载中…","Loading…")}</div>
    </div>
    </div>
    <aside class="panel om-inspector">
      <div class="panel-hdr"><h3 class="panel-title">${t("对象详情","Object Inspector")}</h3>
        <button class="chip" id="snapInspectorToggle" aria-controls="snapObjectDetail"></button></div>
      <div id="snapObjectDetail"></div>
    </aside>
    </div>`;

  void mountSnapBudget(container,artId);
  const split=container.querySelector(".snap-split");
  const inspector=snapInspector(split,artId);
  const remember=snapAnalysisTabs(split,inspector,artId);
  void mountSnapAllocations(container.querySelector("#snapAllocations"), artId);
  const refPanel=container.querySelector("#snapReferences");
  void mountSnapReferences(refPanel, artId, {bind:inspector.bind,show:id=>remember(refPanel,()=>inspector.show(id))});
  renderSnapUnityObjsTable();
  split.redraw = mountTreemapCanvas(
    document.getElementById("cvSnapTree"),
    ov.treemap,
    false,
    document.getElementById("snapTreeCrumbs"),
    document.getElementById("snapTreeReset"),
    node => {if(node.node_id!=null)remember(split.querySelector("canvas").closest(".panel"),()=>inspector.show(node.node_id));}
  );
}

function jumpToSnapNodeContext(nodeId) {
  STATE.snap.query = "#" + nodeId;
  STATE.snap.mergeTarget = "#" + nodeId;
  STATE.snap.offset = 0;
  STATE.snap.selectedNode = Number(nodeId);
  snapOpenAnalysis("query");
}

function jumpToSnapUnityClass(typeName) {
  STATE.snap.query = `kind:native type:="${typeName}"`;
  STATE.snap.mergeTarget = STATE.snap.query;
  STATE.snap.offset = 0;
  STATE.snap.selectedNode = null;
  snapOpenAnalysis("query");
}
window.__jumpSnapUnityClass = jumpToSnapUnityClass;

function investigateSnapAction(idx) {
  const ov = window.__snapOverview;
  const act = ov && ov.advisor && ov.advisor.actions && ov.advisor.actions[idx];
  if (!act) return;
  if (act.primary_node_id != null) {
    jumpToSnapNodeContext(act.primary_node_id);
    return;
  }
  const text = `${act.category || ""} ${act.title_en || ""} ${act.title_zh || ""}`.toLowerCase();
  if (text.includes("string")) {
    STATE.snap.wasteTab = "strings";
    snapOpenAnalysis("waste_memmap");
  } else if (text.includes("duplicate") || text.includes("重复")) {
    STATE.snap.wasteTab = "dups";
    snapOpenAnalysis("waste_memmap");
  } else if (text.includes("sparse") || text.includes("collection") || text.includes("list")) {
    STATE.snap.wasteTab = "sparse";
    snapOpenAnalysis("waste_memmap");
  } else if (text.includes("empty") || text.includes("array")) {
    STATE.snap.wasteTab = "empty";
    snapOpenAnalysis("waste_memmap");
  } else if (text.includes("read") || text.includes("write") || text.includes("readable")) {
    STATE.snap.wasteTab = "rw";
    snapOpenAnalysis("waste_memmap");
  } else if (text.includes("leak") || text.includes("shell")) {
    STATE.snap.query = "leaked:true";
    STATE.snap.mergeTarget = "leaked:true";
    STATE.snap.offset = 0;
    STATE.snap.selectedNode = null;
    snapOpenAnalysis("query");
  } else {
    STATE.snap.query = 'kind:native type:="Texture2D" size:>256KB';
    STATE.snap.mergeTarget = STATE.snap.query;
    STATE.snap.offset = 0;
    STATE.snap.selectedNode = null;
    snapOpenAnalysis("query");
  }
}

function renderSnapUnityObjsTable() {
  const box = document.getElementById("snapUoBox");
  if (!box || !window.__snapOverview) return;
  const q = (STATE.snap.uoSearch || "").toLowerCase();
  const rows = window.__snapOverview.unity_objects.filter(u => !q || u.type_name.toLowerCase().includes(q));
  box.innerHTML = `<table class="data"><thead><tr><th>Unity Object Class</th><th>Count</th><th>Native</th><th>Total</th></tr></thead><tbody>
    ${rows.map(u => `<tr class="clickable" onclick="window.__jumpSnapUnityClass(${eventValue(u.type_name)})">
      <td><code class="cell-trunc" style="max-width:205px" title="${esc(u.type_name)}">${esc(u.type_name)}</code></td>
      <td style="white-space:nowrap">${u.count.toLocaleString()}</td>
      <td style="white-space:nowrap">${fmtBytes(u.native_size)}</td>
      <td style="white-space:nowrap"><strong>${fmtBytes(u.total_size)}</strong></td>
    </tr>`).join("") || `<tr><td colspan="4" style="text-align:center;color:var(--muted);padding:12px">${t("无匹配类型", "No matching classes")}</td></tr>`}
  </tbody></table>`;
}

function runSnapOqlFilter(qStr) {
  STATE.snap.query = qStr;
  STATE.snap.mergeTarget = qStr;
  STATE.snap.offset = 0;
  STATE.snap.selectedNode = null;
  snapOpenAnalysis('query');
}

async function renderSnapOqlAndNodeInspector(container, artId) {
  const ss = STATE.snap;
  const fullQuery = `${ss.query} offset:${ss.offset} limit:${ss.limit}`;
  const [qRes, merged] = await Promise.all([
    apiGet(`/api/snap/query?id=${encodeURIComponent(artId)}&q=${encodeURIComponent(fullQuery)}`),
    apiGet(`/api/snap/merged-roots?id=${encodeURIComponent(artId)}&target=${encodeURIComponent(ss.mergeTarget)}`),
  ]);
  if(!container.isConnected)return;
  const isScopedQuery = ss.query.startsWith("#") || ss.query.startsWith("id:") || ss.query.includes("type:=");

  container.innerHTML = `
    <div class="split-omem">
      <div>
        <div class="panel">
          <div class="panel-hdr">
            <h3 class="panel-title">🔎 OQL ${t("全内存对象图分页查询 (点击任意行检视 Native / C# 字段 / GC 根路径)", "Object Graph Structured Query")}</h3>
          </div>
          <div class="chip-row" style="margin-bottom:8px">
            <input id="snapQInput" value="${esc(ss.query)}" style="flex:1;min-width:240px" onkeydown="if(event.key==='Enter'){runSnapOqlFilter(this.value);}" />
            <button class="btn btn-primary" onclick="runSnapOqlFilter(document.getElementById('snapQInput').value)">${t("执行查询", "Run Query")}</button>
            ${isScopedQuery ? `<span class="chip active" onclick="runSnapOqlFilter('size:>256KB')">↺ ${t("全部大对象", "All >256KB")}</span>` : ""}
            <span class="chip" onclick="runSnapOqlFilter('kind:native type:=&quot;Texture2D&quot; size:>512KB')">Texture2D &gt;512KB</span>
            <span class="chip" onclick="runSnapOqlFilter('readable:true size:>64KB')">Read/Write=true</span>
            <span class="chip" onclick="runSnapOqlFilter('leaked:true')">Leaked Shells</span>
            <span class="chip" onclick="runSnapOqlFilter('kind:managed retained:>64KB')">Managed &gt;64KB</span>
          </div>
          <div class="scroll-box" style="max-height:390px">
            <table class="data" id="snapOqlTable"><thead><tr><th>Node / Addr</th><th>Name</th><th>Type</th><th>Shallow</th><th>Retained</th><th>Flags</th></tr></thead><tbody>
              ${qRes.rows.map(r => `<tr data-nid="${r.node_id}" class="clickable ${ss.selectedNode === r.node_id ? 'selected-row' : ''}" onclick="inspectSnapNode(${eventValue(artId)},'#${r.node_id}')">
                <td style="white-space:nowrap"><code>#${r.node_id}</code><div style="font-size:10px;color:var(--muted)">${esc(r.address_hex)}</div></td>
                <td><span class="cell-trunc" style="max-width:160px" title="${esc(r.name)}">${esc(r.name)}</span></td>
                <td><code class="cell-trunc" style="max-width:150px" title="${esc(r.type_name)}">${esc(r.type_name)}</code></td>
                <td style="white-space:nowrap">${fmtBytes(r.shallow_bytes)}</td>
                <td style="white-space:nowrap"><strong>${fmtBytes(r.retained_bytes)}</strong></td>
                <td>${r.badges.map(b => `<span class="badge b-snap" style="font-size:10px;padding:1px 5px">${esc(b)}</span>`).join(" ")}</td>
              </tr>`).join("") || `<tr><td colspan="6" style="text-align:center;color:var(--muted);padding:24px">${t("当前 OQL 查询无匹配节点", "No nodes matched the current OQL query")} (<code>${esc(ss.query)}</code>)</td></tr>`}
            </tbody></table>
          </div>
          <div class="pager-bar">
            <span>Showing ${qRes.total_matched ? qRes.offset + 1 : 0}..${Math.min(qRes.offset + qRes.rows.length, qRes.total_matched)} of <strong>${qRes.total_matched.toLocaleString()}</strong> (${fmtBytes(qRes.total_shallow_bytes)} shallow)</span>
            <div class="chip-row">
              <button class="btn" ${qRes.offset === 0 ? "disabled" : ""} onclick="STATE.snap.offset=Math.max(0,STATE.snap.offset-STATE.snap.limit);snapOpenAnalysis('query')">◀ Prev</button>
              <button class="btn" ${qRes.offset + ss.limit >= qRes.total_matched ? "disabled" : ""} onclick="STATE.snap.offset+=STATE.snap.limit;snapOpenAnalysis('query')">Next ▶</button>
            </div>
          </div>
        </div>

        <div class="panel">
          <div class="panel-hdr">
            <h3 class="panel-title">⛓ Eclipse MAT ${t("多实例合并最短 GC 根路径", "Merged Shortest Paths to Roots")}</h3>
            <div class="chip-row">
              <input id="mergeInp" value="${esc(ss.mergeTarget)}" placeholder="Texture2D / Atlas / leaked" style="width:185px" onkeydown="if(event.key==='Enter'){STATE.snap.mergeTarget=this.value;snapOpenAnalysis('query');}" />
              <button class="btn" onclick="STATE.snap.mergeTarget=document.getElementById('mergeInp').value;snapOpenAnalysis('query')">${t("聚合溯源", "Merge Roots")}</button>
            </div>
          </div>
          <div style="font-size:12px;color:var(--muted);margin-bottom:6px">Matched <strong>${merged.matched_targets.toLocaleString()}</strong> instances (${fmtBytes(merged.total_target_shallow_bytes)}), Reachable: <strong>${merged.reachable_targets.toLocaleString()}</strong></div>
          <div class="scroll-box" style="max-height:220px;padding:10px;background:#090e1a">
            ${renderMergedRootTreeHtml(merged.roots, 0, artId)}
          </div>
        </div>
      </div>

      <div class="panel sticky-pane" id="snapNodeDrawer">
        <h3 class="panel-title">🔍 ${t("节点与托管字段检视器 (dumpobj)", "Node & Managed Fields Inspector")}</h3>
        ${(ss.selectedNode == null && !qRes.rows.length) ? `<p style="color:var(--muted);margin-top:8px">${t("当前查询无匹配对象，请修改或重置左侧 OQL 筛选条件。", "No nodes matched the active OQL query. Update or reset the OQL filter on the left.")}</p>` : ""}
      </div>
    </div>`;

  const fallbackNid = qRes.rows.length > 0 ? "#" + qRes.rows[0].node_id : null;
  const targetNid = ss.selectedNode != null ? ss.selectedNode : (qRes.rows.length > 0 ? qRes.rows[0].node_id : null);
  if (targetNid != null) {
    await inspectSnapNode(artId, "#" + targetNid, { fallbackTarget: fallbackNid });
  }
}

async function renderSnapWasteAndMemmap(container, artId) {
  const ss = STATE.snap;
  if (!["dups", "rw", "strings", "sparse", "empty"].includes(ss.wasteTab)) {
    ss.wasteTab = "dups";
  }
  const [waste, mm] = await Promise.all([
    apiGet(`/api/snap/waste?id=${encodeURIComponent(artId)}`),
    apiGet(`/api/snap/memmap?id=${encodeURIComponent(artId)}`),
  ]);
  if(!container.isConnected)return;
  window.__snapWaste = waste;
  window.__snapMemmap = mm;
  const cats = ["All", "Native", "Managed", "Graphics", "Executable", "Untracked"];
  const resPct = mm.total_reserved_bytes > 0 ? (mm.total_resident_bytes / mm.total_reserved_bytes) * 100 : 0;
  const rwNonDup = waste.total_readable_nondup_count ?? waste.readable_assets.length;
  const rwAll = waste.total_readable_all_count ?? rwNonDup;
  const dupAssets = waste.duplicate_assets || [];

  container.innerHTML = `
    <div class="kpis">
      <div class="kpi"><div class="lbl">${t("总识别浪费内存", "Total Audited Waste")}</div><div class="val" style="color:#ef4444">${fmtBytes(waste.total_wasted_bytes)}</div><div class="sub">${t("重复资产 + R/W 双份 + 托管堆浪费", "Dup + R/W Copy + Managed Heap")}</div></div>
      <div class="kpi"><div class="lbl">${t("重复资产 / Read-Write 双份", "Dup Assets / R-W Copy")}</div><div class="val">${fmtBytes(waste.duplicate_assets_wasted_bytes)}</div><div class="sub">R/W Copy: ${fmtBytes(waste.readable_assets_wasted_bytes)} (${rwNonDup} non-dup / ${rwAll} all)</div></div>
      <div class="kpi"><div class="lbl">${t("重复 String / 稀疏容器", "Dup Strings & Sparse Lists")}</div><div class="val">${fmtBytes(waste.duplicate_strings_wasted_bytes + waste.sparse_collections_wasted_bytes)}</div><div class="sub">Empty T[]: ${fmtBytes(waste.empty_arrays_wasted_bytes)}</div></div>
      <div class="kpi"><div class="lbl">Reserved / Resident VM</div><div class="val" style="color:#a78bfa">${fmtBytes(mm.total_reserved_bytes)}</div><div class="sub">Resident: ${fmtBytes(mm.total_resident_bytes)} (${resPct.toFixed(1)}% of Reserved)</div></div>
      <div class="kpi"><div class="lbl">Managed GC Heap Frag</div><div class="val" style="color:#f59e0b">${mm.managed_heap_fragmentation_pct.toFixed(1)}%</div><div class="sub">${mm.managed_heap_sections_count} GC sections</div></div>
    </div>

    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title">🧹 ${t("托管堆与原生资产专项浪费榜单 (点击任意条目跳转 OQL 深度检视)", "Managed & Native Memory Waste Breakdown (Click row to inspect node)")}</h3>
        <div class="subtabs" id="snapWasteTabs">
          <button class="${ss.wasteTab === 'dups' ? 'active' : ''}" onclick="STATE.snap.wasteTab='dups';renderSnapWasteBox(${eventValue(artId)})">Duplicate Assets (${dupAssets.length})</button>
          <button class="${ss.wasteTab === 'rw' ? 'active' : ''}" onclick="STATE.snap.wasteTab='rw';renderSnapWasteBox(${eventValue(artId)})">Read/Write Assets (${waste.readable_assets.length})</button>
          <button class="${ss.wasteTab === 'strings' ? 'active' : ''}" onclick="STATE.snap.wasteTab='strings';renderSnapWasteBox(${eventValue(artId)})">Duplicate Strings (${waste.duplicate_strings.length})</button>
          <button class="${ss.wasteTab === 'sparse' ? 'active' : ''}" onclick="STATE.snap.wasteTab='sparse';renderSnapWasteBox(${eventValue(artId)})">Sparse Collections (${waste.sparse_collections.length})</button>
          <button class="${ss.wasteTab === 'empty' ? 'active' : ''}" onclick="STATE.snap.wasteTab='empty';renderSnapWasteBox(${eventValue(artId)})">Empty T[] (${waste.empty_arrays.length})</button>
        </div>
      </div>
      <div id="snapWasteBox" class="scroll-box" style="max-height:230px"></div>
    </div>

    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title">🧱 ${t("64-bit 线性虚拟地址空间与物理页驻留热力图 (浅底=预留虚存, 亮色=物理驻留 Resident)", "64-bit Virtual Address Space & Physical Residency Map")}</h3>
        <div class="chip-row" id="snapMemCatChips">
          ${cats.map(c => `<span data-cat="${c}" class="chip ${ss.memCatFilter === c ? 'active' : ''}" onclick="STATE.snap.memCatFilter='${c}';renderSnapMemmapSection()">${c}</span>`).join("")}
        </div>
      </div>
      <canvas id="cvMemMap" class="viz" height="220"></canvas>
    </div>

    <div class="grid-2">
      <div class="panel">
        <h3 class="panel-title" style="margin-bottom:8px">Virtual Memory Segments (<span id="snapVmSegsCount">0</span>)</h3>
        <div class="scroll-box" style="max-height:290px" id="snapVmSegsBox"></div>
      </div>
      <div class="panel">
        <h3 class="panel-title" style="margin-bottom:8px">Native Allocators (${mm.allocators.length})</h3>
        <div class="scroll-box" style="max-height:290px"><table class="data"><thead><tr><th>Allocator</th><th>Used</th><th>Reserved</th><th>Free</th><th>Frag</th></tr></thead><tbody>
          ${mm.allocators.map(a => `<tr><td><strong>${esc(a.name)}</strong></td><td style="white-space:nowrap">${fmtBytes(a.used_bytes)}</td><td style="white-space:nowrap">${fmtBytes(a.reserved_bytes)}</td><td style="white-space:nowrap">${fmtBytes(a.free_unused_bytes)}</td><td style="white-space:nowrap">${a.fragmentation_pct.toFixed(1)}%</td></tr>`).join("")}
        </tbody></table></div>
      </div>
    </div>`;

  renderSnapWasteBox(artId);
  renderSnapMemmapSection();
}

function renderSnapMemmapSection() {
  const mm = window.__snapMemmap;
  if (!mm) return;
  const cat = STATE.snap.memCatFilter;
  document.querySelectorAll("#snapMemCatChips .chip").forEach(el => {
    el.classList.toggle("active", el.getAttribute("data-cat") === cat);
  });
  const filteredBlocks = mm.blocks.filter(b => cat === "All" || b.category === cat);
  const cntEl = document.getElementById("snapVmSegsCount");
  if (cntEl) cntEl.textContent = String(filteredBlocks.length);
  const segBox = document.getElementById("snapVmSegsBox");
  if (segBox) {
    segBox.innerHTML = `<table class="data"><thead><tr><th>Address (64-bit)</th><th>Cat</th><th>Region</th><th>Reserved</th><th>Resident</th><th>Unres%</th></tr></thead><tbody>
      ${filteredBlocks.slice().sort((a, b) => b.reserved_bytes - a.reserved_bytes).slice(0, 120).map(b => `<tr>
        <td style="white-space:nowrap;line-height:1.2"><code style="font-size:10.5px">${esc(b.start_address_hex)}</code><div style="font-size:10px;color:var(--muted)">..${esc(b.end_address_hex)}</div></td>
        <td>${esc(b.category)}</td>
        <td><span class="cell-trunc" style="max-width:150px" title="${esc(b.name)}">${esc(b.name)}</span></td>
        <td style="white-space:nowrap"><strong>${fmtBytes(b.reserved_bytes)}</strong></td>
        <td style="white-space:nowrap">${fmtBytes(b.resident_bytes)}</td>
        <td style="white-space:nowrap">${b.fragmentation_pct.toFixed(1)}%</td>
      </tr>`).join("") || `<tr><td colspan="6" style="text-align:center;color:var(--muted);padding:16px">${t("该内存域暂无虚拟内存地址段", "No VM segments in this category")}</td></tr>`}
    </tbody></table>`;
  }
  drawVirtualMemoryMap(document.getElementById("cvMemMap"), filteredBlocks);
}

function jumpToSnapNodeFromWaste(nodeId) {
  jumpToSnapNodeContext(nodeId);
}

function renderSnapWasteBox(artId) {
  const box = document.getElementById("snapWasteBox");
  const w = window.__snapWaste;
  if (!box || !w) return;
  const tab = STATE.snap.wasteTab;
  document.querySelectorAll("#snapWasteTabs button").forEach((b, i) => {
    const keys = ["dups", "rw", "strings", "sparse", "empty"];
    b.classList.toggle("active", keys[i] === tab);
  });
  if (tab === "dups") {
    const dups = w.duplicate_assets || [];
    box.innerHTML = `<table class="data"><thead><tr><th>Sample</th><th>Asset Name</th><th>Type</th><th>Copies &times; Each</th><th>Wasted</th></tr></thead><tbody>
      ${dups.map(d => `<tr class="clickable" onclick="jumpToSnapNodeFromWaste(${d.sample_node_id})"><td><code>#${d.sample_node_id}</code></td><td><strong>${esc(d.object_name)}</strong></td><td><code>${esc(d.native_type)}</code></td><td style="white-space:nowrap">&times;${d.copies} (${fmtBytes(d.each_bytes)})</td><td style="white-space:nowrap"><strong style="color:#ef4444">${fmtBytes(d.wasted_bytes)}</strong></td></tr>`).join("") || `<tr><td colspan="5" style="color:var(--muted)">None</td></tr>`}
    </tbody></table>`;
  } else if (tab === "strings") {
    box.innerHTML = `<table class="data"><thead><tr><th>Sample</th><th>String Literal</th><th>Copies</th><th>Wasted</th></tr></thead><tbody>
      ${w.duplicate_strings.map(s => `<tr class="clickable" onclick="jumpToSnapNodeFromWaste(${s.sample_node_id})"><td><code>#${s.sample_node_id}</code></td><td><code class="cell-trunc" style="max-width:460px" title="${esc(s.value_preview)}">"${esc(s.value_preview)}"</code></td><td>&times;${s.copies}</td><td style="white-space:nowrap"><strong style="color:#ef4444">${fmtBytes(s.wasted_bytes)}</strong></td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">None</td></tr>`}
    </tbody></table>`;
  } else if (tab === "sparse") {
    box.innerHTML = `<table class="data"><thead><tr><th>Node</th><th>Collection Type</th><th>Count / Capacity</th><th>Wasted</th></tr></thead><tbody>
      ${w.sparse_collections.map(c => `<tr class="clickable" onclick="jumpToSnapNodeFromWaste(${c.node_id})"><td><code>#${c.node_id}</code></td><td><code class="cell-trunc" style="max-width:420px" title="${esc(c.type_name)}">${esc(c.type_name)}</code></td><td style="white-space:nowrap">${c.count}/${c.capacity} (${c.load_factor_pct.toFixed(0)}%)</td><td style="white-space:nowrap"><strong style="color:#f59e0b">${fmtBytes(c.wasted_bytes)}</strong></td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">None</td></tr>`}
    </tbody></table>`;
  } else if (tab === "empty") {
    box.innerHTML = `<table class="data"><thead><tr><th>Sample</th><th>Zero-Length Array Type</th><th>Copies</th><th>Wasted</th></tr></thead><tbody>
      ${w.empty_arrays.map(e => `<tr class="clickable" onclick="jumpToSnapNodeFromWaste(${e.sample_node_id})"><td><code>#${e.sample_node_id}</code></td><td><code>${esc(e.array_type)}</code></td><td>&times;${e.copies}</td><td style="white-space:nowrap"><strong>${fmtBytes(e.wasted_bytes)}</strong></td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">None</td></tr>`}
    </tbody></table>`;
  } else {
    box.innerHTML = `<table class="data"><thead><tr><th>Node</th><th>Asset Name</th><th>Kind (Excludes Dup Groups)</th><th>CPU Copy Waste</th></tr></thead><tbody>
      ${w.readable_assets.map(r => `<tr class="clickable" onclick="jumpToSnapNodeFromWaste(${r.node_id})"><td><code>#${r.node_id}</code></td><td>${esc(r.name)}</td><td>${esc(r.kind_desc)}</td><td style="white-space:nowrap"><strong style="color:#f59e0b">${fmtBytes(r.estimated_cpu_copy_bytes)}</strong></td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">None</td></tr>`}
    </tbody></table>`;
  }
}

function renderMergedRootTreeHtml(nodes, depth, artId) {
  if (!nodes || !nodes.length) return `<div style="color:var(--muted)">No reachable root paths matched.</div>`;
  return nodes.map(n => `
    <div style="padding-left:${depth * 16}px;margin:3px 0;font-size:12px">
      <span class="tree-indent">${depth > 0 ? "└─" : "●"}</span>
      <span class="badge b-snap">${n.target_instance_count} objs · ${fmtBytes(n.target_shallow_bytes)}</span>
      <span style="cursor:pointer" onclick="inspectSnapNode(${eventValue(artId)},'#${n.node_id}')" title="${t("点击在右侧检视该节点与 GC 根路径", "Click to inspect this node in drawer")}"><strong>${esc(n.display)}</strong></span>
      ${n.via_edge && n.via_edge !== "<root>" ? `<span style="color:#fcd34d">via [${esc(n.via_edge)}]</span>` : ""}
      ${n.children && n.children.length ? renderMergedRootTreeHtml(n.children, depth + 1, artId) : ""}
    </div>`).join("");
}

function formatSnapFieldValueHtml(artId, val) {
  const raw = String(val ?? "");
  const m = raw.match(/^(0x[0-9A-Fa-f]+)\s*->\s*#(\d+)\s*(.*)$/);
  if (m) {
    const [, hex, nid, rest] = m;
    return `<a href="javascript:void(0)" style="color:#a78bfa;text-decoration:underline;font-weight:600" onclick="inspectSnapNode(${eventValue(artId)},'#${nid}')" title="${esc(raw)}">#${nid} ${esc(rest || "Object")}</a> <code style="color:var(--muted);font-size:10.5px">(${esc(hex)})</code>`;
  }
  const hexOnly = raw.match(/^(0x[1-9A-Fa-f][0-9A-Fa-f]{5,})$/);
  if (hexOnly) {
    const hex = hexOnly[1];
    return `<a href="javascript:void(0)" style="color:#38bdf8;text-decoration:underline" onclick="inspectSnapNode(${eventValue(artId)},${eventValue(hex)})" title="${t("点击按地址尝试定位堆节点", "Click to inspect target address")}"><code>${esc(hex)}</code></a>`;
  }
  return `<code style="word-break:break-word">${esc(raw)}</code>`;
}

function goBackSnapInspector(artId) {
  const hist = STATE.snap.inspectHistory;
  if (!hist || !hist.length) return;
  const prevNid = hist.pop();
  inspectSnapNode(artId, "#" + prevNid, { skipHistory: true });
}

let __inspectSnapEpoch = 0;
async function inspectSnapNode(artId, target, opts) {
  const box = document.getElementById("snapNodeDrawer");
  if (!box) return;
  const epoch = ++__inspectSnapEpoch;
  let d;
  try {
    d = await apiGet(`/api/snap/node?id=${encodeURIComponent(artId)}&target=${encodeURIComponent(target)}`);
  } catch (e) {
    if (epoch !== __inspectSnapEpoch) return;
    if (opts && opts.fallbackTarget && opts.fallbackTarget !== target) {
      STATE.snap.selectedNode = null;
      return inspectSnapNode(artId, opts.fallbackTarget, { skipHistory: true });
    }
    box.innerHTML = `<h3 class="panel-title">🔍 ${t("节点与托管字段检视器 (dumpobj)", "Node & Managed Fields Inspector")}</h3><p style="color:var(--muted)">${esc(e.message)}</p>`;
    return;
  }
  if (epoch !== __inspectSnapEpoch || !box.isConnected) return;
  if ((!opts || !opts.skipHistory) && STATE.snap.selectedNode != null && STATE.snap.selectedNode !== d.node_id) {
    STATE.snap.inspectHistory.push(STATE.snap.selectedNode);
    if (STATE.snap.inspectHistory.length > 30) STATE.snap.inspectHistory.shift();
  }
  STATE.snap.selectedNode = d.node_id;
  document.querySelectorAll("#snapOqlTable tbody tr[data-nid]").forEach(tr => {
    tr.classList.toggle("selected-row", Number(tr.getAttribute("data-nid")) === d.node_id);
  });
  const btSteps = d.backtrace ? d.backtrace.shortest_path_from_root : [];
  const fields = d.managed_details ? d.managed_details.fields : [];
  const nat = d.native_details;
  const backBtnHtml = STATE.snap.inspectHistory.length
    ? `<button class="chip" onclick="goBackSnapInspector(${eventValue(artId)})">◀ ${t("返回上一节点", "Back")} (${STATE.snap.inspectHistory.length})</button>`
    : "";

  box.innerHTML = `
    <div class="panel-hdr"><h3 class="panel-title">🔍 Node #${d.node_id}: <span class="cell-trunc" style="max-width:200px" title="${esc(d.display)}">${esc(d.display)}</span></h3><div class="chip-row">${backBtnHtml}<span class="badge b-snap">Retained: ${fmtBytes(d.retained_bytes)}</span></div></div>
    <div style="color:var(--muted);font-size:12px;margin-bottom:8px">Type: <code>${esc(d.type_name)}</code> · Shallow: <strong>${fmtBytes(d.shallow_bytes)}</strong></div>

    ${nat ? `<div style="padding:8px 10px;background:#090e1a;border:1px solid var(--border);border-radius:6px;margin-bottom:10px;font-size:12px">
      <div><strong>Native Object</strong> · InstanceID: <code>${nat.instance_id}</code> · Addr: <code>${esc(nat.address_hex)}</code></div>
      <div style="color:var(--muted);margin-top:3px">Flags: <code>${esc(nat.flags)}</code> · HideFlags: <code>${esc(nat.hide_flags)}</code></div>
      ${nat.metadata ? `<div style="color:#6ee7b7;margin-top:3px">Meta: <code>${esc(nat.metadata)}</code></div>` : ""}
    </div>` : ""}

    ${d.managed_details && d.managed_details.string_preview ? `<div style="padding:8px;background:#090e1a;border-radius:6px;margin-bottom:10px">String: <code>"${esc(d.managed_details.string_preview)}"</code></div>` : ""}

    <h4 style="margin:8px 0 6px;color:#a78bfa">⛓ ${t("最短根引用路径 (点击节点跳转)", "Shortest Path from Root")}</h4>
    <div class="scroll-box" style="max-height:175px;padding:8px;background:#090e1a;margin-bottom:10px">
      ${btSteps.map((st, i) => `<div style="padding-left:${i * 13}px;cursor:pointer" onclick="inspectSnapNode(${eventValue(artId)},'#${st.node_id}')">↳ <code>#${st.node_id}</code> <strong>${esc(st.node_name)}</strong> ${st.edge_to_next ? `<span style="color:#fcd34d">--[${esc(st.edge_to_next)}]--></span>` : ""}</div>`).join("") || "Root node"}
    </div>

    ${fields.length ? `<h4 style="margin:8px 0 6px;color:#6ee7b7">📦 Managed Fields (dumpobj — ${t("点击紫色指针链接继续下钻", "Click pointer links to hop")})</h4>
      <div class="scroll-box" style="max-height:195px;margin-bottom:10px"><table class="data"><thead><tr><th>Off</th><th>Field</th><th>Type</th><th>Value</th></tr></thead><tbody>
        ${fields.map(f => `<tr><td style="white-space:nowrap">+${f.offset}</td><td><code>${esc(f.name)}</code></td><td><span class="cell-trunc" style="max-width:105px" title="${esc(f.type_name)}">${esc(f.type_name)}</span></td><td style="max-width:230px;word-break:break-word">${formatSnapFieldValueHtml(artId, f.value)}</td></tr>`).join("")}
      </tbody></table></div>` : ""}

    <div class="grid-equal">
      <div>
        <h4 style="margin:0 0 5px;font-size:12px">▲ Referenced By (${(d.incoming_peers || []).length})</h4>
        <div class="scroll-box" style="max-height:165px"><table class="data"><tbody>
          ${(d.incoming_peers || []).map(p => {
            const edgeStr = String(p.edge || "").startsWith("[") ? esc(p.edge) : `[${esc(p.edge)}]`;
            return `<tr class="clickable" onclick="inspectSnapNode(${eventValue(artId)},'#${p.node_id}')"><td title="${esc(p.display)} ${edgeStr}"><code>#${p.node_id}</code> <span class="cell-trunc" style="max-width:135px">${esc(p.display)}</span> <span style="color:#fcd34d">${edgeStr}</span></td></tr>`;
          }).join("") || `<tr><td style="color:var(--muted)">None</td></tr>`}
        </tbody></table></div>
      </div>
      <div>
        <h4 style="margin:0 0 5px;font-size:12px">▼ References To (${(d.outgoing_peers || []).length})</h4>
        <div class="scroll-box" style="max-height:165px"><table class="data"><tbody>
          ${(d.outgoing_peers || []).map(p => {
            const edgeStr = String(p.edge || "").startsWith("[") ? esc(p.edge) : `[${esc(p.edge)}]`;
            return `<tr class="clickable" onclick="inspectSnapNode(${eventValue(artId)},'#${p.node_id}')"><td title="${edgeStr} -> ${esc(p.display)}"><span style="color:#fcd34d">${edgeStr}</span> &rarr; <code>#${p.node_id}</code> <span class="cell-trunc" style="max-width:130px">${esc(p.display)}</span></td></tr>`;
          }).join("") || `<tr><td style="color:var(--muted)">None</td></tr>`}
        </tbody></table></div>
      </div>
    </div>`;
}

function snapMetricLabel(source){
  if(source==="resident")return t("账本驻留总量","Ledger resident total");
  if(source.startsWith("resident:"))return "Resident · "+source.slice(9);
  if(source.startsWith("class:"))return "Unity Object Class · "+source.slice(6)+" (Native + C#)";
  return source;
}

function trendHeader(count, module){
  const back=module==="raw"?`<button class="btn" onclick="returnCpu()">← ${t("返回","Back")}</button>`:
    module==="omem"?`<button class="btn" id="omReturn" onclick="omReturn()">← ${t("返回","Back")}</button>`:archiveBack();
  return `<div class="ws-bar cpu-route-header">${back}<strong>${t("趋势","Trends")}</strong><span class="cpu-date-note">${t(`${count} 份采集`,`${count} capture${count===1?"":"s"}`)}</span></div>`;
}
function trendByTime(a,b){
  if(!Number.isFinite(a.time))return Number.isFinite(b.time)?1:0;
  return Number.isFinite(b.time)?a.time-b.time:-1;
}
function trendCaptureOrder(a,b){
  return trendByTime({time:Date.parse(a.captured_at_utc||"")},{time:Date.parse(b.captured_at_utc||"")});
}
function trendDate(row){
  const date=new Date(row.time??Date.parse(row.captured_at_utc||""));
  if(!Number.isFinite(date.getTime()))return null;
  const pad=n=>String(n).padStart(2,"0");
  const day=[date.getFullYear(),pad(date.getMonth()+1),pad(date.getDate())].join("-");
  const clock=[date.getHours(),date.getMinutes(),date.getSeconds()].map(pad).join(":");
  return {day,clock,full:day+" "+clock+"."+String(date.getMilliseconds()).padStart(3,"0")};
}
function trendSingle(rows,values,format,attribute="data-artifact"){
  const i=values.findIndex(Number.isFinite);
  if(i<0)return `<span>${t("暂无实测数据","No measurements")}</span>`;
  const row=rows[i],label=esc(format(values[i])),date=trendDate(row);
  const tip=esc(trendPoint(row,format(values[i])));
  const value=row.blob_available===false?`<span title="${tip}">${label}</span>`:`<button class="chip" ${attribute}="${esc(row.id??row.artifact_id)}" title="${tip}">${label}</button>`;
  return `<span>${date?date.day+" "+date.clock:t("采集时间未知","Unknown capture time")} · ${value} · ${t("仅 1 个有效读数","Only one measurement")}</span>`;
}
function trendX(i,n,left,right){
  return n<2?(left+right)/2:left+(right-left)*i/(n-1);
}
function trendTicks(rows,x,y){
  const dates=rows.map(trendDate),days=new Set(dates.filter(Boolean).map(d=>d.day));
  const years=new Set([...days].map(d=>d.slice(0,4)));
  const last=rows.length-1, count=Math.min(rows.length,years.size>1?5:days.size>1?6:9);
  return Array.from({length:count},(_,k)=>{
    const i=Math.round(k*last/Math.max(1,count-1)),date=dates[i];
    const prefix=date&&days.size>1?date.day.slice(years.size>1?0:5)+" ":"";
    const label=date?prefix+date.clock:t("时间未知","Unknown");
    return `<text x="${x(i)}" y="${y}" text-anchor="middle" dx="${i===last?(years.size>1?-42:days.size>1?-24:-6):0}">${label}</text>`;
  }).join("");
}
function bindTrendTips(host){
  for(const svg of host.querySelectorAll("svg")){
    const points=Array.from(svg.querySelectorAll(".measured-point,.missing-point,.om-plot-over,.om-plot-point"),el=>{
      const title=el.querySelector("title"),text=title?.textContent||el.getAttribute("aria-label");
      title?.remove();
      el.setAttribute("aria-label",text);
      const box=el.getBBox();
      el.addEventListener("focus",()=>{const r=el.getBoundingClientRect();showTip({clientX:r.left,clientY:r.bottom},text);});
      el.addEventListener("blur",hideTip);
      return {el,text,x:box.x+box.width/2,y:box.y+box.height/2};
    });
    // Hit-test in CSS pixels, including the space either side of small markers.
    // Resolve close records by column first, then by series height.
    function nearest(e){
      const m=svg.getScreenCTM();
      if(!m)return null;
      let best=null,dx=25,dy=Infinity;
      for(const p of points){
        const x=Math.abs(e.clientX-(p.x*m.a+m.e)),y=Math.abs(e.clientY-(p.y*m.d+m.f));
        if(x<dx-0.01||Math.abs(x-dx)<0.01&&y<dy){best=p;dx=x;dy=y;}
      }
      return best;
    }
    let active;
    const clear=()=>{
      active?.el.classList.remove("trend-active");active=null;
      svg.style.cursor="";hideTip();
    };
    svg.addEventListener("pointermove",e=>{
      const p=nearest(e);
      if(!p)return clear();
      if(active!==p){
        active?.el.classList.remove("trend-active");active=p;
        p.el.classList.add("trend-active");
        svg.style.cursor=p.el.onclick?"pointer":"";
      }
      showTip(e,p.text);
    });
    // Allow card dragging in empty space, but never capture a point click for reordering.
    svg.addEventListener("pointerdown",e=>{if(nearest(e))e.stopPropagation();});
    svg.addEventListener("pointerleave",clear);
    svg.addEventListener("pointercancel",clear);
    svg.addEventListener("click",e=>{
      clear();
      if(!e.detail||e.target.closest(".measured-point,.missing-point,.om-plot-over,.om-plot-point"))return;
      nearest(e)?.el.onclick?.();
    });
  }
  for(const el of host.querySelectorAll(".trend-legend [title]")){
    const title=el.querySelector("title"),text=title?.textContent||el.title;
    if(!text)continue;
    title?.remove();
    el.removeAttribute("title");
    el.setAttribute("aria-label",text);
    el.addEventListener("pointerenter",ev=>showTip(ev,text));
    el.addEventListener("pointerleave",hideTip);
    el.addEventListener("click",hideTip);
    el.addEventListener("focus",()=>{
      const rect=el.getBoundingClientRect();
      showTip({clientX:rect.left,clientY:rect.bottom},text);
    });
    el.addEventListener("blur",hideTip);
  }
}
function trendScope(r){
  return [r.project,r.platform,r.device_model||r.model,r.tier,r.scene];
}
function trendSameScope(rows){
  return new Set(rows.map(r=>JSON.stringify(trendScope(r)))).size===1;
}
function trendHeading(label,legend,unit=""){
  const suffix=unit&&unit.toLowerCase()!==label.toLowerCase()?` <small>${esc(unit)}</small>`:"";
  return `<header class="trend-heading"><h3 class="panel-title" title="${esc(label)}">${esc(label)}${suffix}</h3><div class="trend-legend">${legend}</div></header>`;
}
function trendLegend(value,limit,color="#60d5ff",budgetColor="#fca65a"){
  const budget=limit==null?"":`<span class="trend-budget" style="color:${budgetColor}">${t("预算","Budget")} ${esc(limit)}</span>`;
  return `<span class="trend-key" style="color:${color}">${esc(value)}</span>${budget}`;
}
function trendCard(key,label,legend,plot="",attributes=""){
  return `<section class="panel trend-card" data-trend-item="${esc(key)}" ${attributes}>${trendHeading(label,legend)}${plot}</section>`;
}
function trendPoint(r,value){
  const date=trendDate(r),file=r.original_filename||r.filename;
  return [
    file?t("文件名","File")+" · "+file:t("原文件名未知","Original filename unavailable"),
    t("采集时间","Captured")+" · "+(date?date.full:t("未知","Unknown")),
    t("实测","Measured")+" · "+value,
    r.archiveName&&t("归档文件","Archive")+" · "+r.archiveName,
    r.created&&t("会话创建时间","Session created")+" · "+r.created,
    [...trendScope(r),r.context].filter(Boolean).join(" · ")
  ].filter(Boolean).join("\n");
}
function snapTrendPlot(rows, source){return archiveTrendPlot(rows,source);}
function archiveTrendPlot(rows, source,key=source){
  // A matching budget is optional. Unbudgeted measurements have no limit or verdict.
  const pts=rows.map(r=>r.metrics.find(m=>m.source===source)??{value:r.measurements?.[source]});
  const readings=pts.map(m=>m?.value);
  const label=snapMetricLabel(source);
  if(readings.filter(Number.isFinite).length<2)return trendCard(key,label,trendSingle(rows,readings,fmtBytes));
  const budget=pts[0]?.limit;
  const guide=trendSameScope(rows) && budget>0 && pts.every(m=>m?.limit===budget);
  const max=pts.reduce((v,m)=>Math.max(v,m?.value??0,m?.limit??0),1)*1.14;
  const x=i=>trendX(i,rows.length,90,850);
  const y=v=>146-125*v/max;
  let svg="";
  for(const value of [0,max/2,max]){
    svg+=`<line class="om-plot-grid" x1="90" x2="850" y1="${y(value)}" y2="${y(value)}"/><text x="82" y="${y(value)+4}" text-anchor="end">${fmtBytes(value)}</text>`;
  }
  if(guide)svg+=`<line class="om-plot-guide" x1="90" x2="850" y1="${y(budget)}" y2="${y(budget)}"/>`;
  pts.forEach((m,i)=>{
    if(!Number.isFinite(m?.value))return;
    const prev=pts[i-1],xx=x(i),yy=y(m.value),over=m.status==="fail";
    if(Number.isFinite(prev?.value))svg+=`<line class="om-plot-line" x1="${x(i-1)}" x2="${xx}" y1="${y(prev.value)}" y2="${yy}"/>`;
    const label=trendPoint(rows[i],fmtBytes(m.value)+(m.limit>0?" · "+t("预算 ","Limit ")+fmtBytes(m.limit)+" · Δ "+fmtSignedBytes(m.value-m.limit):""));
    svg+=`<g data-artifact="${esc(rows[i].id)}" tabindex="0" role="button" aria-label="${esc(label)}" class="${over?"om-plot-over":"om-plot-point"}"><title>${esc(label)}</title>
    ${over?`<path d="M${xx} ${yy-7}l7 7 -7 7 -7 -7Z"/>`:`<circle cx="${xx}" cy="${yy}" r="5"/>`}</g>`;
  });
  svg+=trendTicks(rows,x,169);
  return trendCard(key,label,trendLegend(t("实测","Measured"),guide?fmtBytes(budget):null),
    `<div class="om-plot"><svg viewBox="0 0 880 176" aria-label="${esc(label)}">${svg}</svg></div>`);
}

function mountSnapTrends(container,arts){
  const panel=container.querySelector("#snapTrends");
  const cache=new Map();
  let revision=0;
  async function render(){
    const token=++revision;
    const chosen=arts;
    panel.textContent=chosen.length?t("读取快照预算…","Reading snapshot budgets…"):t("没有可用的快照","Select snapshots above");
    if(!chosen.length)return;
    const rows=[],sources=new Set(["resident"]),excluded=[];
    // Decode only checked snapshots, sequentially to bound peak memory.
    for(const a of chosen){
      const id=a.artifact_id;
      if(!cache.has(id))cache.set(id,apiGet("/api/snap/budget?id="+encodeURIComponent(id)).catch(()=>null));
      const b=await cache.get(id);
      if(token!==revision||!panel.isConnected)return;
      const time=Date.parse(b?.captured_at||a.captured_at_utc||"");
      const metrics=[...(b?.metrics||[])];
      const resident=a.payload?.resident_bytes;
      if(!metrics.some(m=>m.source==="resident")&&resident>0)metrics.push({source:"resident",value:resident});
      if(!metrics.length&&!b?.measurements)excluded.push(a.original_filename+" · "+t("缺少实测数据","Missing measurements"));
      rows.push({...b,metrics,id,time,scene:a.scene,filename:a.original_filename});
      for(const m of metrics)if(m.limit>0||m.source==="resident")sources.add(m.source);
    }
    rows.sort(trendByTime);
    panel.innerHTML=`${excluded.map(msg=>`<p>${esc(msg)}</p>`).join("")}
      <div class="trend-grid" id="snapPlots">${[...sources].map(source=>snapTrendPlot(rows,source)).join("")}</div>`;
    mountTrendOrder(panel.querySelector("#snapPlots"),"snap");
    for(const el of panel.querySelectorAll("[data-artifact]")){
      el.onclick=()=>switchModuleView("summary",el.dataset.artifact);
      el.onkeydown=e=>{if(["Enter"," "].includes(e.key)){e.preventDefault();el.onclick();}};
    }
  }
  return render();
}

async function renderSnapArchiveAndGateView(container) {
  const ss = STATE.snap;
  container.innerHTML=`<div data-list></div>
    <details class="panel" data-tools><summary>其他工具 · 预算门禁与三点式检测</summary>
    <button class="chip" id="snapLeak" disabled>三点式切场景检测</button><div id="snapGate"></div></details>`;
  let filteredArts=[];
  const nav=captureListState(ss);
  const records=ss.artifacts.map(a=>({...a,device_model:a.device_model===a.platform||/^[a-z][a-z0-9+.-]*:\/\//i.test(a.device_model||"")?null:a.device_model,
    scene:[a.scene,a.unity_version&&"Unity "+a.unity_version,omBytes(a.raw_size_bytes)].filter(Boolean).join(" · ")}));
  renderCaptureList(container.querySelector("[data-list]"),{
    module:"snap",detail:"summary",nav,records,title:t("Memory Snapshot 采集记录","Memory Snapshot captures"),
    search:t("按场景或文件名过滤","Filter scene/file"),
    headers:["Committed / Resident","Managed / Native",t("可省 / Shells","Savings / Shells")],
    cells:({payload:m={}})=>`<td>${omBytes(m.committed_bytes)} / ${omBytes(m.resident_bytes)}</td>
      <td>${omBytes(m.managed_bytes)} / ${omBytes(m.native_bytes)}</td>
      <td>${omBytes(m.potential_savings_bytes)} · ${omInt(m.leaked_shells_count)} shells</td>`,
    actions:a=>`<button class="chip" data-pin="${esc(a.artifact_id)}" aria-label="置顶" aria-pressed="${!!a.pinned_baseline}">${a.pinned_baseline?"★":"☆"}</button>`,
    onFilter:rows=>{
      filteredArts=rows.filter(a=>a.blob_available);
      container.querySelector("#snapLeak").disabled=filteredArts.length<3;
    }
  });
  const leak=container.querySelector("#snapLeak");

  leak.onclick=()=>{
    [ss.compLeft,ss.compRight,ss.compRet]=filteredArts.slice(0,3).sort(trendCaptureOrder).map(a=>a.artifact_id);
    ss.confirmedLeak=null;
    ss.compareSub="leak3";switchModuleView("compare");
  };
  container.querySelector("[data-tools]").ontoggle=async e=>{
    const gate=container.querySelector("#snapGate");
    if(!e.target.open||gate.childNodes.length||!ss.artifacts.length)return;
    try{
      const budget=await apiGet("/api/budget/default?format=snap");
      if(!gate.isConnected)return;
      gate.innerHTML=renderFormatGatePanelHtml("snap",ss.artifacts,budget);
      runFormatGateEval("snap");
    }catch(err){gate.textContent=err.message;}
  };
}

// ============================================================================
// Format-Exclusive// ============================================================================
// Format-Exclusive Compare View for `.omem` and `.snap` (Never mixes formats!)
// ============================================================================

// Join structural paths only. Snapshot node IDs are payload, never join keys.
function snapJoinPaths(sides, refs){
  const rows=[], keys=new Map();
  for(const [side,nodes] of sides.entries()){
    const anchors=[], signatures=new Map();
    if(refs)for(const r of nodes){
      if(nodes[r.parent]?.kind!=="cycle"||!r.objects.length)continue;
      if(!signatures.has(r.parent))signatures.set(r.parent,[]);
      signatures.get(r.parent).push(JSON.stringify([r.kind,r.label,r.objects.length]));
    }
    for(const [i,r] of nodes.entries()){
      const parent=anchors[r.parent];
      const cycle=signatures.get(i);
      const label=cycle?JSON.stringify(cycle.sort()):r.label;
      // Unreferenced instances remain separate in the detail list for their type.
      const key=JSON.stringify([parent?.id,r.kind,label]);
      let n=r.kind==="instance"?parent:keys.get(key);
      if(!n){
        const name=cycle?t("引用环","Cycle")+" ("+cycle.length+t(" 类"," types")+")":
          (snapRefLabels()[r.kind]||((r.kind==="managed"?"C# ":"")+r.label));
        n={id:rows.length,name,children:[],objects:[],own:[0,0],total:[0,0],counts:[0,0]};
        keys.set(key,n);rows.push(n);parent?.children.push(n);
      }
      anchors.push(n);
      if(r.kind!=="instance"){
        n.total[side]+=r.total;
        n.counts[side]+=r.count;
      }
      n.own[side]+=r.self_bytes;
      for(const o of r.objects)n.objects.push({...o,side});
    }
  }
  for(const n of rows){
    n.sub=n.total.map((v,i)=>v-n.own[i]);
    [n.bytes_a,n.bytes_b]=n.total;
    [n.count_a,n.count_b]=n.counts;
    n.delta_bytes=n.bytes_b-n.bytes_a;
    n.delta_count=n.count_b-n.count_a;
    n.status=t("支配路径","Dominator path");
  }
  return rows;
}

function snapNativeDiff(sides){
  const map=new Map();
  for(const [side,d] of sides.entries()){
    // Root IDs and region indices are snapshot-local. Only compare a named
    // allocator if it identifies a unique summary on each side.
    const names=new Map();
    for(const g of d.groups)names.set(g.name,(names.get(g.name)||0)+1);
    for(const [index,g] of d.groups.entries()){
      const comparable=d.mode==="records"||(d.mode==="allocators"&&g.name&&names.get(g.name)===1);
      const key=JSON.stringify([d.mode,g.source,g.name,comparable?null:[side,index]]);
      if(!map.has(key))map.set(key,{name:g.name||t("分类未解析","Unknown"),source:g.source||d.mode,total:[null,null],objects:[],counts:[null,null]});
      const row=map.get(key);
      row.summary=d.mode!=="records";
      row.total[side]=g.bytes;
      if(g.records){
        row.counts[side]=g.records.length;
        for(const obj of g.records)row.objects.push({...obj,side,stack:d.stacks[obj.site]});
      }
    }
  }
  return [...map.values()].sort((a,b)=>Math.max(...b.total)-Math.max(...a.total));
}

function snapDiffViews(){
  const block=(id,name,body)=>`<section class="panel" id="${id}"><h3 class="panel-title">${name}</h3>${body}
    <div class="snap-list-title"></div><div class="om-virtual om-self-virtual snap-diff-items" hidden></div></section>`;
  return `<div class="om-split snap-split" id="snapDiffViews"><div class="om-lens">
    ${block("snapDomDiff",t("二维支配图 · 保留大小","Dominator map · retained size"),`
      <p>${t("按支配路径和类型分组。面积为变化绝对值，红增绿减。","Grouped by dominator path and type. Area shows absolute change, red increases and green decreases.")}</p>
      <div class="crumb-bar"><div id="snapDomPath"></div><button class="chip" id="snapDomReset">↺ Root</button></div>
      <canvas class="viz" height="310"></canvas><select aria-label="${t("支配分组","Dominator group")}" style="max-width:100%"></select>`)}
    ${block("snapRefDiff",t("引用链聚合","Reference rollup"),`
      <p>${t("按类型路径对齐。每列显示 B 与变化量 Δ（B−A），悬停查看 A。下方仅列 Self 实例，不跨快照配对。","Aligned by type path. B and Δ (B−A) shown, hover for A. Self instances only, never paired across captures.")}</p>
      <div class="om-virtual snap-diff-paths"></div>`)}
    ${block("snapAllocDiff",t("Native 分配","Native allocations"),`
      <p class="snap-native-coverage"></p><div class="om-virtual snap-native-groups"></div>`)}
  </div>
  <aside class="panel om-inspector"><div class="panel-hdr"><h3 class="panel-title">${t("详情","Inspector")}</h3><button class="chip" id="snapInspectorToggle" aria-controls="snapObjectDetail"></button></div><div id="snapObjectDetail"></div></aside></div>`;
}

async function mountSnapDiff(split,ids,unchanged){
  const inspector=snapInspector(split,ids[0]);
  const remember=snapAnalysisTabs(split,inspector);
  const sides=["A","B"];
  const load=name=>Promise.all(ids.map(id=>apiGet(`/api/snap/${name}?id=${encodeURIComponent(id)}`)));
  const refs=await load("references");
  if(!split.isConnected)return;
  const indexes=refs.map(nodes=>{
    const map=new Map();
    for(const n of nodes)for(const o of n.objects){
      map.set(o.id,o);
      for(const shell of o.shells)map.set(shell.id,o);
    }
    return map;
  });
  const fmt=v=>Number.isFinite(v)?fmtBytes(v):"—";
  const delta=([a,b])=>a==null||b==null?"—":fmtSignedBytes(b-a);
  const summary=([a,b])=>`A ${fmt(a)} · B ${fmt(b)} · B−A ${delta([a,b])}`;
  const same=n=>n.total[0]===n.total[1]&&n.counts[0]===n.counts[1];
  let selected=null, redraw=null;
  function list(panel,n,native=false){
    const host=panel.querySelector(".snap-diff-items");
    const title=panel.querySelector(".snap-list-title");
    const objects=n.objects;
    const isRef=panel.id==="snapRefDiff";
    title.textContent=n.name+" · "+summary(n.total)+" · "+(native&&n.summary
      ?t("仅汇总，未采逐笔","Summary only, no individual records")
      :(native?t("分配记录","Records"):isRef?"Self":t("当前层对象","Direct objects"))+" ("+objects.length+")");
    panel.restoreSelection=null;
    if(!objects.length)remember(panel,()=>{selected=null;redraw?.();redraw=null;inspector.show(null);});
    host.hidden=!objects.length;
    if(!objects.length)return;
    let sort={key:"bytes",asc:false};
    const columns=[
      {key:"side",title:"A/B",fr:"56px",cell:o=>sides[o.side]},
      {key:"id",title:native?"Record":"Node",fr:"78px",cell:o=>"#"+o.id},
      {key:native?"address":"name",title:native?t("地址 / 区域","Address / region"):t("对象","Object"),fr:"minmax(192px,3fr)",
        cell:o=>{const text=native?[o.address,o.root,o.region].filter(Boolean).join(" · "):o.name;return `<button class="om-link" title="${esc(text)}">${esc(text)}</button>`;}},
      {key:"bytes",title:native?"Size":isRef?"Self":"Shallow",fr:"110px",cell:o=>fmt(o.bytes)}
    ];
    function select(o){
      selected=o;redraw?.();
      if(native)inspector.record(sides[o.side],o);
      else inspector.fromSide(ids[o.side],sides[o.side],indexes[o.side],o.id);
    }
    function paint(){
      omSortRows(objects,sort,(o,k)=>o[k],(a,b)=>a.side-b.side||a.id-b.id);
      const painter=omWindow(host,columns,objects,{sort,selected:o=>o===selected,onClick:o=>remember(panel,()=>{select(o);redraw=painter.draw;painter.draw();}),
        onSort:k=>{sort={key:k,asc:k===sort.key?!sort.asc:true};paint();}});
      if(objects.includes(selected))redraw=painter.draw;
    }
    paint();
    const first=objects[0];
    remember(panel,()=>{select(first);paint();});
  }

  const refPanel=split.querySelector("#snapRefDiff"), tree=refPanel.querySelector(".snap-diff-paths");
  const paths=snapJoinPaths(refs,true);
  for(let i=paths.length-1;i>=0;i--){
    const n=paths[i];
    n.visible=unchanged||!same(n)||n.own[0]!==n.own[1]||n.children.some(c=>c.visible);
  }
  const open=new Set([0]);
  let chosen=null, sort={key:"total",asc:false};
  const pair=k=>n=>{
    const [a,b]=n[k], count=k==="counts";
    const value=count?omInt:fmt;
    const change=Number.isFinite(a)&&Number.isFinite(b)?b-a:null;
    const sign=change>0?"up":change<0?"down":"flat";
    const difference=change==null?"—":count?omSigned(change):fmtSignedBytes(change);
    return `<span class="snap-pair" title="A ${value(a)} · B ${value(b)} · B−A ${difference}">
      <span>${value(b)}</span><span class="${sign}">${difference}</span></span>`;
  };
  const cols=[
    {key:"name",title:t("引用路径","Reference path"),fr:"minmax(210px,2fr)",cell:n=>{
      const expanded=open.has(n.id);
      return `<span class="om-tree-label" style="padding-left:${n.depth*15}px">
        ${n.children.some(c=>c.visible)?`<button class="om-toggle" aria-expanded="${expanded}" aria-label="${expanded?t("折叠","Collapse"):t("展开","Expand")} ${esc(n.name)}">${expanded?"▾":"▸"}</button>`:'<span class="om-toggle"></span>'}
        <button class="om-link" title="${esc(n.name)}">${esc(n.name)}</button></span>`;
    }},
    ...[["own","Self"],["sub","Children"],["total","Total"],["counts",t("总对象","Count")]]
      .map(([key,title])=>({key,title:title+"  B / Δ",fr:key==="counts"?"138px":"minmax(182px,1fr)",cell:pair(key)}))
  ];
  function draw(){
    const rows=[], stack=[paths[0]];
    paths[0].depth=0;
    while(stack.length){
      const n=stack.pop();rows.push(n);
      if(!open.has(n.id))continue;
      const kids=n.children.filter(c=>c.visible);
      omSortRows(kids,sort,(v,k)=>k==="name"?v.name:v[k][1]-v[k][0],(a,b)=>a.id-b.id);
      for(let i=kids.length-1;i>=0;i--){kids[i].depth=n.depth+1;stack.push(kids[i]);}
    }
    omWindow(tree,cols,rows,{tree:n=>({key:n.id,name:n.name,open:open.has(n.id),kids:n.children.some(c=>c.visible)}),scroll:tree.scrollTop,sort,selected:n=>n===chosen,
      onSort:k=>{sort={key:k,asc:k===sort.key?!sort.asc:false};draw();},
      onClick:(n,e)=>{
        if(e.target.closest(".om-toggle")){if(open.has(n.id))open.delete(n.id);else open.add(n.id);}
        else{chosen=n;list(refPanel,n);}
        draw();
      }});
  }
  draw();
  async function mapView(){
    const rows=snapJoinPaths(await load("dominators"),false);
    if(!split.isConnected)return;
    for(let i=rows.length-1;i>=0;i--){
      const n=rows[i];
      n.children=n.children.filter(c=>unchanged||!same(c)||c.children.length||c.own[0]!==c.own[1]);
    }
    const panel=split.querySelector("#snapDomDiff"),select=panel.querySelector("select");
    function update(n){
      const choices=[n,...n.children].sort((a,b)=>Math.abs(b.delta_bytes)-Math.abs(a.delta_bytes));
      select.innerHTML=choices.map(c=>`<option value="${c.id}" ${c===n?"selected":""}>${esc(c.name)} · ${summary(c.total)}</option>`).join("");
      list(panel,n);
    }
    select.onchange=()=>list(panel,rows[Number(select.value)]);
    split.redraw=mountTreemapCanvas(panel.querySelector("canvas"),rows[0],true,panel.querySelector("#snapDomPath"),panel.querySelector("#snapDomReset"),update,update);
    update(rows[0]);
  }
  async function allocations(){
    const panel=split.querySelector("#snapAllocDiff"),d=await load("allocations");
    if(!panel.isConnected)return;
    const groups=snapNativeDiff(d).filter(n=>unchanged||!same(n));
    const coverage={records:"NativeAllocations.Size",roots:"NativeRootReferences.AccumulatedSize",regions:"NativeMemoryRegions.AddressSize",allocators:"Allocator.UsedSize",missing:"—"};
    panel.querySelector(".snap-native-coverage").textContent=d.map((v,i)=>sides[i]+" · "+coverage[v.mode]+(v.mode==="records"?"":t("（未采逐笔）"," (no records)"))).join(" / ");
    const host=panel.querySelector(".snap-native-groups");
    let active=null;
    const painter=omWindow(host,[
      {title:t("分配分类","Allocation group"),fr:"minmax(180px,2fr)",cell:n=>`<button class="om-link" title="${esc(n.name)}">${esc(n.name)} · ${esc(n.source)}</button>`},
      ...sides.map((s,i)=>({title:s,fr:"135px",cell:n=>fmt(n.total[i])+(n.counts[i]!=null?" ("+omInt(n.counts[i])+")":"")})),
      {title:"B−A",cell:n=>delta(n.total)}
    ],groups,{sort:{key:null},selected:n=>active===n,onClick:n=>{active=n;painter.draw();list(panel,n,true);}});
  }
  await Promise.all([mapView(),allocations()]);
}
async function snapCompareHeader(left,right,warnings){
  const [a,b]=await Promise.all([left,right].map(async id=>{
    const [ov,budget]=await Promise.all([
      apiGet("/api/snap/overview?id="+encodeURIComponent(id)),
      apiGet("/api/snap/budget?id="+encodeURIComponent(id)).catch(()=>null)
    ]);
    const s=ov.summary;
    return {budget,s,meta:ov.metadata,resident:s.total_resident>0?s.total_resident:null};
  }));
  const signature=r=>JSON.stringify([r?.project,r?.platform,r?.tier,r?.cap,r?.metrics?.map(m=>[m.source,m.limit,m.weight])]);
  const scoreComparable=signature(a.budget)===signature(b.budget);
  function card(label,values,unit){
    const format=(v,delta=false)=>!Number.isFinite(v)?"—":(delta&&v>0?"+":"")+
      (unit==="MiB"?(v/1048576).toFixed(2)+" MiB":omInt(v)+(unit==="score"&&!delta?"/100":""));
    const line=(which,v)=>`<div><small>${which}</small><b>${v}</b></div>`;
    const content=["A","B","B−A"].map((name,i)=>line(name,values.map(([x,y])=>{
      if(i<2)return format(i===0?x:y);
      if(!Number.isFinite(x)||!Number.isFinite(y)||(unit==="score"&&!scoreComparable))return "—";
      return format(y-x,true);
    }).join(" / "))).join("");
    return `<div class="kpi snap-delta"><div class="lbl">${esc(label)}</div>${content}</div>`;
  }
  const labels=new Set([...a.s.categories,...b.s.categories].map(c=>c.category));
  const cat=(v,key)=>v.resident==null?null:v.s.categories.find(c=>c.category===key)?.resident_bytes;
  return `<div class="kpis">
    ${card(t("预算健康分","Budget health"),[[a.budget?.score,b.budget?.score]],"score")}
    ${card(t("快照统计驻留总量","Snapshot resident total"),[[a.resident,b.resident]],"MiB")}
    ${card(t("虚拟内存段","VM regions"),[[a.meta.system_regions_count,b.meta.system_regions_count]])}
    ${card("Native / Managed Objects",[[a.meta.native_objects_count,b.meta.native_objects_count],[a.meta.managed_objects_count,b.meta.managed_objects_count]])}
    ${card("Leaked Shells / Duplicates",[[a.s.leaked_shells_count,b.s.leaked_shells_count],[a.s.duplicate_groups_count,b.s.duplicate_groups_count]])}
    </div><div class="kpis">${[...labels].map(k=>card(k+t(" · 驻留"," · Resident"),[[cat(a,k),cat(b,k)]],"MiB")).join("")}</div>
    ${warnings.length?`<details class="panel" id="snapCompareWarnings"><summary style="color:#facc15;cursor:pointer">⚠ ${t("提示","Notes")} (${warnings.length})</summary>
    ${warnings.map(w=>`<p>${esc(localizeBackendText(w))}</p>`).join("")}</details>`:""}`;
}

async function renderMemoryFormatCompareView(container, fmt) {
  const ms = STATE[fmt];
  const arts = ms.artifacts.filter(a => a.blob_available);
  if (!arts.length) {
    container.innerHTML = `<div class="panel">${t(`暂无可用于对比的 .${fmt} 原始包。`, `No .${fmt} blobs available.`)}</div>`;
    return;
  }
  const other=id=>(arts.find(a=>a.artifact_id!==id)||arts[0]).artifact_id;
  if (!arts.some(a => a.artifact_id === ms.compLeft)) ms.compLeft = other(ms.compRight);
  if (!arts.some(a => a.artifact_id === ms.compRight)) ms.compRight = other(ms.compLeft);
  if (!arts.some(a => a.artifact_id === ms.compRet)) ms.compRet = arts[Math.min(2, arts.length - 1)].artifact_id;

  const fmtLabel = fmt === "omem" ? "Object Memory (.omem)" : "Memory Snapshot (.snap)";
  const snapDiff=fmt==="snap"&&ms.compareSub==="diff";
  let html = snapDiff?"":`
    <div class="panel">
      <div class="panel-hdr">
        <div class="subtabs">
          <button class="${ms.compareSub === 'diff' ? 'active' : ''}" onclick="STATE['${fmt}'].compareSub='diff';syncHash();renderApp()">📊 1. ${fmtLabel} ${t("A vs B 净变化对比", "A vs B Diff")}</button>
          <button class="${ms.compareSub === 'leak3' ? 'active' : ''}" onclick="STATE['${fmt}'].compareSub='leak3';syncHash();renderApp()">🧪 2. A &rarr; B &rarr; A' ${t("三点式切场景卸载残留检测", "3-Point Scene Unload Leak")}</button>
        </div>
      </div>`;

  if (ms.compareSub === "diff") {
    container.innerHTML=archiveBack()+'<div id="fmtCompBox"></div>';
    const targetBox=container.querySelector("#fmtCompBox");
    if(ms.compLeft===ms.compRight){
      targetBox.textContent=t("请选择两份不同的快照","Choose two different snapshots");
      return;
    }
    if(fmt==="snap")syncHash();
    const res = await apiGet(`/api/compare/memory?left=${encodeURIComponent(ms.compLeft)}&right=${encodeURIComponent(ms.compRight)}&unchanged=${ms.compShowUnchanged ? '1' : '0'}`);
    const tm = res.diff_treemap, df = res.diff;
    const tmChildren = tm.children || [];
    const snapHeader=snapDiff?await snapCompareHeader(ms.compLeft,ms.compRight,df.warnings||[]):"";
    if(!targetBox.isConnected)return;
    const warnings = (df.warnings || []).map(w => `<div class="warn-banner">⚠ ${esc(localizeBackendText(w))}</div>`).join("");
    const catRows = (df.categories || []).map(c => `<tr><td><strong>${esc(c.category)}</strong></td><td style="white-space:nowrap">${fmtBytes(c.bytes_a)}</td><td style="white-space:nowrap">${fmtBytes(c.bytes_b)}</td><td style="white-space:nowrap;color:${c.delta_bytes > 0 ? '#ef4444' : (c.delta_bytes < 0 ? '#22c55e' : '#94a3b8')};font-weight:700">${fmtSignedBytes(c.delta_bytes)}</td></tr>`).join("");
    if(snapDiff){
      targetBox.innerHTML=snapHeader+`
      ${catRows ? `<div class="panel" data-snap-ledger><h3 class="panel-title" style="margin-bottom:8px">${t("五大内存域净变化账本", "Category Deltas")}${snapDiff?" · Committed":""}</h3>
        <table class="data"><thead><tr><th>Category</th><th>Baseline A</th><th>Target B</th><th>Delta (B - A)</th></tr></thead><tbody>${catRows}</tbody></table></div>` : ""}
      ${snapDiffViews()}`;
      const split=targetBox.querySelector("#snapDiffViews");
      try{await mountSnapDiff(split,[ms.compLeft,ms.compRight],ms.compShowUnchanged);}
      catch(err){if(split.isConnected){const msg=document.createElement("p");msg.textContent=err.message;split.before(msg);}}
      return;
    }
    const newObjs = fmt === "snap"
      ? (df.new_native_objects || []).slice(0, 25).map(o => `<tr class="clickable" onclick="STATE.snap.activeId=${eventValue(ms.compRight)};STATE.snap.query='id:${o[0]}';STATE.snap.mergeTarget='id:${o[0]}';STATE.snap.offset=0;STATE.snap.selectedNode=null;switchModuleView('query')"><td><code>id:${o[0]}</code></td><td>${esc(o[1])}</td><td>${esc(o[2])}</td><td style="white-space:nowrap"><strong>${fmtBytes(o[3])}</strong></td></tr>`).join("")
      : (df.new_objects || []).slice(0, 25).map(o => `<tr class="clickable" onclick="STATE.omem.activeId=${eventValue(ms.compRight)};STATE.omem.mode='search';STATE.omem.classFilter='';STATE.omem.rootFilter='';STATE.omem.search=${eventValue(o.name || o.class_name)};STATE.omem.offset=0;STATE.omem.selectedIdx=null;switchModuleView('analyze')"><td><code>id:${o.instance_id}</code></td><td>${esc(o.class_name)}</td><td>${esc(o.name)}</td><td style="white-space:nowrap"><strong>${fmtBytes(o.bytes)}</strong></td></tr>`).join("");

    const jumpDiffTypeToB = (typeName, countB) => {
      const rawType = String(typeName || "");
      const cleanType = rawType.replace(/^(Native::|Managed::)/, "");
      const targetArt = (countB === 0 && ms.compLeft) ? ms.compLeft : ms.compRight;
      if (fmt === "snap") {
        STATE.snap.activeId = targetArt;
        STATE.snap.query = `type:="${rawType}"`;
        STATE.snap.mergeTarget = STATE.snap.query;
        STATE.snap.offset = 0;
        STATE.snap.selectedNode = null;
        switchModuleView("query");
      } else {
        STATE.omem.activeId = targetArt;
        STATE.omem.mode = "search";
        STATE.omem.classFilter = cleanType;
        STATE.omem.rootFilter = "";
        STATE.omem.search = "";
        STATE.omem.offset = 0;
        STATE.omem.selectedIdx = null;
        switchModuleView("analyze");
      }
    };
    window.__jumpDiffTypeToB = jumpDiffTypeToB;

    targetBox.innerHTML = (snapDiff?snapHeader:`
      ${warnings}
      <div class="kpis">
        <div class="kpi"><div class="lbl">Baseline A (.${fmt})</div><div class="val">${fmtBytes(tm.bytes_a)}</div></div>
        <div class="kpi"><div class="lbl">Target B (.${fmt})</div><div class="val">${fmtBytes(tm.bytes_b)}</div></div>
        <div class="kpi"><div class="lbl">Net Memory Delta</div><div class="val" style="color:${tm.delta_bytes > 0 ? '#ef4444' : (tm.delta_bytes < 0 ? '#22c55e' : '#94a3b8')}">${fmtSignedBytes(tm.delta_bytes)}</div></div>
      </div>
    `)+`
      ${catRows ? `<div class="panel"><h3 class="panel-title" style="margin-bottom:8px">${t("五大内存域净变化账本", "Category Deltas")}${snapDiff?" · Committed":""}</h3>
        <table class="data"><thead><tr><th>Category</th><th>Baseline A</th><th>Target B</th><th>Delta (B - A)</th></tr></thead><tbody>${catRows}</tbody></table></div>` : ""}
      <div class="grid-2">
        <div class="panel">
          <h3 class="panel-title" style="margin-bottom:8px">${t("二维红绿差分树图 (面积=|变化量|, 红=增长, 绿=缩减)", "2D Differential Treemap (Red=Growth, Green=Shrinkage)")}</h3>
          <div class="crumb-bar"><div id="memDiffCrumbs"></div><button class="btn" id="memDiffReset">↺ Root</button></div>
          <canvas id="cvMemDiffTree" class="viz" height="340"></canvas>
        </div>
        <div class="panel"><h3 class="panel-title" style="margin-bottom:8px">${t("按类型净变化排行 (点击跳转 Target B 检视)", "Type / Class Deltas (Click to inspect in Target B)")} (${tmChildren.length})</h3>
          <div class="scroll-box" style="max-height:375px"><table class="data"><thead><tr><th>Type / Class</th><th>Status</th><th>Count (A&rarr;B)</th><th>Delta Bytes</th></tr></thead><tbody>
            ${tmChildren.map(c => `<tr class="clickable" onclick="window.__jumpDiffTypeToB(${eventValue(c.name)},${c.count_b})"><td><code class="cell-trunc" style="max-width:210px" title="${esc(c.name)}">${esc(c.name)}</code></td><td>${esc(c.status)}</td><td style="white-space:nowrap">${c.count_a}&rarr;${c.count_b} (${c.delta_count >= 0 ? '+' : ''}${c.delta_count})</td><td style="white-space:nowrap;color:${c.delta_bytes > 0 ? '#ef4444' : (c.delta_bytes < 0 ? '#22c55e' : '#94a3b8')};font-weight:700">${fmtSignedBytes(c.delta_bytes)}</td></tr>`).join("") || `<tr><td colspan="4" style="text-align:center;color:#22c55e;padding:24px">${t("两份快照完全一致（0 差异，可勾选 Show Unchanged 查看全部未变化项）", "Zero differences between A and B (check Show Unchanged to list identical types)")}</td></tr>`}
          </tbody></table></div>
        </div>
      </div>
      ${newObjs ? `<div class="panel"><h3 class="panel-title" style="margin-bottom:8px">${t("Target B 中新分配驻留的最大对象 Top 25", "Top Newly Allocated Objects in Target B")}</h3>
        <div class="scroll-box" style="max-height:240px"><table class="data"><thead><tr><th>InstanceID</th><th>Type</th><th>Name</th><th>Size</th></tr></thead><tbody>${newObjs}</tbody></table></div></div>` : ""}`;
    mountTreemapCanvas(document.getElementById("cvMemDiffTree"), tm, true, document.getElementById("memDiffCrumbs"), document.getElementById("memDiffReset"), node => {
      if (node && node.name && node.status !== "Root") jumpDiffTypeToB(node.name, node.count_b);
    });
  } else {
    html += `
      <div class="chip-row" style="gap:10px">
        <label>1. Enter A (${t("进场前基线", "Before")}):</label>
        <select id="selLA" onchange="STATE['${fmt}'].compLeft=this.value;renderApp()">${arts.map(a => `<option value="${esc(a.artifact_id)}" ${a.artifact_id === ms.compLeft ? "selected" : ""}>${esc(a.original_filename)} (${esc(a.scene)})</option>`).join("")}</select>
        <label>2. Peak B (${t("高峰期", "Peak")}):</label>
        <select id="selLB" onchange="STATE['${fmt}'].compRight=this.value;renderApp()">${arts.map(a => `<option value="${esc(a.artifact_id)}" ${a.artifact_id === ms.compRight ? "selected" : ""}>${esc(a.original_filename)} (${esc(a.scene)})</option>`).join("")}</select>
        <label>3. Return A' (${t("退场卸载后", "Returned")}):</label>
        <select id="selLAP" onchange="STATE['${fmt}'].compRet=this.value;renderApp()">${arts.map(a => `<option value="${esc(a.artifact_id)}" ${a.artifact_id === ms.compRet ? "selected" : ""}>${esc(a.original_filename)} (${esc(a.scene)})</option>`).join("")}</select>
        <button class="btn btn-primary" onclick="STATE['${fmt}'].compLeft=document.getElementById('selLA').value;STATE['${fmt}'].compRight=document.getElementById('selLB').value;STATE['${fmt}'].compRet=document.getElementById('selLAP').value;renderApp()">${t("检测切场景泄漏", "Check Scene Leaks")}</button>
      </div></div><div id="fmtCompBox"></div>`;
    container.innerHTML = html;

    const picks=["compLeft","compRight","compRet"], ids=picks.map(k=>ms[k]);
    const box=container.querySelector("#fmtCompBox");
    const inputs=["selLA","selLB","selLAP"].map(id=>container.querySelector("#"+id));
    inputs.forEach((input,i)=>input.onchange=()=>{
      ms[picks[i]]=input.value;ms.confirmedLeak=null;syncHash();renderApp();
    });
    const run=inputs[2].parentElement.querySelector("button");
    const times=ids.map(id=>Date.parse(arts.find(a=>a.artifact_id===id)?.captured_at_utc||""));
    const invalid=new Set(ids).size!==3 || times.some((time,i)=>times.slice(0,i).some(prev=>prev>time));
    run.disabled=invalid;
    run.onclick=()=>{ms.confirmedLeak=JSON.stringify(ids);syncHash();renderApp();};
    if(invalid||ms.confirmedLeak!==JSON.stringify(ids)){
      box.textContent=invalid?t("请按时间顺序选择三份不同的记录","Choose three distinct captures in chronological order"):
        t("请确认三份记录依次对应进场前、高峰和退场后，再点击检测。缺少时间时请手动核对顺序。","Verify the before, peak and return phases, then run the check. Verify missing times manually.");
      return;
    }
    const rep = await apiGet(`/api/compare/leak-check?enter=${encodeURIComponent(ms.compLeft)}&peak=${encodeURIComponent(ms.compRight)}&ret=${encodeURIComponent(ms.compRet)}`);
    container.querySelector("#fmtCompBox").innerHTML = `
      <div class="kpis">
        <div class="kpi"><div class="lbl">A &rarr; B &rarr; A' Watermark</div><div class="val" style="font-size:15px">${fmtBytes(rep.bytes_enter_a)} &rarr; ${fmtBytes(rep.bytes_peak_b)} &rarr; ${fmtBytes(rep.bytes_return_a_prime)}</div><div class="sub">Net A'-A: ${fmtSignedBytes(rep.net_unreclaimed_bytes)}</div></div>
        <div class="kpi"><div class="lbl">(B \\ A) &cap; (A' \\ A) ${t("确认残留对象", "Leaked Objects")}</div><div class="val" style="color:${rep.persistent_leaked_objects_count > 0 ? '#ef4444' : '#22c55e'}">${rep.persistent_leaked_objects_count}</div><div class="sub">${fmtBytes(rep.persistent_leaked_objects_bytes)} leaked</div></div>
      </div>
      <div class="grid-2">
        <div class="panel"><h3 class="panel-title" style="margin-bottom:8px">${t("切场景未释放实例清单及当前根保留链", "Persistent Leaked Objects & Root Retainers")}</h3>
          <div class="scroll-box" style="max-height:380px"><table class="data"><thead><tr><th>ID</th><th>Class &amp; Name</th><th>Size</th><th>Why Retained in A'</th></tr></thead><tbody>
            ${rep.leaked_objects.map(o => `<tr class="clickable" onclick="jumpFromLeakCheckToReturn('${fmt}',${eventValue(ms.compRet)},${eventValue(o.name || o.class_name)})"><td style="white-space:nowrap"><code>${esc(o.identifier)}</code></td><td><strong>${esc(o.class_name)}</strong> "${esc(o.name)}"</td><td style="white-space:nowrap">${fmtBytes(o.bytes)}</td><td><code style="color:#fcd34d">${esc(o.retention_path)}</code></td></tr>`).join("") || `<tr><td colspan="4" style="color:#22c55e">Zero persistent instance leaks detected!</td></tr>`}
          </tbody></table></div>
        </div>
        <div class="panel"><h3 class="panel-title" style="margin-bottom:8px">${t("按类型统计的三阶段残留增量", "Residual Type Watermarks (B > A & A' > A)")}</h3>
          <div class="scroll-box" style="max-height:380px"><table class="data"><thead><tr><th>Class</th><th>Count (A&rarr;B&rarr;A')</th><th>Residual Bytes</th></tr></thead><tbody>
            ${rep.residual_type_groups.map(g => `<tr><td><code>${esc(g.class_name)}</code></td><td style="white-space:nowrap">${g.count_enter_a} &rarr; ${g.count_peak_b} &rarr; ${g.count_return_a_prime} (+${g.leaked_residual_count})</td><td style="white-space:nowrap;color:#ef4444;font-weight:700">+${fmtBytes(g.leaked_residual_bytes)}</td></tr>`).join("") || `<tr><td colspan="3" style="color:var(--muted)">No residual type growth</td></tr>`}
          </tbody></table></div>
        </div>
      </div>`;
  }
}

function jumpFromLeakCheckToReturn(fmt, retArtId, objName) {
  const safeName = String(objName || "").replace(/"/g, "");
  if (fmt === "snap") {
    STATE.snap.activeId = retArtId;
    STATE.snap.query = `name:"${safeName}"`;
    STATE.snap.mergeTarget = STATE.snap.query;
    STATE.snap.offset = 0;
    STATE.snap.selectedNode = null;
    switchModuleView("query");
  } else {
    STATE.omem.activeId = retArtId;
    STATE.omem.mode = "search";
    STATE.omem.classFilter = "";
    STATE.omem.rootFilter = "";
    STATE.omem.search = objName;
    STATE.omem.offset = 0;
    STATE.omem.selectedIdx = null;
    switchModuleView("analyze");
  }
}

// ============================================================================
// Per-Format CI Budget Gate Helper
// ============================================================================

function renderFormatGatePanelHtml(fmt, artifacts, defaultBudget) {
  const pinnedArt = artifacts.find(a => a.pinned_baseline && a.artifact_id !== artifacts[0]?.artifact_id) || artifacts[1];
  return `
    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title">🛡 .${fmt} CI ${t("专属性能预算门禁 (unity-profiler gate)", "Performance Budget Gate")}</h3>
        <div class="chip-row">
          <button class="btn" onclick="copyGateMarkdown(this)">📋 ${t("复制 PR Markdown", "Copy Markdown")}</button>
          <button class="btn btn-primary" onclick="runFormatGateEval('${fmt}')">${t("执行校验", "Evaluate")}</button>
        </div>
      </div>
      <div class="chip-row" style="margin-bottom:8px">
        <label>Target:</label>
        <select id="gateTarget_${fmt}" onchange="runFormatGateEval('${fmt}')">${artifacts.map(a => `<option value="${esc(a.artifact_id)}">${esc(a.original_filename)} (${esc(a.scene)})</option>`).join("")}</select>
        <label>Baseline:</label>
        <select id="gateBase_${fmt}" onchange="runFormatGateEval('${fmt}')"><option value="">(None)</option>${artifacts.map(a => `<option value="${esc(a.artifact_id)}" ${pinnedArt && a.artifact_id === pinnedArt.artifact_id ? "selected" : ""}>${esc(a.original_filename)} (${esc(a.scene)})</option>`).join("")}</select>
      </div>
      <textarea id="gateBudget_${fmt}" rows="6" style="width:100%;font-family:monospace;font-size:11.5px">${esc(JSON.stringify(defaultBudget, null, 2))}</textarea>
      <div id="gateResult_${fmt}" style="margin-top:10px"></div>
    </div>`;
}

async function runFormatGateEval(fmt) {
  const target = document.getElementById(`gateTarget_${fmt}`)?.value;
  const box = document.getElementById(`gateResult_${fmt}`);
  if (!target || !box) return;
  try {
    const base = document.getElementById(`gateBase_${fmt}`)?.value || null;
    const budget = JSON.parse(document.getElementById(`gateBudget_${fmt}`).value);
    const res = await apiPost("/api/gate/artifact", {
      artifact_id: target,
      baseline_artifact_id: base === target ? null : base,
      format: fmt,
      budget,
    });
    window.__lastGateMd = res.markdown;
    const ev = res.evaluation;
    box.innerHTML = `
      <div style="margin-bottom:6px"><span class="badge ${ev.passed ? 'b-ok' : 'b-crit'}">${ev.passed ? "✅ GATE PASSED" : "❌ GATE FAILED"} (${ev.total_checks - ev.failed_checks}/${ev.total_checks})</span></div>
      <div class="scroll-box" style="max-height:170px"><table class="data"><thead><tr><th>Pass</th><th>Rule</th><th>Actual</th><th>Budget</th></tr></thead><tbody>
        ${ev.checks.map(c => `<tr><td>${c.passed ? "✅" : "❌"}</td><td><code>${esc(c.rule_name)}</code></td><td style="white-space:nowrap"><strong>${esc(c.actual)}</strong></td><td style="white-space:nowrap">${esc(c.threshold)}</td></tr>`).join("")}
      </tbody></table></div>`;
  } catch (e) {
    box.innerHTML = `<div class="warn-banner">⚠ ${esc(e.message)}</div>`;
  }
}

function copyGateMarkdown(btn) {
  if (window.__lastGateMd && navigator.clipboard) {
    navigator.clipboard.writeText(window.__lastGateMd).then(() => {
      if (btn) {
        const prev = btn.textContent;
        btn.textContent = t("✅ 已复制 Markdown", "✅ Copied!");
        setTimeout(() => { btn.textContent = prev; }, 1400);
      }
    }).catch(() => {});
  }
}

// ============================================================================
// Module-Exclusive Live Capture & Single-Format Import Modal
// ============================================================================

async function openCaptureModal(fmtOverride) {
  const fmt = fmtOverride || STATE.module;
  if(STATE[fmt]?.cpuSource)return platformModal(fmt);
  if(fmt==="native"||fmt==="android")return openStackCapture(fmt);
  if (fmt !== STATE.module) {
    STATE.module = fmt;
    updateHeaderChrome();
  }
  document.getElementById("captureModal").style.display = "flex";
  STATE.captureModalTab="live";
  renderCaptureModalContent();
  if(fmt==="alt")await reloadLiveAgents();
  else await scanUnityDevices();
}

async function reloadLiveAgents(){
  const status=document.getElementById("capModalStatus");
  status.textContent=t("正在读取 SDK 进程…","Finding SDK processes…");
  try{
    await refreshLifetimeSessions();
    if(status.isConnected&&STATE.module==="alt"){
      const scene=document.getElementById("capAltScene").value;
      const marker=document.getElementById("capAltMarker").value;
      renderCaptureModalContent();
      document.getElementById("capAltScene").value=scene;
      document.getElementById("capAltMarker").value=marker;
    }
  }catch(e){status.textContent=e.message;}
}

function closeCaptureModal() {
  document.getElementById("captureModal").style.display = "none";
}

function updateCaptureEndpoint(value){
  const input=document.getElementById("capEndpoint");
  input.value=value;
  document.getElementById("capIosNote").hidden=!value.trim().startsWith("ios:");
  const refs=document.getElementById("capOmemRefs");
  const button=document.querySelector('#captureModalBody button[onclick^="submitLiveDeviceCapture"]');
  button.disabled=!value.trim()||!!input.dataset.scanning||!!input.dataset.running;
  if(refs){
    const block=STATE.discoveredDevices?.find(d=>d.endpoint===value.trim())?.omem_block;
    const affected=!!block;
    refs.disabled=affected;
    if(affected)button.disabled=true;
    const note=document.getElementById("capRefNote");
    note.hidden=!affected;
    if(affected)note.textContent=block;
  }
}
function unityLauncherHtml(){return `        <div class="chip-row" style="flex-wrap:wrap;margin:6px 0">
          <select aria-label="授权 Unity App" id="capApp" style="flex:1;min-width:0" disabled><option>读取授权 App…</option></select>
          <button id="capLaunch" class="chip" disabled>启动 Unity App</button>
        </div>
        <div id="capLaunchStatus" class="sub" role="status">已运行的开发版可直接选择下方连接。普通启动不设置 MallocStackLogging。</div>
`;}
async function loadUnityLaunchers(current){
  const sdk=current.id==="capAltScene";
  const picker=document.getElementById("capApp"), start=document.getElementById("capLaunch");
  if(!picker||picker.dataset.busy)return;
  const previous=picker.value;
  picker.disabled=start.disabled=true;
  const results=await Promise.allSettled(["targets","android/targets"].map(path=>apiGet("/api/memgraph/capture/"+path)));
  if(!picker.isConnected||!current.isConnected||current.dataset.running)return;
  const apps=results.flatMap(r=>r.value?.targets||[]).filter(t=>t.udid||t.package);
  picker.replaceChildren(new Option(apps.length?"选择已授权开发版":"暂无可启动的授权 App",""));
  for(const app of apps)picker.add(new Option((app.udid?"iOS":"Android")+" · "+(app.udid||app.serial)+" · "+(app.bundle||app.package)+(app.build?" · "+app.build.slice(0,12):""),JSON.stringify(app)));
  picker.value=apps.some(t=>JSON.stringify(t)===previous)?previous:"";
  picker.disabled=!apps.length;
  const info=document.getElementById("capLaunchStatus");
  const errors=results.filter(r=>r.status==="rejected").map(r=>r.reason.message);
  if(!apps.length)errors.push(...(results[1].value?.warnings||[]).filter(w=>!w.startsWith("系统采集")&&!w.includes("Perfetto")));
  if(errors.length)info.textContent=errors.join(" · ");
  else if(!apps.length)info.textContent="没有同时在线、已安装且已授权的启动目标。请检查设备及授权配置。";
  start.disabled=!picker.value;
  picker.onchange=()=>{
    start.disabled=!picker.value;
    info.textContent="";
    if(!sdk){document.getElementById("capDevice").value="";updateCaptureEndpoint("");}
  };
  start.onclick=async()=>{
    if(!picker.value||picker.dataset.busy||current.dataset.running)return;
    const status=document.getElementById("capLaunchStatus");
    if(!sdk){document.getElementById("capDevice").value="";updateCaptureEndpoint("");}
    const locked=[...current.closest(".modal").querySelectorAll("button:enabled:not([onclick^=closeCaptureModal]),input:enabled,select:enabled")];
    locked.forEach(el=>el.disabled=true);
    picker.dataset.busy="1";
    status.textContent="正在核对授权目标和运行状态…";
    try{
      const result=await apiPost("/api/memgraph/capture/unity-launch",JSON.parse(picker.value));
      if(!current.isConnected)return;
      status.textContent=(result.existing?"已在运行":"已启动")+" · PID "+result.pid+
        (sdk?"。请刷新并选择对应 SDK 进程。":"。请刷新并确认实际 Player 连接后再采集。");
      if(!sdk){
        const inventory=await apiGet("/api/devices?timeout_ms=650");
        if(!current.isConnected)return;
        const devices=STATE.discoveredDevices=inventory.targets||[];
        const select=document.getElementById("capDevice");
        select.replaceChildren(new Option("请选择采集目标",""),...devices.map(d=>new Option(d.label,d.endpoint)));
        if(result.endpoint.startsWith("android:")&&devices.some(d=>d.endpoint===result.endpoint)){
          select.value=current.value=result.endpoint;
          current.dataset.discovered="1";
        }
      }
    }catch(e){status.textContent=e.message;}
    finally{
      delete picker.dataset.busy;
      locked.forEach(el=>el.disabled=false);
      if(!sdk&&current.isConnected)updateCaptureEndpoint(current.value);
    }
  };
}
async function scanUnityDevices() {
  const current=document.getElementById("capEndpoint");
  if(!current||current.dataset.scanning||current.dataset.running)return;
  current.dataset.scanning="1";
  updateCaptureEndpoint(current.value);
  const st = document.getElementById("capDevStatus");
  if (st) st.textContent = t("正在扫描 USB (adb / usbmuxd) 与局域网组播设备...", "Scanning USB & LAN Unity Players...");
  try {
    const res = await apiGet("/api/devices?timeout_ms=650");
    if(!current.isConnected)return;
    const devices=STATE.discoveredDevices=res.targets||[];
    const picker=document.getElementById("capDevice");
    const value=current.value;
    picker.innerHTML='<option value="">'+t("请选择采集目标","Choose a target")+'</option>'+
      devices.map(d=>`<option value="${esc(d.endpoint)}">${esc(d.label)}</option>`).join("");
    if(devices.some(d=>d.endpoint===value))picker.value=value;
    else if(current.dataset.discovered)updateCaptureEndpoint("");
    if(st)st.textContent=devices.length?"":t("未发现目标，可手动输入地址","No targets found. Enter an address manually.");
  } catch (e) {
    if(current.isConnected&&current.dataset.discovered)updateCaptureEndpoint("");
    if (st) st.textContent = "Scan error: " + e.message;
  } finally {
    delete current.dataset.scanning;
    if(current.isConnected){
      updateCaptureEndpoint(current.value);
      await loadUnityLaunchers(current);
    }
  }
}

function renderCaptureModalContent() {
  const fmt = STATE.module;
  const body = document.getElementById("captureModalBody");
  if (!body) return;

  const titles = {
    raw: t("⚡ CPU Profiler (.raw) — 真机帧流录制 / 导入 .raw", "⚡ CPU Profiler (.raw) — Live Capture / Import .raw"),
    omem: t("🧩 Object Memory (.omem) — 真机 Take Sample / 导入 .omem", "🧩 Object Memory (.omem) — Live Sample / Import .omem"),
    snap: t("🔬 Memory Snapshot (.snap) — 真机完整堆快照 / 导入 .snap", "🔬 Memory Snapshot (.snap) — Live Heap Capture / Import .snap"),
    alt: t("🔗 Asset Lifetime (.alt) — 在线进程控制 / 导入或生成追踪会话", "🔗 Asset Lifetime (.alt) — Remote Control / Import Session"),
  };

  if (fmt === "alt") {
    const agents = STATE.alt.agents || [];
    body.innerHTML = `
      <div class="panel-hdr">
        <h3 class="panel-title">${titles.alt}</h3>
        <button class="btn" onclick="closeCaptureModal()">✕</button>
      </div>
      <div class="subtabs" style="margin-bottom:14px">
        <button class="${STATE.captureModalTab === 'live' ? 'active' : ''}" onclick="STATE.captureModalTab='live';renderCaptureModalContent();reloadLiveAgents()">📡 ${t("在线 SDK 进程远程控制", "Live SDK Process Control")} (${agents.length})</button>
        <button class="${STATE.captureModalTab === 'file' ? 'active' : ''}" onclick="STATE.captureModalTab='file';renderCaptureModalContent()">📂 ${t("导入 .alt.json", "Import .alt.json")}</button>
      </div>
      ${STATE.captureModalTab === "file" ? `
        <details style="margin-bottom:12px"><summary>${t("示范会话（合成数据）","Demo session (synthetic data)")}</summary>
          <div style="font-weight:700;margin-bottom:4px">🧪 ${t("一键生成完整因果验证会话 (Boss 战斗 64MiB 全链路)", "Generate Full Boss Battle Causal Session")}</div>
          <div style="font-size:12px;color:var(--muted);margin-bottom:10px">${t("内含预加载提前驻留 (11,507.2 MiB·s)、战斗 ReadyHit 申领、对象池接管与 UI 共持、Bundle.Unload(false) 孤留、已关闭 Owner 句柄泄漏及 GPU 延迟释放全套因果事件。", "Includes Preload (11,507.2 MiB·s), Battle ReadyHit, ObjectPool + HUD co-retention, Bundle.Unload(false), Ended-Owner Lease leak, and GPU fence delay.")}</div>
          <button class="btn btn-primary" onclick="seedAltDemoSession()">🧪 ${t("立即生成并进入调查工作台", "Generate & Open Demo Session")}</button>
        </details>
        <div class="form-row">
          <label>${t("导入离线归档的 .alt.json 会话包", "Import an offline .alt.json session archive")}</label>
          <input type="file" id="upAltFile" accept=".json,.alt.json" onchange="captureDateFields(this)" />
        </div>
        <div style="display:flex;justify-content:flex-end;gap:8px;margin-top:12px">
          <button class="btn" onclick="closeCaptureModal()">${t("取消", "Cancel")}</button>
          <button class="btn btn-primary" onclick="submitAltFileImport()">${t("导入 .alt.json", "Import Archive")}</button>
        </div>
      ` : `
        <div style="font-size:12px;color:var(--muted);margin-bottom:10px">${t("接入前提：游戏工程集成 sdk/unity/AssetLifetimeTracker 并在同步加载前提下上报心跳；StartTrace 仅校验前提并开启录制，不修改游戏加载策略。", "Prerequisite: Game integrates AssetLifetimeTracker SDK under synchronous cold-load boundaries.")}</div>
        <p>${t("SDK 服务地址","SDK endpoint")} <code>${esc(location.origin)}</code><br><small>${t("手机上的 127.0.0.1 指向手机自身。请使用已配置的本机转发。心跳超过 20 秒后进程将离线。","Device loopback requires configured forwarding. Heartbeats expire after 20 seconds.")}</small></p>
        ${unityLauncherHtml()}
        <div class="form-row"><label for="capAltMarker">Marker</label><input id="capAltMarker" placeholder="输入阶段名称"></div>
        <div class="form-row"><label for="capAltScene">${t("采集场景","Scene")}</label><input id="capAltScene" required placeholder="输入实际场景"></div>
        ${agents.length ? `<div class="scroll-box" style="max-height:240px;margin-bottom:10px"><table class="data"><thead><tr><th>Process</th><th>Sync Prereq</th><th>State / Seq</th><th>Control</th></tr></thead><tbody>
          ${agents.map(ag => {
            const canStart = (ag.sync_prerequisite === "VerifiedSync" || ag.sync_prerequisite === "PartialCoverage") && ag.agent_state === "Idle";
            const canStop = ag.agent_state === "Recording" && !!ag.active_session_id;
            return `<tr>
              <td><code>${esc(ag.process_id)}</code><div style="font-size:11px;color:var(--muted)">${esc(ag.project)} · ${esc(ag.platform)}</div></td>
              <td><span class="badge ${ag.sync_prerequisite === 'VerifiedSync' ? 'b-ok' : 'b-warn'}">${esc(ag.sync_prerequisite)}</span></td>
              <td style="white-space:nowrap">${esc(ag.agent_state)} · seq ${ag.last_seq}</td>
              <td style="white-space:nowrap">
                <button class="btn btn-primary" ${canStart ? "" : "disabled"} data-process="${esc(ag.process_id)}" data-registration="${esc(ag.registration)}" onclick="rpcAltStart(this.dataset.process,this.dataset.registration)">Start</button>
                <button class="btn" ${canStop ? "" : "disabled"} data-session="${esc(ag.active_session_id || "")}" onclick="rpcAltMarker(this.dataset.session)">🚩 Marker</button>
                <button class="btn" ${canStop ? "" : "disabled"} data-process="${esc(ag.process_id)}" data-registration="${esc(ag.registration)}" data-session="${esc(ag.active_session_id || "")}" onclick="rpcAltStop(this.dataset.process,this.dataset.session,this.dataset.registration)">Stop</button>
              </td>
            </tr>`;
          }).join("")}
        </tbody></table></div>` : `<div class="warn-banner">${t("当前暂无在线上报心跳的 Unity SDK 进程。启动集成了 AssetTrackerServerClient 的开发包后点击刷新即可远程启停录制。", "No live SDK processes registered yet.")}</div>`}
        <div style="display:flex;justify-content:flex-end;gap:8px">
          <button class="btn" onclick="reloadLiveAgents()">↻ ${t("刷新进程列表", "Refresh Processes")}</button>
          <button class="btn" onclick="closeCaptureModal()">${t("关闭", "Close")}</button>
        </div>
      `}
      <div id="capModalStatus" style="margin-top:10px;font-size:12px;color:var(--accent)"></div>`;
    const scene=body.querySelector("#capAltScene");
    if(scene)loadUnityLaunchers(scene);
    return;
  }

  let liveOptionsHtml = "";
  if (fmt === "raw") {
    liveOptionsHtml = `
      <div class="grid-equal">
        <div class="form-row"><label>${t("帧数上限（0 仅限时）", "Max Frames")}</label><input id="capRawFrames" type="number" required value="120" min="0" max="5000" /></div>
        <div class="form-row"><label>${t("最长录制秒数 (Seconds)", "Max Duration (s)")}</label><input id="capRawDur" required type="number" value="10" min="1" max="120" /></div>
      </div>
      <div class="chip-row" style="margin-bottom:10px;gap:16px">
        <label><input type="checkbox" id="capRawDeep" /> ${t("开启 Deep Profiler (全函数级耗时)", "Enable Deep Profiler")}</label>
        <label><input type="checkbox" id="capRawAlloc" checked /> ${t("开启 GC.Alloc 分配调用栈", "Record GC.Alloc Stacks")}</label>
      </div>`;
  } else if (fmt === "omem") {
    liveOptionsHtml = `
      <div class="form-row">
        <label><input type="checkbox" id="capOmemRefs" checked /> ${t("采集对象引用关系（支持 Referenced By 反查）", "Include object references (Referenced By)")}</label>
        <span id="capRefNote" hidden></span>
      </div>`;
  } else {
    liveOptionsHtml = `
      <div class="form-row">
        <label for="capSnapFlags">快照范围</label>
        <select id="capSnapFlags"><option value="31">对象、Native 分配、调用点及栈</option><option value="15">对象、Native 分配及调用点</option><option value="7">对象及 Native 分配</option><option value="3">仅 Managed 和 Native 对象</option></select>
      </div>`;
  }

  const defaultEndpoint = "";

  body.innerHTML = `
    <div class="panel-hdr">
      <h3 class="panel-title">${titles[fmt]}</h3>
      <button class="btn" onclick="closeCaptureModal()">✕</button>
    </div>
    <div class="subtabs" style="margin-bottom:14px">
      <button class="${STATE.captureModalTab === 'live' ? 'active' : ''}" onclick="STATE.captureModalTab='live';renderCaptureModalContent();scanUnityDevices()">📡 ${t("连接 Unity 真机直采 (USB / Wi-Fi)", "Live Device Capture (USB / LAN)")}</button>
      <button class="${STATE.captureModalTab === 'file' ? 'active' : ''}" onclick="STATE.captureModalTab='file';renderCaptureModalContent()">📂 ${t(`导入本地 .${fmt} 文件`, `Import Local .${fmt} File`)}</button>
    </div>

    ${STATE.captureModalTab === "file" ? `
      <div class="form-row">
        <label>${t(`选择 .${fmt} 采集文件 (当前工作区仅接收 .${fmt} 格式，每份文件独立建档)`, `Select .${fmt} file(s) — strictly scoped to .${fmt}`)}</label>
        <input type="file" id="upFormatFiles" multiple accept=".${fmt}" onchange="captureDateFields(this)" />
      </div>
      <div class="grid-equal">
        <div class="form-row"><label>${t("Scene / 场景备注", "Scene / Label")}</label><input id="upScene" placeholder="MainLobby / BossFight" /></div>
        <div class="form-row"><label>${t("App Version 版本号", "App Version")}</label><input id="upVersion" placeholder="1.0.0" /></div>
      </div>
      <div class="grid-equal">
        <div class="form-row"><label>Project</label><input id="upProject" placeholder="${t("留空自动识别", "Auto-detect")}" /></div>
        <div class="form-row"><label>Git Commit SHA</label><input id="upCommit" placeholder="a1b2c3d" /></div>
      </div>
      <div class="form-row">
        <label><input type="checkbox" id="upPinned" /> ★ ${t("设为该模块的置顶基线版本 (Pinned Baseline)", "Mark as Pinned Baseline")}</label>
      </div>
      <div style="display:flex;justify-content:flex-end;gap:8px;margin-top:14px">
        <button class="btn" onclick="closeCaptureModal()">${t("取消", "Cancel")}</button>
        <button class="btn btn-primary" onclick="submitFormatFileUpload('${fmt}')">${t(`导入并打开 .${fmt}`, `Import .${fmt}`)}</button>
      </div>
    ` : `
      <div class="form-row">
        <div style="display:flex;justify-content:space-between;align-items:center">
          <label>${t("目标 Unity 设备 (支持 iOS usbmuxd / Android ADB / 局域网 IP:Port)", "Target Unity Player (USB / LAN)")}</label>
          <button class="chip" onclick="scanUnityDevices()">↻ ${t("刷新设备发现", "Scan Devices")}</button>
        </div>
        ${unityLauncherHtml()}
        <select id="capDevice" aria-label="采集目标" onchange="document.getElementById('capEndpoint').dataset.discovered='1';updateCaptureEndpoint(this.value)" style="margin-bottom:6px">
          <option value="">${t("请选择采集目标","Choose a target")}</option>
        </select>
        <div id="capDevStatus" class="sub"></div>
        <input id="capEndpoint" oninput="delete this.dataset.discovered;document.getElementById('capDevice').value='';updateCaptureEndpoint(this.value)" value="${esc(defaultEndpoint)}" placeholder="android:… / ios:… / IP:55000" />
      </div>
      <p id="capIosNote" class="warn-banner" hidden>${t("USB 仅确认 iPhone 已连接，无法识别前台 App。请先解锁并打开已授权的 Unity 开发版，再开始采集。","USB identifies the device only. Unlock it and open the authorized Unity development build before capture.")}</p>
      ${liveOptionsHtml}
      <div class="form-row"><label for="capTimeout">读取超时（秒）</label><input id="capTimeout" type="number" required min="1" max="900" value="${{raw:20,omem:90,snap:120}[fmt]}"></div>
      <div class="form-row"><label for="capProject">${t("项目名称（选填）","Project (optional)")}</label><input id="capProject" /></div>
      <div class="grid-equal">
        <div class="form-row"><label>${t("Scene / 采集场景标签", "Scene Label")}</label><input id="capScene" placeholder="LiveCapture" /></div>
        <div class="form-row"><label>${t("App Version 版本号", "App Version")}</label><input id="capVer" placeholder="1.0.0" /></div>
      </div>
      <div class="form-row">
        <label><input type="checkbox" id="capPinned" /> ★ ${t("设为置顶基线 (Pinned Baseline)", "Pin as Baseline")}</label>
      </div>
      <div style="display:flex;justify-content:flex-end;gap:8px;margin-top:14px">
        <button class="btn" onclick="closeCaptureModal()">${t("关闭", "Close")}</button>
        <button class="btn btn-primary" onclick="submitLiveDeviceCapture('${fmt}')">📡 ${t(`立即开始真机采集 (.${fmt})`, `Start Live .${fmt} Capture`)}</button>
      </div>
    `}
    <div id="capModalStatus" style="margin-top:10px;font-size:12px;color:var(--accent)"></div>`;
}

// Per-file fallback for formats without an absolute clock. Never use File.lastModified.
function captureDateFields(input){
  input.parentNode.querySelector("[data-capture-dates]")?.remove();
  const host=document.createElement("div");
  host.dataset.captureDates="";
  Array.from(input.files).forEach((file,i)=>{
    const label=document.createElement("label");
    label.textContent=file.name+t(" · 实际采集时间（可选，本地时间，文件内时间优先）"," · Capture time (optional, local, embedded time takes priority)");
    const field=document.createElement("input");
    field.type="datetime-local";field.step="0.001";field.id=input.id+"-date-"+i;
    label.append(field);host.append(label);
  });
  input.after(host);
}
function importMetadata(file,inputId,i=0){
  const params=new URLSearchParams({filename:file.name});
  const field=document.getElementById(inputId+"-date-"+i);
  const time=field?.value;
  // Stack uploads reuse one picker across dialogs. Consume the optional stamp once.
  if(inputId==="stack-import" && field)field.value="";
  if(time)params.set("captured_at_utc",new Date(time).toISOString());
  return params;
}
async function submitFormatFileUpload(fmt) {
  const files = document.getElementById("upFormatFiles")?.files;
  const st = document.getElementById("capModalStatus");
  if (!files || !files.length) {
    st.textContent = t(`请选择至少一个 .${fmt} 文件`, `Please select a .${fmt} file`);
    return;
  }
  const uploads=Array.from(files,(file,i)=>[file,importMetadata(file,"upFormatFiles",i)]);
  const sceneVal = document.getElementById("upScene")?.value.trim() || "";
  const verVal = document.getElementById("upVersion")?.value.trim() || "";
  const projVal = document.getElementById("upProject")?.value.trim() || "";
  const commitVal = document.getElementById("upCommit")?.value.trim() || "";
  const pinned = document.getElementById("upPinned")?.checked ? "1" : "0";

  try {
    let lastArtId = "";
    for (let i = 0; i < uploads.length; i++) {
      const [f,metadata] = uploads[i];
      st.textContent = `Importing (${i + 1}/${files.length}): ${f.name}...`;
      const stem = f.name.replace(/\.[^.]+$/, "");
      const q = new URLSearchParams({
        ...Object.fromEntries(metadata),
        expected_format: fmt,
        session_id: `${fmt}_${Date.now()}_${i}`,
        scene: sceneVal || stem,
        app_version: verVal,
        project: projVal,
        git_commit: commitVal,
        pinned,
      });
      const buf = await f.arrayBuffer();
      const res = await fetch(`/api/ingest?${q.toString()}`, { method: "POST", body: buf });
      const data = await responseJson(res);
      lastArtId = data.summary?.artifact_id || lastArtId;
    }
    closeCaptureModal();
    await refreshFormatArtifacts(fmt);
    resetArtifactLocalState(fmt);
    const defaultView = fmt === "raw" ? "archive" : fmt === "snap" ? "summary" : "analyze";
    STATE[fmt].view = defaultView;
    if (lastArtId) STATE[fmt].activeId = lastArtId;
    updateHeaderChrome();
    syncHash();
    await renderApp();
  } catch (e) {
    st.textContent = "⚠ " + e.message;
  }
}

async function submitLiveDeviceCapture(fmt) {
  const st = document.getElementById("capModalStatus");
  const endpoint = document.getElementById("capEndpoint")?.value.trim();
  if(!endpoint){st.textContent=t("请选择设备或输入目标地址","Choose a device or enter a target");return;}
  const scene = document.getElementById("capScene")?.value.trim() || "";
  const app_version = document.getElementById("capVer")?.value.trim() || "";
  const pinned_baseline = !!document.getElementById("capPinned")?.checked;

  st.textContent = t(`正在连接真机 (${endpoint}) 并采集 .${fmt} 数据，请稍候...`, `Connecting to ${endpoint} and capturing .${fmt}...`);
  try {
    const project=document.getElementById("capProject").value.trim();
    let payload = { endpoint, scene, project, app_version, pinned_baseline, timeout_secs:document.getElementById("capTimeout").valueAsNumber };
    for(const field of st.parentElement.querySelectorAll('input[type=number]')){
      if(!field.reportValidity()){st.textContent="";return;}
    }
    if (fmt === "raw") {
      payload.frames = document.getElementById("capRawFrames").valueAsNumber;
      payload.duration_secs = document.getElementById("capRawDur").valueAsNumber;
      payload.deep = !!document.getElementById("capRawDeep")?.checked;
      payload.alloc_stacks = !!document.getElementById("capRawAlloc")?.checked;
    } else if (fmt === "omem") {
      payload.include_references = !!document.getElementById("capOmemRefs")?.checked;
    } else {
      payload.capture_flags = Number(document.getElementById("capSnapFlags").value);
    }

    const button=st.parentElement.querySelector('button[onclick^="submitLiveDeviceCapture"]');
    if(button?.disabled)return;
    const target=document.getElementById("capEndpoint");
    const frozen=[...st.parentElement.querySelectorAll("input:enabled,select:enabled,.subtabs button,.chip,button[onclick^=submitLiveDeviceCapture]")];
    target.dataset.running="1";
    frozen.forEach(el=>el.disabled=true);
    payload.job=Array.from(crypto.getRandomValues(new Uint8Array(16)),n=>n.toString(16).padStart(2,"0")).join("");
    const stop=document.createElement("button");
    stop.className="btn";
    stop.textContent=t("停止并保存","Stop and save");
    stop.disabled=true;
    if(fmt==="raw")button.after(stop);
    let pending=true;
    stop.onclick=async()=>{
      stop.disabled=true;
      try{await apiPost("/api/capture/stop?job="+payload.job,{});}
      catch(e){st.textContent=e.message;stop.disabled=false;}
    };
    const update=async()=>{
      if(!pending||!st.isConnected)return;
      try{
        const job=await apiGet("/api/capture/progress?job="+payload.job);
        if(!pending||!job.running)return;
        stop.disabled=job.stopping;
        st.textContent=fmt==="omem"&&job.count===0?t("正在等待 Unity 主线程帧推进，尚未请求对象采样","Waiting for Unity main-thread frames before sampling"):(job.stopping?"等待完整帧并保存":"正在采集")+" · "+omBytes(job.bytes)
          +(fmt==="raw"?" · "+omInt(job.count??0)+" 帧":"");
      }catch(e){if(pending)st.textContent="无法获取进度 · "+e.message;}
      finally{if(pending&&st.isConnected)setTimeout(update,650);}
    };
    setTimeout(update,400);
    const res = await apiPost(`/api/capture/${fmt}`, payload).finally(()=>{
      pending=false;stop.remove();
      delete target.dataset.running;
      frozen.forEach(el=>el.disabled=false);
      if(target.isConnected)updateCaptureEndpoint(target.value);
    });
    if(!st.isConnected||STATE.module!==fmt||document.getElementById("captureModal").style.display==="none"){
      await refreshFormatArtifacts(fmt);return;
    }
    closeCaptureModal();
    await refreshFormatArtifacts(fmt);
    resetArtifactLocalState(fmt);
    if(fmt==="raw"&&res.artifact_id)return await navigateCpu("analyze",{id:res.artifact_id});
    STATE[fmt].view = fmt === "snap" ? "summary" : "analyze";
    if (res.artifact_id) STATE[fmt].activeId = res.artifact_id;
    updateHeaderChrome();
    syncHash();
    await renderApp();
  } catch (e) {
    st.textContent = "⚠ " + e.message;
  }
}

// ============================================================================
// WORKSPACE 4: 🔗 ASSET LIFETIME TRACKER (.alt) — Causal Ownership & Replay Workbench
// ============================================================================

async function seedAltDemoSession() {
  const st = document.getElementById("capModalStatus");
  try {
    if (st) st.textContent = t("正在生成 Boss 战斗全链路示范会话...", "Generating Boss demo session...");
    const m = await apiPost("/api/lifetime/seed-demo", {});
    closeCaptureModal();
    await refreshLifetimeSessions();
    STATE.alt.activeId = m.session_id;
    STATE.alt.seq = null;
    STATE.alt.simReport = null;
    STATE.alt.selectedRuntimeId = null;
    STATE.alt.assetSearch = "";
    STATE.alt.view = "overview";
    updateHeaderChrome();
    syncHash();
    await renderApp();
  } catch (e) {
    if (st) st.textContent = "⚠ " + e.message;
  }
}

async function submitAltFileImport() {
  const f = document.getElementById("upAltFile")?.files?.[0];
  const st = document.getElementById("capModalStatus");
  if (!f) {
    if (st) st.textContent = t("请选择 .alt.json 归档文件", "Select an .alt.json file");
    return;
  }
  try {
    const metadata=importMetadata(f,"upAltFile");
    const buf = await f.arrayBuffer();
    const res = await fetch("/api/lifetime/import?"+metadata, { method: "POST", body: buf });
    const data = await responseJson(res);
    closeCaptureModal();
    await refreshLifetimeSessions();
    resetArtifactLocalState("alt");
    STATE.alt.activeId = data.session_id;
    STATE.alt.view = "overview";
    updateHeaderChrome();
    syncHash();
    await renderApp();
  } catch (e) {
    if (st) st.textContent = "⚠ " + e.message;
  }
}

async function rpcAltStart(processId,registration) {
  const st = document.getElementById("capModalStatus");
  try {
    const scene=document.getElementById("capAltScene").value.trim();
    if(!scene){st.textContent="请填写采集场景";return;}
    const sid = "alt_" + crypto.randomUUID();
    await apiPost("/api/lifetime/start", { registration, process_id: processId, command_id: "cmd_" + crypto.randomUUID(), session_id: sid, scene_label: scene });
    await refreshLifetimeSessions();
    if(!st.isConnected||STATE.module!=="alt"||!st.getClientRects().length)return;
    STATE.alt.activeId = sid;
    STATE.alt.seq = null;
    STATE.alt.simReport = null;
    updateHeaderChrome();
    renderCaptureModalContent();
    const st2 = document.getElementById("capModalStatus");
    st2.textContent = "已提交，等待 SDK 确认开始 · "+sid;
    for(let i=0;i<20;i++){
      await new Promise(resolve=>setTimeout(resolve,500));
      if(!st2.isConnected||STATE.module!=="alt"||!st2.getClientRects().length)return;
      try{await refreshLifetimeSessions();}catch(e){st2.textContent=e.message;return;}
      if(!st2.isConnected||STATE.module!=="alt")return;
      const agent=STATE.alt.agents.find(a=>a.process_id===processId);
      if(agent?.agent_state==="Recording"&&agent.active_session_id===sid){
        renderCaptureModalContent();
        document.getElementById("capModalStatus").textContent="正在录制 · "+sid;
        return;
      }
    }
    st2.textContent="SDK 未确认开始。请检查心跳和主线程 TickSafePoint，再刷新进程。";
  } catch (e) {
    if (st) st.textContent = "⚠ " + e.message;
  }
}

async function rpcAltMarker(sessionId) {
  const st = document.getElementById("capModalStatus");
  if (!sessionId) return;
  try {
    const label=document.getElementById("capAltMarker").value.trim();
    if(!label){st.textContent="请填写 Marker 名称";return;}
    await apiPost("/api/lifetime/marker", { session_id: sessionId, label });
    await refreshLifetimeSessions();
    if (st) st.textContent = `🚩 已请求 SDK 标记 · ${label}`;
  } catch (e) {
    if (st) st.textContent = "⚠ " + e.message;
  }
}

async function rpcAltStop(processId, sessionId,registration) {
  const st = document.getElementById("capModalStatus");
  try {
    await apiPost("/api/lifetime/stop", { registration, process_id: processId, command_id: "cmd_" + crypto.randomUUID(), session_id: sessionId });
    for(let attempt=0;attempt<45;attempt++){
      if(!st.isConnected||STATE.module!=="alt"||document.getElementById("captureModal").style.display==="none")return;
      await refreshLifetimeSessions();
      if(!st.isConnected||STATE.module!=="alt"||document.getElementById("captureModal").style.display==="none")return;
      const row=STATE.alt.sessions.find(r=>r.session_id===sessionId);
      if(row?.status==="Complete"){
        closeCaptureModal();
        STATE.alt.seq=null;
        return switchModuleView("overview",sessionId);
      }
      if(["Incomplete","Failed"].includes(row?.status))throw Error("SDK 未完整交付会话 · "+row.status);
      st.textContent="已请求停止，等待 SDK 最后一批事件 · "+(row?.total_events??"—")+" 条已写入";
      await new Promise(resolve=>setTimeout(resolve,1000));
    }
    st.textContent="SDK 尚未确认结束。已保留记录，请在追踪列表核对状态。";
  } catch (e) {
    if (st) st.textContent = "⚠ " + e.message;
  }
}

async function renderAltWorkspace(app) {
  const as = STATE.alt;
  const sessions = as.sessions;
  const activeManifest = sessions.find(s => s.session_id === as.activeId);

  app.innerHTML='<div id="altBody"></div>';
  const body=app.querySelector('#altBody');
  if(as.view==="archive")return altArchive(body,sessions);
  if(as.view==="trend"){
    const chosen=sessions.filter(r=>!as.trendIds?.length||as.trendIds.includes(r.session_id));
    body.innerHTML=`${trendHeader(chosen.length)}<div id="altSubView"></div>`;
    return altTrend(body.querySelector("#altSubView"),chosen);
  }
  if (!sessions.length) {
    body.innerHTML = `<div class="empty-hero">
      <div style="font-size:34px;margin-bottom:8px">🔗</div>
      <h3>${t("暂无资源生命周期因果追踪会话 (.alt)", "No Asset Lifetime Trace Sessions Yet")}</h3>
      <p>${t("追踪资源「谁触发首次加载」「当前由谁继续持有」「为什么没有卸载」「移除某个业务域可真实回收多少唯一分配内存」以及「预加载提前驻留成本 (MiB·s)」。", "Track why assets were loaded, who currently retains them, why they have not unloaded, deduplicated release simulation, and preload MiB·s cost.")}</p>
      <div style="display:flex;justify-content:center;gap:10px;flex-wrap:wrap">
        <button class="btn btn-primary" onclick="seedAltDemoSession()">🧪 ${t("一键生成 Boss 战斗全链路示范会话", "Generate Boss Battle Demo Session")}</button>
        <button class="btn" onclick="openCaptureModal('alt')">🎛 ${t("在线进程控制 / 导入 .alt.json", "Remote Control / Import .alt.json")}</button>
      </div>
    </div>`;
    return;
  }

  if(!activeManifest&&as.view!=='compare'){body.innerHTML=archiveBack()+' 会话不可用';return;}
  body.innerHTML=`<div class="chip-row alt-nav">${archiveBack()}
    ${as.view==='compare'?'':`<strong>${esc(activeManifest.session_id)}</strong>
    <a class="chip" href="/api/lifetime/export?id=${encodeURIComponent(as.activeId)}&kind=alt" download>导出 .alt</a>
    <a class="chip" id="altCSV" href="/api/lifetime/export?id=${encodeURIComponent(as.activeId)}&kind=csv" download>CSV</a>
    <select aria-label="其他分析工具" id="altMore">${Object.entries({overview:'选区分析',legacy:'原始统计',assets:'资源因果检视',owners:'业务域与释放模拟',bundles:'Bundles',preload:'预加载',diagnostics:'证据诊断'}).map(([key,label])=>`<option value="${key}" ${key===as.view?'selected':''}>${label}</option>`).join('')}</select>`}
    </div><div id="altSubView"></div>`;

  const more=body.querySelector('#altMore');
  if(more)more.onchange=()=>{if(more.value==='overview')as.seq=null;switchModuleView(more.value,null,false);};
  const sub=body.querySelector('#altSubView');
  if(as.view==='compare'){
    if(as.compLeft===as.compRight||![as.compLeft,as.compRight].every(id=>sessions.some(r=>r.session_id===id))){sub.textContent="请选择两份可用的独立会话";return;}
    return renderAltCompareView(sub);
  }
  if(as.view==='overview')return altDetail(sub,activeManifest);
  const ov=await apiGet('/api/lifetime/overview?id='+encodeURIComponent(as.activeId)+(as.seq!=null?'&seq='+as.seq:''));
  const curSeq=ov.as_of_seq;
  body.querySelector('#altCSV').href+='&seq='+curSeq;
  if(as.view==='legacy')await renderAltOverviewSub(sub,ov);
  else if (as.view === "assets") await renderAltAssetsSub(sub, curSeq);
  else if (as.view === "owners") await renderAltOwnersSub(sub, curSeq);
  else if (as.view === "bundles") await renderAltBundlesSub(sub, curSeq);
  else if (as.view === "preload") await renderAltPreloadSub(sub, curSeq);
  else if (as.view === "diagnostics") await renderAltDiagnosticsSub(sub, curSeq);
}

function setAltSeq(seqVal) {
  STATE.alt.seq = seqVal;
  STATE.alt.simReport = null;
  syncHash();
  renderApp();
}

function jumpToAltAsset(runtimeIdStr, includeDestroyed) {
  STATE.alt.assetSearch = "";
  if (includeDestroyed) STATE.alt.includeDestroyed = true;
  STATE.alt.selectedRuntimeId = String(runtimeIdStr);
  switchModuleView("assets");
}

function fmtAltWhyLayer(layer) {
  const map = {
    ActiveBusinessLease: t("直接业务持有", "Active Lease"),
    DependencyOrCacheOrBundleRetention: t("池/依赖/Bundle 滞留", "Pool/Dep/Bundle"),
    ManagerUnloadNotScheduled: t("待调度卸载", "Pending Unload"),
    EngineDestroyPending: t("引擎异步销毁中", "Destroy Pending"),
    AllocationLingeringAfterDestroy: t("对象已毁分配未释", "Alloc Lingering"),
    UnloadedCleanly: t("已完整卸载", "Unloaded Cleanly"),
    Unexplained: t("未知持有 (需抓.snap)", "Unexplained (.snap)"),
  };
  return map[layer] || String(layer || "-");
}

function fmtAltAssetAlloc(r) {
  if (r.state === "Destroyed" || r.ownership_mode === "Destroyed") {
    return `<span style="color:var(--muted)" title="${t("对象已销毁 (历史估算 " + fmtBytes(r.estimated_bytes || 0) + ")", "Destroyed (historical est. " + fmtBytes(r.estimated_bytes || 0) + ")")}">0 B (${t("已释放", "Freed")})</span>`;
  }
  if ((r.unique_alloc_bytes || 0) > 0) {
    return `<strong style="color:#fbbf24">${fmtBytes(r.unique_alloc_bytes)}</strong>`;
  }
  return `<strong>${fmtBytes(r.estimated_bytes || 0)}</strong> <span style="font-size:10px;color:var(--muted)">(est)</span>`;
}

async function renderAltOverviewSub(container, ov) {
  const topAssets = await apiGet(`/api/lifetime/assets?id=${encodeURIComponent(STATE.alt.activeId)}&seq=${ov.as_of_seq}`);
  container.innerHTML = `
    <div class="kpis">
      <div class="kpi kpi-link" onclick="switchModuleView('assets')" title="${t("点击查看全部存活资源", "Click to inspect all live assets")}"><div class="lbl">${t("1. 对象估算口径 ↗", "1. Object Estimate ↗")}</div><div class="val">${fmtBytes(ov.object_estimate_total_bytes)}</div><div class="sub">CPU ${fmtBytes(ov.object_estimate_cpu_bytes)} · GPU ${fmtBytes(ov.object_estimate_gpu_bytes)}</div></div>
      <div class="kpi kpi-link" onclick="setAltSeq(${ov.peak_unique_alloc_seq})" title="${t("点击定位唯一分配内存峰值时点", "Click to jump asOfSeq to Unique Allocation Peak")}"><div class="lbl">${t("2. 唯一分配去重 ↗", "2. Unique Alloc ↗")}</div><div class="val" style="color:#fbbf24">${fmtBytes(ov.unique_allocation_total_bytes)}</div><div class="sub">Peak: ${fmtBytes(ov.peak_unique_alloc_bytes)} @ seq ${ov.peak_unique_alloc_seq}</div></div>
      <div class="kpi"><div class="lbl">${t("3. 进程总账 (Footprint)", "3. Process Footprint")}</div><div class="val">${ov.process_footprint_bytes != null ? fmtBytes(ov.process_footprint_bytes) : "N/A"}</div><div class="sub">Unattributed: ${ov.unattributed_footprint_bytes != null ? fmtBytes(ov.unattributed_footprint_bytes) : "N/A"}</div></div>
      <div class="kpi kpi-link" onclick="switchModuleView('assets')" title="${t("点击进入资源因果检视", "Click to open Assets & Detail")}"><div class="lbl">${t("存活资源 / 活跃持有边 ↗", "Live Assets / Holds ↗")}</div><div class="val">${ov.live_assets_count} / ${ov.active_holding_edges_count}</div><div class="sub">Destroyed: ${ov.destroyed_assets_count} · Bundles: ${ov.open_bundles_count}</div></div>
      <div class="kpi kpi-link" onclick="switchModuleView('owners')" title="${t("点击进入业务域与释放模拟", "Click to open Owners & Release Simulation")}"><div class="lbl">${t("活跃 Owner / 已关闭遗留 ↗", "Owners / Ended Leak ↗")}</div><div class="val" style="color:${ov.ended_owners_with_active_leases_count > 0 ? '#ef4444' : '#22c55e'}">${ov.active_owners_count} / ${ov.ended_owners_with_active_leases_count}</div><div class="sub">AsyncBypass: ${ov.async_bypass_count}</div></div>
    </div>

    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title">🗂 ${t("当前时点存活资源驻留榜单 (点击任意行进入「资源因果检视」查看首次加载者、根持有链与未卸载原因)", "Live Resident Assets at asOfSeq (Click any row for Causal Detail)")} (${topAssets.length})</h3>
      </div>
      <div class="scroll-box" style="max-height:380px">
        <table class="data">
          <thead><tr><th>Runtime / Content</th><th>Asset Name &amp; Type</th><th>Unique Alloc</th><th>First Trigger (History)</th><th>Current Root Owners</th><th>Mode</th><th>Why Not Unloaded</th></tr></thead>
          <tbody>
            ${topAssets.slice(0, 50).map(a => `<tr class="clickable" onclick="jumpToAltAsset(${eventValue(a.runtime_id)},false)">
              <td style="white-space:nowrap"><code>rt:${esc(a.runtime_id)}</code><div style="font-size:10px;color:var(--muted)">cid:${esc(a.content_id)}${a.duplicate_instance_count > 1 ? ` · <span style="color:#ef4444">&times;${a.duplicate_instance_count} dup</span>` : ""}</div></td>
              <td><strong>${esc(a.name)}</strong> <span style="color:var(--muted)">[${esc(a.asset_type)}]</span></td>
              <td style="white-space:nowrap">${fmtAltAssetAlloc(a)}</td>
              <td><span class="cell-trunc" style="max-width:165px">${esc(a.first_trigger_owner)}</span> ${a.first_trigger_intent ? `<span class="badge b-snap" style="font-size:10px">${esc(a.first_trigger_intent)}</span>` : ""}</td>
              <td><span class="cell-trunc" style="max-width:200px" title="${esc(a.current_roots.join(', '))}">${esc(a.current_roots.join(", ") || "<None>")}</span></td>
              <td><span class="badge ${a.ownership_mode === 'Exclusive' ? 'b-ok' : (a.ownership_mode === 'Shared' ? 'b-warn' : 'b-crit')}">${esc(a.ownership_mode)}</span></td>
              <td style="white-space:nowrap"><code title="${esc(a.why_not_unloaded_layer)}">${esc(fmtAltWhyLayer(a.why_not_unloaded_layer))}</code></td>
            </tr>`).join("") || `<tr><td colspan="7" style="text-align:center;color:var(--muted);padding:20px">${t(`seq=${ov.as_of_seq} 时点暂无存活资源`, `No live assets at seq=${ov.as_of_seq}`)}</td></tr>`}
          </tbody>
        </table>
      </div>
    </div>`;
}

async function renderAltAssetsSub(container, curSeq) {
  const as = STATE.alt;
  const qs = new URLSearchParams({ id: as.activeId, seq: String(curSeq), destroyed: as.includeDestroyed ? "1" : "0" });
  if (as.assetSearch) qs.set("q", as.assetSearch);
  const rows = await apiGet(`/api/lifetime/assets?${qs.toString()}`);
  const hasSelected = as.selectedRuntimeId && rows.some(r => String(r.runtime_id) === String(as.selectedRuntimeId));
  if (!hasSelected) {
    as.selectedRuntimeId = rows.length ? String(rows[0].runtime_id) : null;
  }

  container.innerHTML = `
    <div class="split-omem">
      <div class="panel">
        <div class="panel-hdr">
          <h3 class="panel-title">🗂 Asset Explorer (${rows.length})</h3>
          <div class="chip-row">
            <input id="altAssetQ" placeholder="${t("搜索资源名/路径/类型...", "Filter assets...")}" value="${esc(as.assetSearch)}" onkeydown="if(event.key==='Enter'){STATE.alt.assetSearch=this.value;renderAltAssetsSub(document.getElementById('altSubView'),${curSeq});}" style="width:160px" />
            <button class="chip" onclick="STATE.alt.assetSearch=document.getElementById('altAssetQ').value;renderAltAssetsSub(document.getElementById('altSubView'),${curSeq})">🔍</button>
            ${as.assetSearch ? `<button class="chip" onclick="STATE.alt.assetSearch='';renderAltAssetsSub(document.getElementById('altSubView'),${curSeq})">✕</button>` : ""}
            <label style="font-size:11.5px"><input type="checkbox" ${as.includeDestroyed ? "checked" : ""} onchange="STATE.alt.includeDestroyed=this.checked;renderAltAssetsSub(document.getElementById('altSubView'),${curSeq})" /> ${t("含已销毁", "Include Destroyed")}</label>
          </div>
        </div>
        <div class="scroll-box" style="max-height:540px">
          <table class="data" id="altAssetTable">
            <thead><tr><th>RT / CID</th><th>Asset</th><th>Alloc</th><th>Mode</th><th>Why Not Unloaded</th></tr></thead>
            <tbody>
              ${rows.map(r => `<tr data-rt="${esc(r.runtime_id)}" class="clickable ${String(as.selectedRuntimeId) === String(r.runtime_id) ? 'selected-row' : ''}" onclick="inspectAltAsset(${eventValue(r.runtime_id)},${curSeq})">
                <td style="white-space:nowrap"><code>#${esc(r.runtime_id)}</code><div style="font-size:10px;color:var(--muted)">c:${esc(r.content_id)}${r.duplicate_instance_count > 1 ? ` &times;${r.duplicate_instance_count}` : ""}</div></td>
                <td><strong class="cell-trunc" style="max-width:165px" title="${esc(r.asset_key)}">${esc(r.name)}</strong><div style="font-size:10.5px;color:var(--muted)">${esc(r.asset_type)}</div></td>
                <td style="white-space:nowrap">${fmtAltAssetAlloc(r)}</td>
                <td><span class="badge ${r.ownership_mode === 'Exclusive' ? 'b-ok' : (r.ownership_mode === 'Shared' ? 'b-warn' : (r.ownership_mode === 'Destroyed' ? 'b-snap' : 'b-crit'))}">${esc(r.ownership_mode)}</span></td>
                <td style="white-space:nowrap"><code title="${esc(r.why_not_unloaded_layer)}">${esc(fmtAltWhyLayer(r.why_not_unloaded_layer))}</code></td>
              </tr>`).join("") || `<tr><td colspan="5" style="text-align:center;color:var(--muted);padding:20px">${t("当前时间点或筛选条件下无匹配资源", "No assets match at this seq/filter")}</td></tr>`}
            </tbody>
          </table>
        </div>
      </div>

      <div class="panel sticky-pane" id="altAssetDetailBox">
        <h3 class="panel-title">🔍 Asset Causal Detail</h3>
        ${rows.length ? "" : `<p style="color:var(--muted);margin-top:8px">${t("调整时间游标或清空搜索筛选即可查看资源因果详情。", "Scrub timeline or clear search filter to inspect an asset.")}</p>`}
      </div>
    </div>`;

  if (as.selectedRuntimeId) {
    await inspectAltAsset(as.selectedRuntimeId, curSeq);
  }
}

let __inspectAltEpoch = 0;
async function inspectAltAsset(runtimeIdStr, curSeq) {
  STATE.alt.selectedRuntimeId = String(runtimeIdStr);
  document.querySelectorAll("#altAssetTable tbody tr").forEach(tr => {
    tr.classList.toggle("selected-row", tr.getAttribute("data-rt") === String(runtimeIdStr));
  });
  const box = document.getElementById("altAssetDetailBox");
  if (!box) return;
  const epoch = ++__inspectAltEpoch;
  let d;
  try {
    d = await apiGet(`/api/lifetime/asset-detail?id=${encodeURIComponent(STATE.alt.activeId)}&runtime_id=${encodeURIComponent(runtimeIdStr)}&seq=${curSeq}`);
  } catch (e) {
    if (epoch !== __inspectAltEpoch) return;
    box.innerHTML = `<h3 class="panel-title">🔍 Asset Causal Detail</h3><p style="color:var(--muted);margin-top:8px">${t("该资源在当前时间游标 seq=" + curSeq + " 尚未出生或不可见。", "Asset not yet born at seq=" + curSeq + ".")}</p>`;
    return;
  }
  if (epoch !== __inspectAltEpoch || !box.isConnected) return;
  const o = d.object, fc = o.first_load_cause, w = d.why_not_unloaded;
  const tab = STATE.alt.detailTab;
  const entNames = d.entity_names || {};

  const fmtEntityRef = (kind, id) => {
    const nm = entNames[`${kind}:${id}`] || (kind === "RuntimeAsset" ? entNames[`Asset:${id}`] : "") || "";
    const labelHtml = nm ? `<strong>${esc(nm)}</strong> <span style="font-size:10.5px;opacity:0.8">(${esc(kind)}#${esc(id)})</span>` : `${esc(kind)}#${esc(id)}`;
    if (kind === "RuntimeAsset" || kind === "Asset") {
      return `<a href="javascript:void(0)" style="color:#fbbf24;text-decoration:underline" onclick="STATE.alt.includeDestroyed=true;inspectAltAsset(${eventValue(id)},${curSeq})" title="${t("点击检视该关联资源", "Click to inspect related asset")}">${labelHtml}</a>`;
    }
    if (kind === "Owner") {
      return `<a href="javascript:void(0)" style="color:#38bdf8;text-decoration:underline" onclick="runAltOwnerSim(${eventValue(id)},${curSeq},true)" title="${t("点击模拟释放该 Owner", "Click to simulate releasing this Owner")}">${labelHtml} 🧪</a>`;
    }
    if (kind === "Bundle") {
      return `<a href="javascript:void(0)" style="color:#34d399;text-decoration:underline" onclick="STATE.alt.highlightBundleId=${eventValue(id)};switchModuleView('bundles')" title="${t("点击查看该 AssetBundle 容器", "Click to inspect this AssetBundle")}">${labelHtml} 📦</a>`;
    }
    return labelHtml;
  };

  let subHtml = "";
  if (tab === "holds") {
    subHtml = `<div class="scroll-box" style="max-height:190px"><table class="data"><thead><tr><th>Edge</th><th>Source</th><th>Semantic / Reason</th><th>From Seq</th></tr></thead><tbody>
      ${d.current_incoming_holds.map(e => `<tr><td><code>#${esc(e.edge_id)}</code></td><td>${fmtEntityRef(e.source_kind, e.source_id)}</td><td><span class="badge b-raw">${esc(e.semantic)}</span> ${esc(e.reason)}</td><td style="white-space:nowrap">seq ${e.valid_from_seq}</td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">${t(`seq=${curSeq} 时无活跃入向持有边`, `No active incoming holds at seq=${curSeq}`)}</td></tr>`}
    </tbody></table></div>`;
  } else if (tab === "history") {
    subHtml = `<div class="scroll-box" style="max-height:190px"><table class="data"><thead><tr><th>Edge</th><th>Holder</th><th>State</th><th>[From, To)</th></tr></thead><tbody>
      ${d.historical_holds.map(e => `<tr><td><code>#${esc(e.edge_id)}</code></td><td>${fmtEntityRef(e.source_kind, e.source_id)}</td><td>${esc(e.state)}</td><td style="white-space:nowrap">[${e.valid_from_seq}, ${e.valid_to_seq ?? "∞"})</td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">${t("暂无历史持有记录", "No historical holds")}</td></tr>`}
    </tbody></table></div>`;
  } else if (tab === "deps") {
    subHtml = `<div class="scroll-box" style="max-height:190px"><table class="data"><thead><tr><th>Target</th><th>Semantic</th><th>Slot / Evidence</th></tr></thead><tbody>
      ${d.outgoing_dependencies.concat(d.catalog_dependencies).map(e => `<tr><td>${fmtEntityRef(e.target_kind, e.target_id)}</td><td><span class="badge ${e.semantic === 'CatalogDependency' ? 'b-warn' : 'b-omem'}">${esc(e.semantic)}</span></td><td>${esc(e.slot || "-")} · ${esc(e.evidence)}</td></tr>`).join("") || `<tr><td colspan="3" style="color:var(--muted)">${t("无出向依赖资源", "No outgoing dependencies")}</td></tr>`}
    </tbody></table></div>`;
  } else if (tab === "ops") {
    subHtml = `<div class="scroll-box" style="max-height:190px"><table class="data"><thead><tr><th>Op</th><th>Stage</th><th>Mode</th><th>Seq</th></tr></thead><tbody>
      ${d.related_operations.map(op => `<tr><td><code>op:${esc(op.op_id)}</code></td><td>${esc(op.stage)}</td><td>${esc(op.execution_mode)}</td><td style="white-space:nowrap">${op.begin_seq}..${op.end_seq ?? "..."}</td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">${t("无关联加载操作", "No load operations")}</td></tr>`}
    </tbody></table></div>`;
  } else {
    subHtml = `<div class="scroll-box" style="max-height:190px"><table class="data"><thead><tr><th>Alloc</th><th>Domain</th><th>Bytes</th><th>Live</th></tr></thead><tbody>
      ${d.memory_bindings.map(([e, al]) => `<tr><td><code>alloc:${esc(e.target_id)}</code></td><td>${esc(al?.domain || "-")}</td><td style="white-space:nowrap"><strong>${fmtBytes(al?.bytes || 0)}</strong></td><td>${al && !al.freed_seq ? "✅ Live" : `Freed @${al?.freed_seq ?? "?"}`}</td></tr>`).join("") || `<tr><td colspan="4" style="color:var(--muted)">${t("无显式底层分配绑定", "No explicit allocation bindings")}</td></tr>`}
    </tbody></table></div>`;
  }

  box.innerHTML = `
    <div class="panel-hdr">
      <h3 class="panel-title">🔍 ${esc(o.name)} <span style="color:var(--muted);font-weight:400">[${esc(o.asset_type)}]</span></h3>
      <span class="badge b-pin">${esc(d.ownership_mode)} · ${esc(o.state)}</span>
    </div>
    <div style="font-size:11.5px;color:var(--muted);margin-bottom:8px">RuntimeId: <code>${esc(o.runtime_id)}</code> · ContentId: <code>${esc(o.content_id)}</code> · Sync: <code>${esc(o.sync_status)}</code>${d.duplicate_runtime_ids.length ? ` · <span style="color:#ef4444">${t("同源副本:", "Duplicate copies:")} ${d.duplicate_runtime_ids.map(rid => `<a href="javascript:void(0)" style="color:#f87171;text-decoration:underline" onclick="inspectAltAsset(${eventValue(rid)},${curSeq})">rt:${esc(rid)}</a>`).join(", ")}</span>` : ""}</div>

    <div style="padding:8px 10px;background:#090e1a;border:1px solid var(--border);border-left:3px solid #38bdf8;border-radius:6px;margin-bottom:8px;font-size:12px">
      <div><strong>1. ${t("首次触发加载原因 (不可变历史事实)", "First Load Cause (Immutable History)")}:</strong></div>
      ${fc ? `<div style="margin-top:3px">Owner: <strong>${esc(fc.root_owner_name)}</strong> (<code>${esc(fc.root_intent)}</code>) · Req <code>#${esc(fc.root_request_id)}</code> · seq ${fc.first_seq} (${(fc.first_time_ms / 1000).toFixed(2)}s)</div>` : `<div style="color:var(--muted)">Unknown / PreExisting</div>`}
    </div>

    <div style="padding:8px 10px;background:#090e1a;border:1px solid var(--border);border-left:3px solid #fbbf24;border-radius:6px;margin-bottom:8px;font-size:12px">
      <div><strong>2. ${t("为何未卸载分层诊断", "Why Not Unloaded Verdict")}: <code title="${esc(w.layer)}">${esc(fmtAltWhyLayer(w.layer))}</code></strong></div>
      <div style="margin-top:3px">${esc(t(w.summary_zh, w.summary_en))}</div>
      <div style="color:#6ee7b7;font-size:11px;margin-top:3px">💡 ${esc(t(w.next_investigation_zh, w.next_investigation_en || w.next_investigation_zh))}</div>
    </div>

    <h4 style="margin:6px 0 4px;font-size:12px;color:#fbbf24">⛓ ${t("当前有效根持有路径", "Active Root Holding Paths")} (${d.active_root_paths.length})</h4>
    <div class="scroll-box" style="max-height:110px;padding:7px;background:#090e1a;margin-bottom:8px;font-size:11.5px">
      ${d.active_root_paths.map(p => `<div style="margin-bottom:4px">● ${esc(p.join(" "))}</div>`).join("") || `<span style="color:var(--muted)">${t("无有效持有路径 (Unheld)", "None (Unheld)")}</span>`}
    </div>

    <div class="subtabs" style="margin-bottom:8px">
      <button class="${tab === 'holds' ? 'active' : ''}" onclick="STATE.alt.detailTab='holds';inspectAltAsset(${eventValue(runtimeIdStr)},${curSeq})">Holds (${d.current_incoming_holds.length})</button>
      <button class="${tab === 'history' ? 'active' : ''}" onclick="STATE.alt.detailTab='history';inspectAltAsset(${eventValue(runtimeIdStr)},${curSeq})">History (${d.historical_holds.length})</button>
      <button class="${tab === 'deps' ? 'active' : ''}" onclick="STATE.alt.detailTab='deps';inspectAltAsset(${eventValue(runtimeIdStr)},${curSeq})">Deps (${d.outgoing_dependencies.length + d.catalog_dependencies.length})</button>
      <button class="${tab === 'ops' ? 'active' : ''}" onclick="STATE.alt.detailTab='ops';inspectAltAsset(${eventValue(runtimeIdStr)},${curSeq})">Ops (${d.related_operations.length})</button>
      <button class="${tab === 'mem' ? 'active' : ''}" onclick="STATE.alt.detailTab='mem';inspectAltAsset(${eventValue(runtimeIdStr)},${curSeq})">Allocs (${d.memory_bindings.length})</button>
    </div>
    ${subHtml}`;
}

async function renderAltOwnersSub(container, curSeq) {
  const owners = await apiGet(`/api/lifetime/owners?id=${encodeURIComponent(STATE.alt.activeId)}&seq=${curSeq}`);
  if (STATE.alt.simOwnerId && !STATE.alt.simReport && owners.some(o => String(o.owner_id) === String(STATE.alt.simOwnerId))) {
    try {
      STATE.alt.simReport = await apiPost("/api/lifetime/simulate", {
        session_id: STATE.alt.activeId,
        seq: curSeq,
        drop_owner_ids: [String(STATE.alt.simOwnerId)],
        drop_edge_ids: [],
      });
    } catch (_) {
      STATE.alt.simReport = null;
    }
  }
  const sim = STATE.alt.simReport;

  container.innerHTML = `
    <div class="grid-2">
      <div class="panel">
        <div class="panel-hdr"><h3 class="panel-title">🏛 ${t("业务作用域实例与独占/共享内存 (点击「模拟释放」预测真实去重回收量)", "Business Owners & Release Simulation")} (${owners.length})</h3></div>
        <div class="scroll-box" style="max-height:460px">
          <table class="data">
            <thead><tr><th>Owner</th><th>Status</th><th>Assets</th><th>Exclusive</th><th>Shared</th><th>Action</th></tr></thead>
            <tbody>
              ${owners.map(o => `<tr class="${String(STATE.alt.simOwnerId) === String(o.owner_id) ? 'selected-row' : ''}">
                <td><strong>${esc(o.name)}</strong><div style="font-size:10.5px;color:var(--muted)">${esc(o.owner_type)} · id:${esc(o.owner_id)}</div></td>
                <td><span class="badge ${o.is_active ? 'b-ok' : (o.direct_holds_count > 0 ? 'b-crit' : 'b-snap')}">${o.is_active ? "Active" : (o.direct_holds_count > 0 ? "Closed+Leaking!" : "Closed")}</span></td>
                <td style="white-space:nowrap">${o.reachable_assets_count} (direct ${o.direct_holds_count})</td>
                <td style="white-space:nowrap"><strong style="color:#22c55e">${fmtBytes(o.exclusive_alloc_bytes)}</strong></td>
                <td style="white-space:nowrap;color:#fbbf24">${fmtBytes(o.shared_alloc_bytes)}</td>
                <td style="white-space:nowrap"><button class="chip ${String(STATE.alt.simOwnerId) === String(o.owner_id) ? 'active' : ''}" onclick="runAltOwnerSim(${eventValue(o.owner_id)},${curSeq},false)">🧪 ${t("模拟释放", "Simulate")}</button></td>
              </tr>`).join("")}
            </tbody>
          </table>
        </div>
      </div>

      <div class="panel">
        <h3 class="panel-title" style="margin-bottom:8px">🧪 Reach(G, R) \\ Reach(G - E', R) ${t("去重释放模拟报告", "Release Simulation Result")}</h3>
        ${sim ? `
          <div class="kpis">
            <div class="kpi"><div class="lbl">${t("逻辑失去全部持有的资源", "Logically Unheld")}</div><div class="val">${sim.logically_unheld_assets.length}</div><div class="sub">Est: ${fmtBytes(sim.logically_unheld_estimated_bytes)}</div></div>
            <div class="kpi"><div class="lbl">${t("预计可回收唯一分配内存", "Reclaimable UniqueMem")}</div><div class="val" style="color:#22c55e">${fmtBytes(sim.estimated_reclaimable_bytes)}</div><div class="sub">${sim.estimated_reclaimable_allocations.length} unique AllocationIds</div></div>
          </div>
          <h4 style="margin:8px 0 5px;font-size:12px;color:#22c55e">✅ ${t("可彻底释放的独占资源 (点击查看因果详情)", "Unheld Assets (Click to inspect)")} (${sim.logically_unheld_assets.length})</h4>
          <div class="scroll-box" style="max-height:150px;margin-bottom:10px"><table class="data"><tbody>
            ${sim.logically_unheld_assets.map(a => `<tr class="clickable" onclick="jumpToAltAsset(${eventValue(a.runtime_id)},false)"><td><code>rt:${esc(a.runtime_id)}</code> <strong>${esc(a.name)}</strong> [${esc(a.asset_type)}]</td><td style="white-space:nowrap">${fmtBytes(a.unique_alloc_bytes || a.estimated_bytes)}</td></tr>`).join("") || `<tr><td style="color:var(--muted)">${t("0 个资源完全失去持有", "0 assets become completely unheld")}</td></tr>`}
          </tbody></table></div>
          <h4 style="margin:8px 0 5px;font-size:12px;color:#f59e0b">🔒 ${t("仍被其他共持根阻塞而无法回收的共享资源 (点击查看共持边)", "Still Blocked by Co-Owners (Click to inspect)")} (${sim.still_blocked_assets.length})</h4>
          <div class="scroll-box" style="max-height:150px"><table class="data"><tbody>
            ${sim.still_blocked_assets.map(([name, blockers]) => {
              const cleanName = String(name || "").replace(/\s*\[[^\]]+\]\s*$/, "");
              return `<tr class="clickable" onclick="STATE.alt.assetSearch=${eventValue(cleanName)};STATE.alt.selectedRuntimeId=null;switchModuleView('assets')"><td><strong>${esc(name)}</strong></td><td>${t("共持阻塞:", "Held by:")} <span style="color:#fcd34d">${esc(blockers.join(", "))}</span></td></tr>`;
            }).join("") || `<tr><td style="color:var(--muted)">${t("无其他共持根阻塞", "No shared blockers")}</td></tr>`}
          </tbody></table></div>
        ` : `<p style="color:var(--muted)">${t("← 点击左侧任意业务域的「🧪 模拟释放」，自动计算移除该业务域全部持有边后逻辑失持的资源与去重后的可释放唯一内存分配，并列出被其他模块共持阻塞的资源。", "← Click 'Simulate' on any Owner on the left.")}</p>`}
      </div>
    </div>`;
}

async function runAltOwnerSim(ownerIdStr, curSeq, switchToOwners) {
  STATE.alt.simOwnerId = String(ownerIdStr);
  try {
    STATE.alt.simReport = await apiPost("/api/lifetime/simulate", {
      session_id: STATE.alt.activeId,
      seq: curSeq,
      drop_owner_ids: [String(ownerIdStr)],
      drop_edge_ids: [],
    });
  } catch (e) {
    STATE.alt.simReport = null;
  }
  if (switchToOwners) {
    STATE.alt.view = "owners";
    syncHash();
  }
  await renderApp();
}

async function renderAltBundlesSub(container, curSeq) {
  const bundles = await apiGet(`/api/lifetime/bundles?id=${encodeURIComponent(STATE.alt.activeId)}&seq=${curSeq}`);
  const nonEmpty = bundles.filter(b => b.live_member_objects_count > 0 || b.unloaded_with_false || String(STATE.alt.highlightBundleId) === String(b.bundle_id));
  const canFilter = nonEmpty.length > 0 && nonEmpty.length < bundles.length;
  const shown = (canFilter && STATE.alt.hideEmptyBundles) ? nonEmpty : bundles;
  container.innerHTML = `
    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title">📦 AssetBundle ${t("容器状态、内部存活对象与跨模块卸载阻碍", "Containers, Live Members & Unload Blockers")} (${shown.length}/${bundles.length})</h3>
        ${canFilter ? `<button class="chip ${STATE.alt.hideEmptyBundles ? 'active' : ''}" onclick="STATE.alt.hideEmptyBundles=!STATE.alt.hideEmptyBundles;renderAltBundlesSub(document.getElementById('altSubView'),${curSeq})">${STATE.alt.hideEmptyBundles ? t(`显示全部 ${bundles.length} 个 Bundle (含 0 驻留依赖包)`, `Show All ${bundles.length} Bundles`) : t(`仅看有驻留子对象 / 异常卸载 (${nonEmpty.length})`, `Active Members / Unload(false) Only (${nonEmpty.length})`)}</button>` : ""}
      </div>
      <div class="scroll-box" style="max-height:450px">
        <table class="data">
          <thead><tr><th>Bundle</th><th>Container Status</th><th>Container Size</th><th>Live Member Objects</th><th>External Blocking Owners</th></tr></thead>
          <tbody>
            ${shown.map(b => `<tr class="clickable ${String(STATE.alt.highlightBundleId) === String(b.bundle_id) ? 'selected-row' : ''}" onclick="STATE.alt.assetSearch=${eventValue(b.bundle_name)};STATE.alt.selectedRuntimeId=null;switchModuleView('assets')" title="${t("点击按 Bundle 名检索内部存活成员", "Click to filter live member assets")}">
              <td><code>#${esc(b.bundle_id)}</code> <strong>${esc(b.bundle_name)}</strong></td>
              <td><span class="badge ${b.is_open ? 'b-ok' : (b.unloaded_with_false ? 'b-warn' : 'b-snap')}">${b.is_open ? "Open" : (b.unloaded_with_false ? "Closed via Unload(false)!" : "Unloaded(true)")}</span></td>
              <td style="white-space:nowrap">${fmtBytes(b.container_bytes)}</td>
              <td style="white-space:nowrap"><strong>${b.live_member_objects_count}</strong> (${fmtBytes(b.live_member_estimated_bytes)})</td>
              <td>${esc(b.external_blocking_owners.join(", ") || "-")}</td>
            </tr>`).join("")}
          </tbody>
        </table>
      </div>
    </div>`;
}

async function renderAltPreloadSub(container, curSeq) {
  const pr = await apiGet(`/api/lifetime/preloads?id=${encodeURIComponent(STATE.alt.activeId)}&seq=${curSeq}`);
  const fmtClaimStatus = st => st === "Claimed" ? t("已申领 (Claimed)", "Claimed") : (st === "RightTruncated" ? t("未结束截断", "RightTruncated") : t("未申领浪费", "Unclaimed"));
  container.innerHTML = `
    <div class="warn-banner">⚠ ${esc(t(pr.experimental_sync_mode_warning_zh, pr.experimental_sync_mode_warning_en || pr.experimental_sync_mode_warning_zh))}</div>
    <div class="kpis">
      <div class="kpi"><div class="lbl">${t("预加载总资产数", "Preloaded Assets")}</div><div class="val">${pr.total_preloaded_assets}</div></div>
      <div class="kpi"><div class="lbl">${t("已被后续业务申领 (Claimed)", "Claimed")}</div><div class="val" style="color:#22c55e">${pr.claimed_count}</div></div>
      <div class="kpi"><div class="lbl">${t("全程未申领浪费 (Unclaimed)", "Unclaimed")}</div><div class="val" style="color:${pr.unclaimed_count > 0 ? '#ef4444' : '#22c55e'}">${pr.unclaimed_count}</div><div class="sub">${t("未结束截断", "RightTruncated")}: ${pr.right_truncated_count}</div></div>
      <div class="kpi"><div class="lbl">${t("纯预加载独占驻留积分成本", "Exclusive Preload Cost")}</div><div class="val" style="color:#fbbf24">${fmtByteSeconds(pr.total_exclusive_preload_mib_seconds)}</div><div class="sub">${t("仅统计无其他业务根共持的时间片积分", "Piecewise exclusive integral")}</div></div>
    </div>
    <div class="panel">
      <div class="scroll-box" style="max-height:420px">
        <table class="data">
          <thead><tr><th>Asset</th><th>Preload Owner</th><th>Status</th><th>Size</th><th>Ready &rarr; First Demand (Lead)</th><th>Exclusive Cost</th></tr></thead>
          <tbody>
            ${pr.rows.map(r => `<tr class="clickable" onclick="jumpToAltAsset(${eventValue(r.runtime_id)},true)">
              <td><code>rt:${esc(r.runtime_id)}</code> <strong>${esc(r.name)}</strong> [${esc(r.asset_type)}]</td>
              <td>${esc(r.preload_owner)}</td>
              <td><span class="badge ${r.claim_status === 'Claimed' ? 'b-ok' : (r.claim_status === 'RightTruncated' ? 'b-warn' : 'b-crit')}">${esc(fmtClaimStatus(r.claim_status))}</span></td>
              <td style="white-space:nowrap">${fmtBytes(r.attributed_bytes)}</td>
              <td style="white-space:nowrap">${(r.ready_time_ms / 1000).toFixed(2)}s &rarr; ${r.first_demand_time_ms != null ? `${(r.first_demand_time_ms / 1000).toFixed(2)}s (+${(r.lead_time_ms / 1000).toFixed(1)}s)` : t("待申领 / 未申领", "Pending / Unclaimed")}</td>
              <td style="white-space:nowrap"><strong style="color:#fbbf24">${fmtByteSeconds(r.exclusive_preload_mib_seconds)}</strong></td>
            </tr>`).join("") || `<tr><td colspan="6" style="text-align:center;color:var(--muted);padding:20px">${t("当前会话暂无预加载记录", "No preload records in this session")}</td></tr>`}
          </tbody>
        </table>
      </div>
    </div>`;
}

async function renderAltDiagnosticsSub(container, curSeq) {
  const diags = await apiGet(`/api/lifetime/diagnostics?id=${encodeURIComponent(STATE.alt.activeId)}&seq=${curSeq}`);
  container.innerHTML = `
    <div class="panel">
      <div class="panel-hdr">
        <h3 class="panel-title">🩺 ${t("基于因果账本证据的自动诊断清单 (点击跳转取证，不丢失当前时间游标 seq)", "Evidence-Backed Causal Diagnostics")} (${diags.length})</h3>
        <a class="btn btn-primary" href="/api/lifetime/export?id=${encodeURIComponent(STATE.alt.activeId)}&kind=csv&seq=${curSeq}" download="${esc(STATE.alt.activeId)}_diagnostics.csv">⬇ ${t("导出问题单 CSV", "Export CSV")}</a>
      </div>
      <div class="scroll-box" style="max-height:480px">
        <table class="data">
          <thead><tr><th>Severity / Rule</th><th>Finding &amp; Evidence</th><th>Impact</th><th>Action</th></tr></thead>
          <tbody>
            ${diags.map(d => {
              const rowAct = d.target_runtime_id
                ? `jumpToAltAsset('${esc(d.target_runtime_id)}',true)`
                : (d.target_owner_id ? `runAltOwnerSim('${esc(d.target_owner_id)}',${curSeq},true)` : "");
              return `<tr ${rowAct ? `class="clickable" onclick="${rowAct}"` : ""}>
                <td style="white-space:nowrap"><span class="badge ${d.severity === 'Critical' ? 'b-crit' : (d.severity === 'Warning' ? 'b-warn' : 'b-snap')}">${esc(d.severity)}</span><div style="font-size:10.5px;margin-top:3px"><code>${esc(d.rule_id)}</code></div></td>
                <td><strong>${esc(t(d.title_zh, d.title_en || d.title_zh))}</strong><div style="font-size:11.5px;color:#fcd34d;margin-top:2px">${esc(d.evidence)}</div><div style="font-size:11.5px;color:var(--muted);margin-top:2px">💡 ${esc(t(d.recommendation_zh, d.recommendation_en || d.recommendation_zh))}</div></td>
                <td style="white-space:nowrap"><strong>${fmtBytes(d.estimated_impact_bytes)}</strong></td>
                <td style="white-space:nowrap" onclick="event.stopPropagation()">
                  ${d.target_runtime_id ? `<button class="chip" onclick="jumpToAltAsset(${eventValue(d.target_runtime_id)},true)">🔍 ${t("查资源", "Asset")}</button>` : ""}
                  ${d.target_owner_id ? `<button class="chip" onclick="runAltOwnerSim(${eventValue(d.target_owner_id)},${curSeq},true)">🧪 ${t("模拟释放", "Sim")}</button>` : ""}
                </td>
              </tr>`;
            }).join("") || `<tr><td colspan="4" style="color:#22c55e;text-align:center;padding:24px">${t(`seq=${curSeq} 时未检测到因果泄漏或异常`, `No causal issues detected at seq=${curSeq}`)}</td></tr>`}
          </tbody>
        </table>
      </div>
    </div>`;
}

async function renderAltCompareView(container) {
  const as = STATE.alt;
  container.innerHTML = '<div id="altCompBox"></div>';
  const cmp = await apiGet(`/api/lifetime/compare?left=${encodeURIComponent(as.compLeft)}&right=${encodeURIComponent(as.compRight)}`);
  container.querySelector("#altCompBox").innerHTML = `
    ${cmp.policy_warning ? `<div class="warn-banner">⚠ ${esc(cmp.policy_warning)}</div>` : ""}
    <div class="kpis">
      <div class="kpi"><div class="lbl">Peak Unique Alloc A &rarr; B</div><div class="val">${fmtBytes(cmp.peak_unique_bytes_a)} &rarr; ${fmtBytes(cmp.peak_unique_bytes_b)}</div><div class="sub">Delta: ${fmtSignedBytes(cmp.delta_peak_bytes)}</div></div>
      <div class="kpi"><div class="lbl">Exclusive Preload Cost A &rarr; B</div><div class="val">${fmtByteSeconds(cmp.preload_mib_s_a)} &rarr; ${fmtByteSeconds(cmp.preload_mib_s_b)}</div></div>
    </div>
    <div class="panel">
      <h3 class="panel-title" style="margin-bottom:8px">ContentId Alignment Deltas (${cmp.content_diffs.length})</h3>
      <div class="scroll-box" style="max-height:380px"><table class="data"><thead><tr><th>ContentId</th><th>Asset</th><th>Live Copies (A&rarr;B)</th><th>Delta Bytes</th><th>First Trigger in B</th></tr></thead><tbody>
        ${cmp.content_diffs.map(c => {
          const targetSid = c.live_count_b > 0 ? as.compRight : as.compLeft;
          return `<tr class="clickable" onclick="STATE.alt.activeId=${eventValue(targetSid)};STATE.alt.seq=null;STATE.alt.includeDestroyed=true;STATE.alt.assetSearch=${eventValue(c.name)};STATE.alt.selectedRuntimeId=null;switchModuleView('assets')"><td><code>cid:${esc(c.content_id)}</code></td><td><strong>${esc(c.name)}</strong> [${esc(c.asset_type)}]</td><td style="white-space:nowrap">${c.live_count_a} &rarr; ${c.live_count_b}</td><td style="white-space:nowrap;font-weight:700;color:${c.delta_bytes > 0 ? '#ef4444' : '#22c55e'}">${fmtSignedBytes(c.delta_bytes)}</td><td>${esc(c.first_owner_b)}</td></tr>`;
        }).join("") || `<tr><td colspan="5" style="text-align:center;color:#22c55e;padding:24px">${t("两份会话存活 ContentId 集合一致（0 差异）", "Zero ContentId residency differences")}</td></tr>`}
      </tbody></table></div>
    </div>`;
}

function fitCanvasText(ctx, text, maxW) {
  const s = String(text ?? "");
  if (!s || maxW <= 6) return "";
  if (ctx.measureText(s).width <= maxW) return s;
  const ell = "…";
  const ellW = ctx.measureText(ell).width;
  if (maxW <= ellW + 2) return "";
  let lo = 0, hi = s.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (ctx.measureText(s.slice(0, mid)).width + ellW <= maxW) lo = mid;
    else hi = mid - 1;
  }
  return lo > 0 ? s.slice(0, lo) + ell : "";
}

function setupHiDpiCanvas(cv, overrideHeight) {
  const dpr = window.devicePixelRatio || 1;
  const w = Math.max(Math.floor(cv.clientWidth || cv.parentElement?.clientWidth || 600), 300);
  if (!cv.dataset.cssHeight) {
    cv.dataset.cssHeight = String(Number(cv.getAttribute("height") || 220));
  }
  const h = overrideHeight || Number(cv.dataset.cssHeight) || 220;
  cv.style.height = h + "px";
  const targetW = Math.round(w * dpr);
  const targetH = Math.round(h * dpr);
  if (cv.width !== targetW) cv.width = targetW;
  if (cv.height !== targetH) cv.height = targetH;
  const ctx = cv.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { ctx, w, h };
}

function cpuTimelineCeiling(timeline,reference,fullScale) {
  const values=timeline.map(p=>p.frame_ms).filter(v=>Number.isFinite(v)&&v>=0);
  if(!values.length)return reference||1;
  let sum=0,max=0;
  for(const v of values){sum+=v;max=Math.max(max,v);}
  if(fullScale)return Math.max(1,max*1.04,reference||0);
  const mean=sum/values.length, sorted=values.sort((a,b)=>a-b);
  const m=Math.floor(sorted.length/2), p50=sorted.length%2?sorted[m]:(sorted[m-1]+sorted[m])/2;
  const base=p50>0&&mean>p50*1.25?p50:mean;
  return Math.max(1,Math.ceil(base*1.2/5)*5,(reference||0)*1.02);
}
function cpuZoomWindow(count,first,span,next,ratio) {
  next=Math.min(count,Math.max(1,next));
  let at;
  if(next>span&&first<=0)at=0;
  else if(next>span&&first+span>=count)at=count-next;
  else at=Math.round(first+ratio*(span-next));
  return {first:Math.max(0,Math.min(count-next,at)),span:next};
}
function drawBrushableFrameTimeline(cv, detail, rs=STATE.raw, onRange=setRawFrameRange) {
  if(!cv||!detail.timeline.length)return;
  const timeline=detail.timeline, count=timeline.length;
  const selected=detail.selected, selectedLo=selected[0]?.frame_index,selectedHi=selected.at(-1)?.frame_index;
  const L=45,R=14,T=13,B=21;
  let width=1, first=rs.detailViewport?.first||0, span=Math.min(count,rs.detailViewport?.span||count);
  first=Math.max(0,Math.min(first,count-span));
  let start=null, end=null;
  const render=()=>{
    const {ctx,w,h}=setupHiDpiCanvas(cv);width=w;const usable=Math.max(1,w-L-R), ph=h-T-B;
    const ceiling=cpuTimelineCeiling(timeline,detail.reference,rs.fullTimelineScale);
    const bw=usable/span, y=ms=>T+ph*(1-ms/ceiling);
    ctx.clearRect(0,0,w,h);
    ctx.fillStyle="#94a3b8";ctx.font="10px sans-serif";ctx.fillText(ceiling.toFixed(ceiling<5?1:0)+" ms",2,T+4);ctx.fillText("0",23,h-B);
    const firstInDrag=start!=null?Math.min(start,end):null, lastInDrag=start!=null?Math.max(start,end):null;
    const color=p=>detail.reference==null?"#64748b":p.frame_ms<=detail.reference?"#22c55e":"#f59e0b";
    // At full view group display columns by pixel and retain the highest bar per column,
    // including an overflow marker. Frame hit-testing still uses the original frame list.
    const columns=new Map();
    for(let j=0;j<span;j++){
      const i=first+j,p=timeline[i], x=L+j*bw;
      if(!p)break;
      const key=bw>=1?j:Math.floor(x);
      const prev=columns.get(key);
      const active=start==null ? Boolean(rs.frameRange&&p.frame_index>=selectedLo&&p.frame_index<=selectedHi) : i>=firstInDrag&&i<=lastInDrag;
      const focused=p.frame_index===rs.focusFrame;
      if(!prev)columns.set(key,{p,x,active,focused});
      else {if(p.frame_ms>prev.p.frame_ms)prev.p=p;prev.active ||=active;prev.focused ||=focused;}
    }
    for(const {p,x,active,focused} of columns.values()) {
      const top=y(Math.min(ceiling,p.frame_ms));const cw=Math.max(1,bw-1);
      if(active){ctx.fillStyle="rgba(56,189,248,.20)";ctx.fillRect(x,T,Math.max(1,bw),ph);}
      ctx.fillStyle=color(p);ctx.fillRect(x,top,cw,Math.max(1,h-B-top));
      if(p.frame_ms>ceiling) {
        ctx.fillStyle="#f472b6";ctx.fillRect(x,T,cw,3);
        if(bw>34){ctx.fillText(`↑${p.frame_ms.toFixed(0)}`,x+1,T+12);}
      }
      if(focused){ctx.strokeStyle="#e0f2fe";ctx.lineWidth=1.5;ctx.strokeRect(x,T,cw,ph);}
    }
    if(detail.reference!=null){
      const ry=y(detail.reference); ctx.strokeStyle="#e2e8f0";ctx.lineWidth=1;
      ctx.setLineDash([4,4]);ctx.beginPath();ctx.moveTo(L,ry);ctx.lineTo(w-R,ry);ctx.stroke();ctx.setLineDash([]);
      ctx.fillStyle="#e2e8f0";ctx.fillText(detail.reference.toFixed(1),3,Math.min(h-B-13,Math.max(T+17,ry+3)));
    }
    ctx.fillStyle="#94a3b8";ctx.fillText("#"+timeline[first].frame_index,L,h-4);
    ctx.fillText("#"+timeline[first+span-1].frame_index,Math.max(L,w-R-42),h-4);
    cv.dataset.visibleCount=String(span);cv.dataset.visibleStart=String(timeline[first].frame_index);
    cv.dataset.axisMax=String(ceiling);
  };
  const ratio=ev=>Math.max(0,Math.min(1,(ev.clientX-cv.getBoundingClientRect().left-L)/Math.max(1,width-L-R)));
  const pos=ev=>first+Math.min(span-1,Math.floor(ratio(ev)*span));
  const finish=()=>{
    if(start==null)return;
    const a=timeline[Math.min(start,end)].frame_index,b=timeline[Math.max(start,end)].frame_index;
    start=end=null;hideTip();onRange(`${a}..${b}`);
  };
  cv.onpointerdown=ev=>{if(ev.button!==0)return;start=end=pos(ev);cv.setPointerCapture?.(ev.pointerId);render();};
  cv.onpointermove=ev=>{
    const i=pos(ev),p=timeline[i];
    const digits=detail.precision??2;
    const delta=detail.reference==null?"":` · ${p.frame_ms>detail.reference?"+":""}${(p.frame_ms-detail.reference).toFixed(digits)} ms vs target`;
    showTip(ev,`#${p.frame_index} · ${p.frame_ms.toFixed(digits)} ms${delta}`);
    if(start!=null){end=i;render();}
  };
  cv.onpointerup=ev=>{if(start!=null){end=pos(ev);finish();}};
  cv.onpointercancel=()=>{start=end=null;render();};
  cv.onpointerleave=hideTip;
  cv.onwheel=ev=>{
    if(start!=null||!ev.deltaY)return;
    ev.preventDefault();
    const min=Math.min(count,Math.max(1,Math.floor(Math.max(1,width-L-R)/14)));
    const factor=ev.deltaY>0?1.24:0.8;
    const next=Math.min(count,Math.max(min,Math.round(span*factor)));
    const interval=cpuZoomWindow(count,first,span,next,ratio(ev));
    ({first,span}=interval);rs.detailViewport=interval;render();
  };
  detail.revealFrame=frame=>{
    if(frame==null)return;
    const i=timeline.findIndex(p=>p.frame_index===frame);
    if(i<0||i>=first&&i<first+span)return;
    first=Math.max(0,Math.min(count-span,i-Math.floor(span/2)));
    rs.detailViewport={first,span};
  };
  detail.redrawTimeline=render;
  render();
  cv.cpuTimelinePaint=render;
  if(!cv.cpuTimelineRedrawBound){
    cv.cpuTimelineRedrawBound=true;
    window.__canvasRedraws.push(()=>{if(cv.isConnected)cv.cpuTimelinePaint();});
  }
}

function drawHistogramAndBoxPlot(cv, d) {
  if (!cv || !d.histogram.length) return;
  const { ctx, w, h } = setupHiDpiCanvas(cv);
  const padL = 26, padR = 14, padT = 34, padB = 24;
  const pw = w - padL - padR, ph = h - padT - padB;
  const lo = d.histogram[0].range_start_ms, hi = d.histogram[d.histogram.length - 1].range_end_ms;
  const span = Math.max(0.01, hi - lo);
  const xOf = ms => padL + ((ms - lo) / span) * pw;

  const by = 14;
  ctx.strokeStyle = "#94a3b8"; ctx.lineWidth = 1.5;
  ctx.beginPath(); ctx.moveTo(xOf(d.min_ms), by); ctx.lineTo(xOf(d.max_ms), by); ctx.stroke();
  ctx.fillStyle = "rgba(56,189,248,0.3)";
  const q1x = xOf(d.q1_ms), q3x = xOf(d.q3_ms);
  ctx.fillRect(q1x, by - 7, Math.max(3, q3x - q1x), 14);
  ctx.strokeStyle = "#38bdf8"; ctx.strokeRect(q1x, by - 7, Math.max(3, q3x - q1x), 14);
  ctx.strokeStyle = "#facc15"; ctx.beginPath(); ctx.moveTo(xOf(d.median_ms), by - 9); ctx.lineTo(xOf(d.median_ms), by + 9); ctx.stroke();

  const maxPct = Math.max(1, ...d.histogram.map(b => b.percentage));
  const bw = pw / d.histogram.length;
  const bars = [];
  d.histogram.forEach((b, i) => {
    const bh = (b.percentage / maxPct) * ph;
    const x = padL + i * bw;
    ctx.fillStyle = "#3b82f6";
    ctx.fillRect(x + 2, padT + ph - bh, Math.max(2, bw - 4), bh);
    bars.push({ b, x: x + 2, y: padT, w: Math.max(2, bw - 4), h: ph });
    if (i % 2 === 0) {
      ctx.fillStyle = "#94a3b8"; ctx.font = "10px sans-serif";
      ctx.fillText(b.range_start_ms.toFixed(1), x + 2, h - 6);
    }
  });
  cv.onmousemove = ev => {
    const r = cv.getBoundingClientRect();
    const mx = ev.clientX - r.left;
    const hit = bars.find(it => mx >= it.x && mx <= it.x + it.w);
    if (hit) showTip(ev, `${hit.b.range_start_ms.toFixed(2)} ~ ${hit.b.range_end_ms.toFixed(2)} ms\nCount: ${hit.b.count} frames (${hit.b.percentage.toFixed(1)}%)\nSample frames: #${hit.b.sample_frames.join(", #")}\n${t("(点击柱条直接定位该耗时区间样本帧)", "(Click bar to inspect sample frames)")}`);
    else hideTip();
  };
  cv.onclick = ev => {
    const r = cv.getBoundingClientRect();
    const mx = ev.clientX - r.left;
    const hit = bars.find(it => mx >= it.x && mx <= it.x + it.w);
    if (hit && hit.b.sample_frames && hit.b.sample_frames.length) {
      hideTip();
      jumpRawToSpikeFrame(STATE.raw.activeId, hit.b.sample_frames[0]);
    }
  };
  cv.onmouseleave = hideTip;
}

function drawDualHistogram(cv, bins) {
  if (!cv || !bins.length) return;
  const { ctx, w, h } = setupHiDpiCanvas(cv);
  const padL = 24, padR = 12, padT = 14, padB = 24;
  const pw = w - padL - padR, ph = h - padT - padB;
  const maxP = Math.max(1, ...bins.map(b => Math.max(b.left_pct, b.right_pct)));
  const bw = pw / bins.length;
  bins.forEach((b, i) => {
    const x = padL + i * bw;
    const hl = (b.left_pct / maxP) * ph, hr = (b.right_pct / maxP) * ph;
    ctx.fillStyle = "rgba(56,189,248,0.72)";
    ctx.fillRect(x + 2, padT + ph - hl, Math.max(2, bw / 2 - 2), hl);
    ctx.fillStyle = "rgba(249,115,22,0.8)";
    ctx.fillRect(x + bw / 2, padT + ph - hr, Math.max(2, bw / 2 - 2), hr);
    if (i % 2 === 0) {
      ctx.fillStyle = "#94a3b8"; ctx.font = "10px sans-serif";
      ctx.fillText(b.range_start_ms.toFixed(1), x, h - 6);
    }
  });
}

const CAT_PALETTE = {
  Scripts: "#eab308", Render: "#3b82f6", "UI Render": "#ec4899", UI: "#ec4899", GUI: "#f43f5e",
  Physics: "#22c55e", Animation: "#a855f7", PlayerLoop: "#0284c7", Jobs: "#14b8a6", Root: "#334155",
};
function flameColor(node, isDiff, highlightTerm) {
  if (highlightTerm && node.name.toLowerCase().includes(highlightTerm)) return "#f59e0b";
  if (isDiff) {
    const d = node.delta_avg_ms || 0;
    if (Math.abs(d) < 0.005) return "#475569";
    const alpha = Math.min(0.95, 0.35 + Math.min(Math.abs(d) / 1.5, 1) * 0.6);
    return d > 0 ? `rgba(239,68,68,${alpha})` : `rgba(14,165,233,${alpha})`;
  }
  return CAT_PALETTE[node.category] || "#6366f1";
}

function treeMaxDepth(node) {
  if (!node.children || !node.children.length) return 1;
  let m = 0;
  for (const ch of node.children) m = Math.max(m, treeMaxDepth(ch));
  return 1 + m;
}

function mountInteractiveFlameCanvas(cv, rootNode, isDiff, crumbsEl, resetBtn, searchInp, onLeafOrDblClick, detail=null) {
  if (!cv || !rootNode) return;
  let stack = [rootNode];
  const parents=new WeakMap();
  let boxes = [];
  let lastClickedNode = null;
  const rowH = 22, horizontal=detail?.horizontal===true, pad=horizontal?6:2;
  const maxZoom=128, clearTargetPx=36;
  let start=0, span=1, plotW=1, pan=null, suppressClick=false;
  const clamp=(v,lo,hi)=>Math.min(hi,Math.max(lo,v));
  const resetView=()=>{start=0;span=1;};

  const updateCrumbs = () => {
    if (!crumbsEl) return;
    crumbsEl.innerHTML = stack.map((n, i) => `<span class="crumb-item" data-idx="${i}">${esc(n.name)}</span>`).join(" / ");
    crumbsEl.querySelectorAll(".crumb-item").forEach(el => {
      el.onclick = () => { hideTip(); stack = stack.slice(0, Number(el.dataset.idx) + 1); resetView(); render(); };
    });
    const swBtn = document.getElementById(isDiff ? "diffFlameSandwichBtn" : "flameFocusSandwichBtn");
    if (swBtn) {
      const cur = stack[stack.length - 1];
      const actionable = stack.length > 1 && cur && cur.name && !/^\[.*\]$/.test(cur.name) && !cur.name.startsWith("All ") && !cur.name.startsWith("Diff");
      if (actionable) {
        swBtn.style.display = "inline-flex";
        swBtn.onclick = () => {
          if (onLeafOrDblClick) onLeafOrDblClick(cur);
          else jumpRawToSandwich(cur.name);
        };
      } else {
        swBtn.style.display = "none";
      }
    }
  };

  const render = () => {
    updateCrumbs();
    const cur = stack[stack.length - 1];
    const maxD = stack.length-1+Math.min(26, treeMaxDepth(cur));
    const dynH = Math.max(210, maxD * (rowH + 2) + 14);
    const { ctx, w, h } = setupHiDpiCanvas(cv, dynH);
    ctx.clearRect(0,0,w,h);
    boxes = [];
    plotW=Math.max(1,w-2*pad);
    if(horizontal){cv.dataset.xZoom=String(1/span);cv.dataset.xStart=String(start);cv.dataset.xPadding=String(pad);}
    const hl = isDiff ? "" : (STATE.raw.flameSearch || "").trim().toLowerCase();
    const totVal = n => isDiff ? Math.max(n.right_avg_ms, n.left_avg_ms, 0.0001) : Math.max(n.total_ms, 0.0001);

    function walk(node, x, width, depth, ancestor=false) {
      const y = depth * (rowH + 2) + 4;
      if (y > h || width < 1.2 || x+width<=pad || x>=w-pad) return;
      const drawX=Math.max(x,pad), pixelWidth=Math.min(x+width,w-pad)-drawX;
      ctx.fillStyle = flameColor(node, isDiff, hl);
      ctx.fillRect(drawX, y, Math.max(0, pixelWidth - 1), rowH);
      if ((hl && node.name.toLowerCase().includes(hl)) || (detail?.markerId!=null && detail.markerId===node.marker_id)) {
        ctx.strokeStyle = "#fff"; ctx.lineWidth = 1.5; ctx.strokeRect(drawX + 0.5, y + 0.5, Math.max(0, pixelWidth - 2), rowH - 1);
      }
      if (pixelWidth > 40) {
        ctx.fillStyle = "#f8fafc"; ctx.font = "11px sans-serif";
        const lbl = isDiff ? `${node.name} (${node.delta_avg_ms >= 0 ? '+' : ''}${node.delta_avg_ms.toFixed(2)}ms)` : `${node.name} (${node.avg_frame_ms.toFixed(2)}ms/f)`;
        const fit = fitCanvasText(ctx, lbl, pixelWidth - 8);
        if (fit) ctx.fillText(fit, drawX + 4, y + 15);
      }
      boxes.push({ node, x:drawX, y, w:pixelWidth, sourceWidth:width, h: rowH });
      if(ancestor)return;
      let cx = x;
      const pTot = totVal(node);
      for (const ch of (node.children || [])) {
        const childPx = Math.min(width - (cx - x), (totVal(ch) / pTot) * width);
        if (childPx >= 1.2) {parents.set(ch,node);walk(ch, cx, childPx, depth + 1);}
        cx += childPx;
      }
    }
    ctx.globalAlpha=.58;
    stack.slice(0,-1).forEach((n,i)=>walk(n,pad,plotW,i,true));
    ctx.globalAlpha=1;
    walk(cur, pad-start*plotW/span, plotW/span, stack.length-1);
  };
  render();
  window.__canvasRedraws.push(() => { if (cv.isConnected) render(); });

  if (resetBtn) resetBtn.onclick = () => { hideTip(); stack = [rootNode]; resetView(); render(); };
  if (searchInp) searchInp.oninput = () => { STATE.raw.flameSearch = searchInp.value; render(); };

  const hit = ev => {
    const r = cv.getBoundingClientRect();
    const mx = ev.clientX - r.left, my = ev.clientY - r.top;
    return boxes.find(b => mx >= b.x && mx <= b.x + b.w && my >= b.y && my <= b.y + b.h);
  };
  if(horizontal){
    cv.onwheel=ev=>{
      if(ev.deltaY===0||ev.shiftKey)return;
      ev.preventDefault();
      const b=hit(ev), ratio=clamp((ev.clientX-cv.getBoundingClientRect().left-pad)/plotW,0,1);
      // At a narrow Marker, cap the zoom once its box is selectable.
      // Over an already-wide region or background the global cap still applies.
      const narrow=b&&b.node.marker_id!=null&&b.sourceWidth*span<clearTargetPx;
      const floor=b&&narrow?Math.max(1/maxZoom,b.sourceWidth*span/clearTargetPx):1/maxZoom;
      const next=ev.deltaY<0?Math.min(span,clamp(span*.78,floor,1)):clamp(span*1.28,1/maxZoom,1);
      const anchor=start+ratio*span;
      start=clamp(anchor-ratio*next,0,1-next);span=next;hideTip();render();
    };
    cv.onpointerdown=ev=>{
      if(!(ev.button===1||ev.button===0&&ev.shiftKey))return;
      ev.preventDefault();cv.setPointerCapture?.(ev.pointerId);
      pan={x:ev.clientX,start};suppressClick=true;hideTip();
    };
    cv.onpointermove=ev=>{
      if(!pan)return;
      start=clamp(pan.start-(ev.clientX-pan.x)*span/plotW,0,1-span);render();
    };
    const finish=()=>{pan=null;setTimeout(()=>{suppressClick=false;},0);};
    cv.onpointerup=cv.onpointercancel=cv.onlostpointercapture=finish;
  }
  cv.onmousemove = ev => {
    if(pan)return;
    const b = hit(ev);
    if (!b) return hideTip();
    const n = b.node;
    if (isDiff) {
      showTip(ev, `${n.name} [${n.category}]\nLeft: ${n.left_avg_ms.toFixed(3)} ms/f -> Right: ${n.right_avg_ms.toFixed(3)} ms/f\nTotal Δ: ${n.delta_avg_ms >= 0 ? '+' : ''}${n.delta_avg_ms.toFixed(3)} ms/f (${n.delta_pct.toFixed(1)}%)\nSelf Δ: ${n.delta_self_avg_ms >= 0 ? '+' : ''}${n.delta_self_avg_ms.toFixed(3)} ms/f`);
    } else {
      showTip(ev, `${n.name} [${n.category}]\nTotal: ${n.total_ms.toFixed(2)} ms (${n.avg_frame_ms.toFixed(3)} ms/f)\nSelf: ${n.self_ms.toFixed(2)} ms (${(n.self_avg_frame_ms || 0).toFixed(3)} ms/f) · Calls: ${n.calls}\nGC.Alloc: ${fmtBytes(n.gc_alloc_bytes)}\n(Click: Zoom · Right-Click: Back · Double-Click: Sandwich)`);
    }
  };
  cv.onmouseleave = hideTip;
  cv.onclick = ev => {
    if(suppressClick||horizontal&&ev.shiftKey)return;
    hideTip();
    const b = hit(ev);
    if (!b) return;
    if (b.node !== rootNode) {lastClickedNode = b.node; detail?.onPick?.(b.node);}
    if (b.node !== stack[stack.length - 1] && b.node.children && b.node.children.length) {
      stack=[];
      for(let node=b.node;node;node=parents.get(node))stack.push(node);
      stack.reverse();
      resetView();
      render();
    } else if (b.node !== rootNode && onLeafOrDblClick) {
      onLeafOrDblClick(b.node);
    }
  };
  cv.ondblclick = ev => {
    hideTip();
    const b = hit(ev);
    const target = (b && b.node && b.node !== rootNode) ? b.node : lastClickedNode;
    if (!target || !target.name || target === rootNode) return;
    if (detail) detail.onPick?.(target);
    else if (onLeafOrDblClick) onLeafOrDblClick(target);
    else if (!isDiff) jumpRawToSandwich(target.name);
  };
  cv.oncontextmenu = ev => { ev.preventDefault(); hideTip(); if (stack.length > 1) { stack.pop(); resetView(); render(); } };
}

function mountSwimlaneCanvas(cv, data, detail=null) {
  if(!cv||!data.lanes.length)return;
  const scroller=cv.parentElement, spacer=document.getElementById("cpuSwimSpacer");
  const output=document.getElementById("swimMeasurement"), clear=document.getElementById("swimClearMeasure");
  const labelW=148, rulerH=30, rowH=16, gripH=8, maxViewport=480;
  const total=Math.max(.001,data.total_duration_ms), minDuration=Math.min(.02,total);
  const rowPrefs=detail?.rows??Object.create(null);
  const clamp=(v,lo,hi)=>Math.min(hi,Math.max(lo,v));
  const maxRows=lane=>Math.max(1,lane.max_depth+1);
  let viewStart=0,viewDur=total,measure=null,gesture=null,spanBoxes=[],grips=[];
  let width=1,plotW=1;
  const xOf=ms=>labelW+(ms-viewStart)/viewDur*plotW;
  const timeAt=x=>clamp(viewStart+(x-labelW)/plotW*viewDur,0,total);
  const setView=(start,duration)=>{
    viewDur=clamp(duration,minDuration,total);
    viewStart=clamp(start,0,Math.max(0,total-viewDur));
  };
  const readableDuration=n=>n.toFixed(3)+" ms";
  const chooseTick=duration=>{
    const ideal=duration/Math.max(2,Math.floor(plotW/105)), power=10**Math.floor(Math.log10(ideal));
    return ([1,2,5,10].find(x=>x*power>=ideal)||10)*power;
  };
  const makeLanes=()=>{
    let y=rulerH;
    return data.lanes.map(lane=>{
      const rowCount=clamp(rowPrefs[lane.thread_key]??Math.min(12,maxRows(lane)),1,maxRows(lane));
      const height=rowCount*rowH+gripH+8;
      const item={lane,rowCount,y,height}; y+=height; return item;
    });
  };
  const render=()=>{
    const lanes=makeLanes(), last=lanes.at(-1), totalHeight=last.y+last.height+2;
    const viewportLimit=Number.parseFloat(getComputedStyle(scroller).maxHeight)||maxViewport;
    const viewport=Math.min(viewportLimit,Math.max(105,totalHeight));
    const {ctx,w,h}=setupHiDpiCanvas(cv,viewport);
    width=w;plotW=Math.max(1,w-labelW-8);
    spacer.style.height=Math.max(0,totalHeight-viewport)+"px";
    const scroll=scroller.scrollTop;
    spanBoxes=[];grips=[];
    ctx.clearRect(0,0,w,h);
    ctx.fillStyle="#0b1220";ctx.fillRect(0,0,w,h);
    ctx.save();
    ctx.beginPath();ctx.rect(0,rulerH,w,h-rulerH);ctx.clip();
    for(const {lane,rowCount,y,height} of lanes){
      const top=y-scroll;
      if(top+height<=rulerH||top>=h)continue;
      ctx.fillStyle="#121e32";ctx.fillRect(0,top,labelW-1,height);
      ctx.fillStyle="#32415c";ctx.fillRect(0,top,labelW-1,gripH);
      ctx.fillStyle="#93a8c6";ctx.fillRect(labelW/2-13,top+3,26,2);
      grips.push({lane,rowCount,y:top});
      ctx.fillStyle="#f8fafc";ctx.font="bold 11px sans-serif";
      ctx.fillText(fitCanvasText(ctx,lane.thread_name,labelW-14),8,top+gripH+13);
      ctx.fillStyle="#9fb1c9";ctx.font="10px sans-serif";
      ctx.fillText(`${rowCount}/${maxRows(lane)} ${t("层","levels")}`,8,top+gripH+27);
      ctx.strokeStyle="#26344c";ctx.beginPath();ctx.moveTo(labelW,top+.5);ctx.lineTo(w,top+.5);ctx.stroke();
      for(const sp of lane.spans){
        if(sp.depth>=rowCount)continue;
        const x1=xOf(sp.start_ms),x2=xOf(sp.start_ms+sp.duration_ms);
        if(x2<labelW||x1>w-8)continue;
        const x=Math.max(labelW,x1),bw=Math.min(w-8-x,Math.max(1.2,x2-x));
        if(bw<=0)continue;
        const y=top+gripH+sp.depth*rowH+2;
        ctx.fillStyle=sp.is_wait?"#35455e":(CAT_PALETTE[sp.category]||"#3b82f6");ctx.fillRect(x,y,bw,14);
        if(detail?.markerId===sp.marker_id&&detail.thread===lane.thread_key){
          ctx.strokeStyle="#fef08a";ctx.lineWidth=1.2;ctx.strokeRect(x,y,bw,14);ctx.lineWidth=1;
        }
        if(bw>44){ctx.fillStyle="#fff";ctx.font="10px sans-serif";ctx.fillText(fitCanvasText(ctx,sp.marker_name,bw-6),x+3,y+11);}
        spanBoxes.push({sp,lane,x,y,w:bw,h:14});
      }
    }
    ctx.strokeStyle="rgba(156,177,210,.24)";
    for(const frame of data.frame_boundaries){
      const x=xOf(frame.start_ms);if(x<labelW||x>w-8)continue;
      ctx.beginPath();ctx.moveTo(x,rulerH);ctx.lineTo(x,h);ctx.stroke();
      ctx.fillStyle="#b9c9df";ctx.font="10px sans-serif";ctx.fillText(`#${frame.frame_index}`,x+4,rulerH+11);
    }
    const range=measure?[Math.min(...measure),Math.max(...measure)]:null;
    const lo=range?xOf(range[0]):0, hi=range?xOf(range[1]):0;
    const lx=clamp(lo,labelW,w-8),hx=clamp(hi,labelW,w-8);
    if(range&&hx>lx){
      ctx.fillStyle="rgba(241,185,74,.22)";ctx.fillRect(lx,rulerH,hx-lx,h-rulerH);
      ctx.strokeStyle="#e5ab49";
      for(const x of [lo,hi])if(x>=labelW&&x<=w-8){ctx.beginPath();ctx.moveTo(x,rulerH);ctx.lineTo(x,h);ctx.stroke();}
    }
    ctx.restore();
    ctx.fillStyle="#17243a";ctx.fillRect(0,0,w,rulerH);
    ctx.fillStyle="#b8cbe4";ctx.font="bold 11px sans-serif";ctx.fillText(t("线程 / 深度","Thread / depth"),8,18);
    ctx.fillStyle="#cbd5e1";ctx.font="10px sans-serif";
    const step=chooseTick(viewDur),digits=Math.max(0,Math.min(4,-Math.floor(Math.log10(step))));
    for(let i=Math.ceil(viewStart/step); i*step<=viewStart+viewDur+step*1e-8;i++){
      const ms=i*step,x=xOf(ms);
      ctx.fillRect(x,22,1,8);
      if(x+58<=w)ctx.fillText(ms.toFixed(digits)+" ms",x+4,18);
    }
    if(range&&hx>lx){
      ctx.fillStyle="#dca95b";ctx.fillRect(lx,0,hx-lx,3);
      const label="Δ "+readableDuration(range[1]-range[0]);
      ctx.font="bold 11px sans-serif";
      const size=ctx.measureText(label).width+12;
      const x=clamp((lx+hx-size)/2,labelW,Math.max(labelW,w-size-8));
      ctx.fillStyle="#493720";ctx.fillRect(x,4,size,18);
      ctx.fillStyle="#ffe0a3";ctx.fillText(label,x+6,17);
    }
    output.textContent=range?`${readableDuration(range[0])} → ${readableDuration(range[1])} · Δ ${readableDuration(range[1]-range[0])}`:"";
    clear.disabled=!range;
    cv.dataset.viewStart=String(viewStart);cv.dataset.viewDuration=String(viewDur);
    cv.dataset.measureMs=range?String(range[1]-range[0]):"";
    cv.dataset.laneRows=JSON.stringify(lanes.map(({lane,rowCount})=>[lane.thread_key,rowCount]));
  };
  const pos=ev=>{const r=cv.getBoundingClientRect();return {x:ev.clientX-r.left,y:ev.clientY-r.top};};
  const gripAt=p=>p.x>=0&&p.x<labelW&&p.y>=rulerH?grips.find(g=>p.y>=g.y&&p.y<=g.y+gripH):null;
  const spanAt=p=>p.y>=rulerH&&spanBoxes.find(b=>p.x>=b.x&&p.x<=b.x+b.w&&p.y>=b.y&&p.y<=b.y+b.h);
  const zoom=(factor,ratio)=>{
    const anchor=viewStart+ratio*viewDur, duration=clamp(viewDur*factor,minDuration,total);
    setView(anchor-ratio*duration,duration);hideTip();render();
  };
  document.getElementById("swimZoomIn").onclick=()=>zoom(.65,.5);
  document.getElementById("swimZoomOut").onclick=()=>zoom(1.45,.5);
  document.getElementById("swimReset").onclick=()=>{setView(0,total);measure=null;hideTip();render();};
  clear.onclick=()=>{measure=null;render();};
  cv.onkeydown=ev=>{if(ev.key==="Escape"&&measure){ev.preventDefault();measure=null;render();}};
  cv.onwheel=ev=>{
    const {x}=pos(ev);
    if(ev.deltaY===0)return;
    if(x<labelW||ev.shiftKey){
      if(scroller.scrollHeight>scroller.clientHeight){
        ev.preventDefault();
        const scale=ev.deltaMode===1?rowH:ev.deltaMode===2?scroller.clientHeight:1;
        scroller.scrollTop+=ev.deltaY*scale;
      }
      return;
    }
    ev.preventDefault();zoom(ev.deltaY<0?.8:1.25,clamp((x-labelW)/plotW,0,1));
  };
  cv.onpointerdown=ev=>{
    if(ev.button!==0&&ev.button!==1)return;
    const p=pos(ev),grip=ev.button===0&&gripAt(p);
    const kind=grip?"resize":p.x<labelW?null:(ev.shiftKey||ev.button===1)?"pan":"measure";
    if(!kind)return;
    ev.preventDefault();hideTip();cv.focus({preventScroll:true});
    cv.setPointerCapture?.(ev.pointerId);
    gesture={kind,grip,start:p,time:timeAt(p.x),viewStart,previous:measure,moved:false};
  };
  cv.onpointermove=ev=>{
    const p=pos(ev);
    if(gesture){
      const dx=p.x-gesture.start.x,dy=p.y-gesture.start.y;
      gesture.moved||=Math.abs(gesture.kind==="resize"?dy:dx)>=4;
      if(!gesture.moved)return;
      if(gesture.kind==="resize"){
        const {lane,rowCount}=gesture.grip;
        rowPrefs[lane.thread_key]=clamp(rowCount+Math.round(dy/rowH),1,maxRows(lane));
      }else if(gesture.kind==="pan"){
        setView(gesture.viewStart-dx/plotW*viewDur,viewDur);
      }else{
        measure=[gesture.time,timeAt(p.x)];
      }
      render();return;
    }
    cv.style.cursor=gripAt(p)?"ns-resize":p.x<labelW?"default":ev.shiftKey?"grab":"crosshair";
    const hit=spanAt(p);
    if(hit){
      const sp=hit.sp;
      showTip(ev,`${sp.marker_name} [${sp.category}]\n${t("起点","Start")}: +${readableDuration(sp.start_ms)} · ${t("耗时","Duration")}: ${readableDuration(sp.duration_ms)} (${t("自耗时","Self")} ${readableDuration(sp.self_ms)})`);
    }else hideTip();
  };
  cv.onpointerup=ev=>{
    if(!gesture)return;
    const g=gesture,p=pos(ev);gesture=null;
    if(g.kind==="measure"){
      if(g.moved){measure=[g.time,timeAt(p.x)];render();}
      else{const hit=spanAt(p);if(hit&&detail?.onPick)detail.onPick(hit.sp,hit.lane);}
    }
  };
  cv.onpointercancel=cv.onlostpointercapture=()=>{
    if(!gesture)return;
    if(gesture.kind==="measure")measure=gesture.previous;
    gesture=null;render();
  };
  cv.onpointerleave=hideTip;
  cv.oncontextmenu=ev=>ev.preventDefault();
  scroller.onscroll=()=>{hideTip();render();};
  render();window.__canvasRedraws.push(()=>{if(cv.isConnected)render();});
}

function mountTreemapCanvas(cv, root, isDiff, crumbsEl, resetBtn, onLeafClick, onGroup) {
  if (!cv || !root) return;
  let stack = [root], rects = [];

  function balancedTreemap(items, weightFn, x, y, w, h, out) {
    if (!items.length || w < 2 || h < 2) return;
    if (items.length === 1) {
      out.push({ node: items[0], x, y, w, h });
      return;
    }
    const total = items.reduce((a, it) => a + weightFn(it), 0);
    if (total <= 0) return;
    let half = 0, splitIdx = 0;
    for (let i = 0; i < items.length - 1; i++) {
      half += weightFn(items[i]);
      splitIdx = i + 1;
      if (half >= total * 0.5) break;
    }
    const ratio = half / total;
    const leftItems = items.slice(0, splitIdx);
    const rightItems = items.slice(splitIdx);
    if (w >= h) {
      const lw = w * ratio;
      balancedTreemap(leftItems, weightFn, x, y, lw, h, out);
      balancedTreemap(rightItems, weightFn, x + lw, y, w - lw, h, out);
    } else {
      const lh = h * ratio;
      balancedTreemap(leftItems, weightFn, x, y, w, lh, out);
      balancedTreemap(rightItems, weightFn, x, y + lh, w, h - lh, out);
    }
  }

  const updateCrumbs = () => {
    if (!crumbsEl) return;
    crumbsEl.innerHTML = stack.map((n, i) => `<span class="crumb-item" data-idx="${i}">${esc(n.name)}</span>`).join(" / ");
    crumbsEl.querySelectorAll(".crumb-item").forEach(el => {
      el.onclick = () => { hideTip(); stack = stack.slice(0, Number(el.dataset.idx) + 1); render(); onGroup?.(stack.at(-1)); };
    });
  };

  const render = () => {
    updateCrumbs();
    const { ctx, w, h } = setupHiDpiCanvas(cv);
    const cur = stack[stack.length - 1];
    const rawItems = ((cur.children && cur.children.length) ? cur.children : [cur]).slice();
    const allZeroDelta = isDiff && rawItems.every(it => Math.abs(it.delta_bytes || 0) === 0);
    const weightFn = n => isDiff
      ? (allZeroDelta ? Math.max(n.bytes_b || 0, n.bytes_a || 0, 1) : Math.max(Math.abs(n.delta_bytes || 0), 1))
      : Math.max(n.retained_bytes || 0, 1);
    const items = rawItems.sort((a, b) => weightFn(b) - weightFn(a));
    rects = [];
    balancedTreemap(items, weightFn, 3, 3, w - 6, h - 6, rects);
    const cols = ["#7c3aed", "#0284c7", "#0d9488", "#2563eb", "#d97706", "#db2777", "#6366f1"];
    rects.forEach((r, idx) => {
      if (r.w < 2 || r.h < 2) return;
      if (isDiff) {
        const db = r.node.delta_bytes || 0;
        ctx.fillStyle = db > 0 ? "rgba(220,38,38,0.85)" : (db < 0 ? "rgba(22,163,74,0.85)" : "rgba(71,85,105,0.82)");
      } else {
        ctx.fillStyle = cols[idx % cols.length];
      }
      ctx.fillRect(r.x + 1, r.y + 1, Math.max(1, r.w - 2), Math.max(1, r.h - 2));
      if (r.w > 46 && r.h > 26) {
        ctx.fillStyle = "#fff"; ctx.font = "bold 11px sans-serif";
        const fitTitle = fitCanvasText(ctx, r.node.name, r.w - 10);
        if (fitTitle) ctx.fillText(fitTitle, r.x + 5, r.y + 15);
        if (r.h > 34) {
          ctx.font = "10.5px sans-serif";
          const subLbl = isDiff
            ? (allZeroDelta ? `${fmtBytes(r.node.bytes_b || r.node.bytes_a || 0)} (0 B)` : fmtSignedBytes(r.node.delta_bytes))
            : fmtBytes(r.node.retained_bytes);
          const fitSub = fitCanvasText(ctx, subLbl, r.w - 10);
          if (fitSub) ctx.fillText(fitSub, r.x + 5, r.y + 29);
        }
      }
    });
  };
  render();
  window.__canvasRedraws.push(() => { if (cv.isConnected) render(); });
  if (resetBtn) resetBtn.onclick = () => { hideTip(); stack = [root]; render(); onGroup?.(root); };

  const hit = ev => {
    const b = cv.getBoundingClientRect();
    const mx = ev.clientX - b.left, my = ev.clientY - b.top;
    return rects.find(r => mx >= r.x && mx <= r.x + r.w && my >= r.y && my <= r.y + r.h);
  };
  cv.onmousemove = ev => {
    const r = hit(ev);
    if (!r) return hideTip();
    const n = r.node;
    if(onGroup)showTip(ev,`${n.name}\nA ${fmtBytes(n.bytes_a)} · B ${fmtBytes(n.bytes_b)} · B−A ${fmtSignedBytes(n.delta_bytes)}`);
    else if (isDiff) showTip(ev, `${n.name} (${n.status || "Summary"})\nCount: ${n.count_a || 0} -> ${n.count_b || 0} (${(n.delta_count || 0) >= 0 ? '+' : ''}${n.delta_count || 0})\nSize: ${fmtBytes(n.bytes_a)} -> ${fmtBytes(n.bytes_b)}\nDelta: ${fmtSignedBytes(n.delta_bytes)}${onLeafClick ? "\n(Click to inspect in Target B)" : ""}`);
    else showTip(ev, `${n.name}\nType: ${n.type_name}\nRetained: ${fmtBytes(n.retained_bytes)}\nShallow: ${fmtBytes(n.shallow_bytes)}${n.children && n.children.length ? "\n(Click to drill down)" : (onLeafClick ? "\n(Click to inspect node)" : "")}`);
  };
  cv.onmouseleave = hideTip;
  cv.onclick = ev => {
    hideTip();
    const r = hit(ev);
    if (!r) return;
    if (r.node.children && r.node.children.length) {
      stack.push(r.node);
      render();
      if (onGroup)onGroup(r.node);
      else if (!isDiff && r.node.node_id!=null) onLeafClick?.(r.node);
    } else if (onLeafClick) {
      onLeafClick(r.node);
    }
  };
  cv.oncontextmenu = ev => { ev.preventDefault(); hideTip(); if (stack.length > 1) { stack.pop(); render(); onGroup?.(stack.at(-1)); } };
  return render;
}

function drawVirtualMemoryMap(cv, blocks) {
  if (!cv || !blocks.length) return;
  const { ctx, w, h } = setupHiDpiCanvas(cv);
  const cols = { Native: "#2563eb", Managed: "#8b5cf6", Graphics: "#ec4899", Executable: "#0d9488", Untracked: "#475569" };
  const rowH = 20, pad = 8;
  let x = pad, y = pad;
  const hitBoxes = [];
  const totalBytes = blocks.reduce((a, b) => a + b.reserved_bytes, 0) || 1;
  const rowsAvail = Math.max(1, Math.floor((h - pad * 2) / (rowH + 4)));
  const totalAreaPx = (w - pad * 2) * rowsAvail * 0.92;

  for (const blk of blocks) {
    let bw = Math.max(5, (blk.reserved_bytes / totalBytes) * totalAreaPx);
    while (bw > 0 && y + rowH <= h) {
      const segW = Math.min(bw, w - pad - x);
      const baseCol = cols[blk.category] || "#475569";
      ctx.fillStyle = baseCol;
      ctx.globalAlpha = 0.28;
      ctx.fillRect(x, y, Math.max(1, segW - 1), rowH);
      ctx.globalAlpha = 0.95;
      const usedRatio = blk.reserved_bytes > 0 ? Math.min(1, blk.resident_bytes / blk.reserved_bytes) : 0;
      if (usedRatio > 0) ctx.fillRect(x, y, Math.max(1, (segW - 1) * usedRatio), rowH);
      ctx.globalAlpha = 1.0;
      hitBoxes.push({ blk, x, y, w: segW, h: rowH });
      bw -= segW;
      x += segW;
      if (x >= w - pad - 2) { x = pad; y += rowH + 4; }
    }
  }
  cv.onmousemove = ev => {
    const r = cv.getBoundingClientRect();
    const mx = ev.clientX - r.left, my = ev.clientY - r.top;
    const hb = hitBoxes.find(b => mx >= b.x && mx <= b.x + b.w && my >= b.y && my <= b.y + b.h);
    if (hb) {
      const b = hb.blk;
      showTip(ev, `${b.name} [${b.category}]\nAddr: ${b.start_address_hex}..${b.end_address_hex}\nReserved: ${fmtBytes(b.reserved_bytes)} · Resident: ${fmtBytes(b.resident_bytes)}\nUnresident/Unused: ${b.fragmentation_pct.toFixed(1)}%`);
    } else hideTip();
  };
  cv.onmouseleave = hideTip;
}

function drawFormatTrendChart(cv, pts, seriesDefs, fmt, statusElId) {
  if (!cv) return;
  const { ctx, w, h } = setupHiDpiCanvas(cv);
  if (!pts.length) return;
  const padL = 44, padR = 16, padT = 24, padB = 26;
  const pw = w - padL - padR, ph = h - padT - padB;

  let maxVal = 1;
  seriesDefs.forEach(sd => pts.forEach(p => {
    const v = sd.get(p);
    if (v != null) maxVal = Math.max(maxVal, v);
  }));
  maxVal *= 1.15;

  let lx = padL;
  seriesDefs.forEach(sd => {
    ctx.fillStyle = sd.color; ctx.fillRect(lx, 6, 10, 10);
    ctx.fillStyle = "#cbd5e1"; ctx.font = "11px sans-serif";
    ctx.fillText(sd.label, lx + 14, 15);
    lx += ctx.measureText(sd.label).width + 26;
  });

  ctx.strokeStyle = "rgba(148,163,184,0.18)";
  [0.25, 0.5, 0.75, 1.0].forEach(f => {
    const y = padT + ph * (1 - f);
    ctx.beginPath(); ctx.moveTo(padL, y); ctx.lineTo(w - padR, y); ctx.stroke();
    ctx.fillStyle = "#94a3b8"; ctx.font = "10px sans-serif";
    ctx.fillText((maxVal * f).toFixed(0), 4, y + 3);
  });

  const xOf = i => pts.length === 1 ? padL + pw / 2 : padL + (i / (pts.length - 1)) * pw;
  const labelStride = Math.max(1, Math.ceil(pts.length / 6));
  pts.forEach((p, i) => {
    if (i % labelStride !== 0 && i !== pts.length - 1) return;
    const x = xOf(i);
    ctx.fillStyle = "#94a3b8"; ctx.font = "10px sans-serif";
    const lbl = fitCanvasText(ctx, p.label || p.original_filename || `#${i + 1}`, Math.max(64, pw / Math.min(pts.length, 6) - 8));
    if (lbl) {
      const tw = ctx.measureText(lbl).width;
      const lxPos = Math.max(padL, Math.min(w - padR - tw, x - tw / 2));
      ctx.fillText(lbl, lxPos, h - 6);
    }
  });
  seriesDefs.forEach(sd => {
    ctx.strokeStyle = sd.color; ctx.lineWidth = 2;
    ctx.beginPath();
    let started = false;
    pts.forEach((p, i) => {
      const v = sd.get(p);
      if (v == null) return;
      const x = xOf(i), y = padT + ph * (1 - v / maxVal);
      if (!started) { ctx.moveTo(x, y); started = true; } else ctx.lineTo(x, y);
    });
    ctx.stroke();
    pts.forEach((p, i) => {
      const v = sd.get(p);
      if (v == null) return;
      const x = xOf(i), y = padT + ph * (1 - v / maxVal);
      ctx.fillStyle = sd.color;
      ctx.beginPath(); ctx.arc(x, y, 4.5, 0, Math.PI * 2); ctx.fill();
      ctx.strokeStyle = "#0b1120"; ctx.lineWidth = 1.5; ctx.stroke();
    });
  });

  const idxFromEv = ev => {
    const r = cv.getBoundingClientRect();
    const mx = ev.clientX - r.left - padL;
    if (pts.length === 1) return 0;
    return Math.max(0, Math.min(pts.length - 1, Math.round((mx / pw) * (pts.length - 1))));
  };

  cv.onmousemove = ev => {
    const p = pts[idxFromEv(ev)];
    if (!p) return hideTip();
    const lines = [`${p.label} (${p.original_filename})`];
    seriesDefs.forEach(sd => {
      const v = sd.get(p);
      if (v != null) lines.push(`${sd.label}: ${v.toFixed(2)}`);
    });
    lines.push(t("依次点击两个节点直接进入对比!", "Click two points to compare!"));
    showTip(ev, lines.join("\n"));
  };
  cv.onmouseleave = hideTip;
  cv.onclick = ev => {
    hideTip();
    const p = pts[idxFromEv(ev)];
    if (!p) return;
    const ms = STATE[fmt];
    if (!ms.trendPickA) {
      ms.trendPickA = p.artifact_id;
      const st = document.getElementById(statusElId);
      if (st) st.textContent = `A = ${p.original_filename} — ${t("请再点击第二个点 B", "Click second point B")}`;
    } else {
      ms.compLeft = ms.trendPickA;
      ms.compRight = p.artifact_id;
      ms.trendPickA = null;
      if (ms.compareSub) ms.compareSub = "diff";
      switchModuleView("compare");
    }
  };
}

// ============================================================================
// Boot & URL Hash Restoration
// ============================================================================

function applyHashToState() {
  const h=(location.hash||"").replace(/^#\/?/,"");
  if(!h) return false;
  const [qPath,qStr]=h.split("?");
  const parts=qPath.split("/").filter(Boolean), mod=parts[0];
  if(!["raw","omem","snap","alt","native","android","simpleperf","system-trace","time-profiler"].includes(mod)) return false;
  const sp=new URLSearchParams(qStr);
  STATE.module=mod;
  if(mod==="raw"){
    const rs=STATE.raw;
    restoreCpuRoute(history.state?.uprofCpu?.snapshot);
    rs.view=["archive","analyze","compare","trend"].includes(parts[1])?parts[1]:"archive";
    if(rs.view==="analyze"){
      try { if(parts[2]) rs.activeId=decodeURIComponent(parts[2]); } catch(_){return false;}
      rs.frameRange=sp.get("frames")||"";
      rs.navigationMetric=sp.get("metric")||"";
    }else if(rs.view==="compare"){
      rs.compLeft=sp.get("left")||""; rs.compRight=sp.get("right")||"";
      rs.compFramesA=sp.get("a")||""; rs.compFramesB=sp.get("b")||"";
      rs.compShowUnchanged=sp.get("unchanged")==="1";
    }else if(rs.view==="trend"){
      cpuNavigation.trendFilters={...Object.fromEntries(cpuGroups.map(k=>[k,sp.getAll(k)])),time:sp.get("time")||"all",start:sp.get("start")||"",end:sp.get("end")||""};
      cpuNavigation.trendSearch=sp.get("search")||"";
      cpuNavigation.trendExcluded=sp.getAll("exclude");
      cpuNavigation.metric=sp.get("metric")||"";
    }
    return true;
  }
  const state=STATE[mod];
  if(state.cpuSource){
    state.view=parts[1]==="report" && /^[a-f0-9]{32}$/.test(parts[2])?"report":"archive";
    state.activeId=parts[2]||"";
    state.filters=Object.fromEntries([...sp].filter(([k])=>["tid","utid","start_ns","end_ns"].includes(k)));
    return true;
  }
  state.view=parts[1]||"archive";
  if(mod!=="omem"){
    if(state.view==="trend")state.trendIds=[...new Set(sp.getAll("id"))];
    if(state.view==="compare"){
      state.compLeft=sp.get("left")||"";
      state.compRight=sp.get("right")||"";
      if(mod==="snap"){state.compareSub=sp.has("ret")?"leak3":"diff";state.compRet=sp.get("ret")||"";}
      if(!state.compLeft||!state.compRight||state.compLeft===state.compRight)state.view="archive";
    }
  }
  try { if(parts[2]) STATE[mod].activeId=decodeURIComponent(parts[2]); } catch(_){return false;}
  if(mod==="omem"){
    if(STATE.omem.view==="compare"){STATE.omem.compLeft=sp.get("left")||STATE.omem.compLeft;STATE.omem.compRight=sp.get("right")||STATE.omem.compRight;}
    if(STATE.omem.view==="trend")omNav.trendIds=sp.has("id")?sp.getAll("id"):null;
  }
  if(mod==="alt") STATE.alt.seq=sp.get("seq")?Number(sp.get("seq")):null;
  return true;
}

let routeEventToken=0;
async function renderRestoredRoute(){
  const token=++routeEventToken;
  const snap=history.state?.uprofCpu?.snapshot;
  if(applyHashToState()){
    updateHeaderChrome();
    await renderApp();
    if(token===routeEventToken) requestAnimationFrame(()=>{
      if(token===routeEventToken)window.scrollTo(0,snap?.scrollY??history.state?.scrollY??0);
    });
  }
}
let routeEventPending=false;
function handleRouteEvent(){
  if(routeEventPending)return;
  routeEventPending=true;
  setTimeout(()=>{routeEventPending=false;renderRestoredRoute();},0);
}
window.addEventListener("hashchange",handleRouteEvent);
window.addEventListener("popstate",handleRouteEvent);
if("scrollRestoration" in history) history.scrollRestoration="manual";

let __resizeTimer = null;
window.addEventListener("resize", () => {
  clearTimeout(__resizeTimer);
  __resizeTimer = setTimeout(() => {
    for (const fn of window.__canvasRedraws) {
      try { fn(); } catch (_) {}
    }
  }, 150);
});

(async function boot() {
  refreshOperations();
  setInterval(refreshOperations,1800);
  document.addEventListener("visibilitychange",refreshOperations);
  let collapsed=false;
  try { collapsed=localStorage.getItem("uprof.sidebarCollapsed")==="1"; } catch(_){}
  setSidebarCollapsed(collapsed);
  await refreshAllCounts();
  if (applyHashToState()) {
    updateHeaderChrome();
    await renderApp();
    return;
  }

  STATE.module = "raw";

  updateHeaderChrome();
  syncHash();
  await renderApp();
})();
