// Platform CPU views consume the same record IDs and selections as the CLI.
const platformCpu={
  simpleperf:{label:"Android Simpleperf",file:"perf.data",thread:"tid"},
  "system-trace":{label:"Android System Trace · Perfetto",file:".pftrace / .atr",thread:"utid"},
  "time-profiler":{label:"Apple Time Profiler",file:"xctrace XML",thread:"tid"}
};
function platformAction(key){
  return (key==="time-profiler"?t("录制 / 导入 ","Record / Import "):t("导入 ","Import "))+platformCpu[key].file;
}
function platformUrl(key,action,params={}){
  return "/api/platform-cpu/"+action+"?"+new URLSearchParams({...params,source:key});
}
async function platformList(key){
  const result=await apiGet(platformUrl(key,"list"));
  Object.assign(STATE[key],{items:result.items,error:null});
}
async function platformModal(key){
  const body=document.getElementById("captureModalBody"), apple=key==="time-profiler";
  document.getElementById("captureModal").style.display="flex";
  body.innerHTML=`<div class="panel-hdr"><h3>${platformCpu[key].label}</h3><button class="btn" onclick="closeCaptureModal()">×</button></div>
    <form class="pc-controls"><label>${platformCpu[key].file} <input type="file" required></label>
    <button class="btn btn-primary">${t("导入并分析","Import and analyze")}</button></form>
    ${apple?`<p class="sub">${t("已有 .trace 请导出单次运行的 time-profile 表为 XML。","For .trace, export one run’s time-profile table as XML.")}</p>
    <hr><h4>${t("附加到运行中的进程","Attach to running process")}</h4>
    <form class="pc-controls"><select required aria-label="Target"></select>
    <label>${t("秒","Seconds")} <input type="number" min="1" max="120" value="10" required></label>
    <button class="btn" disabled>${t("开始录制","Record")}</button></form><p class="sub" id="pcTargets"></p>`:""}
    <p role="status"></p>`;
  const [upload,record]=body.querySelectorAll("form"), status=body.querySelector('[role="status"]');
  let busy=false;
  async function run(task){
    if(busy)return;
    busy=true;
    status.textContent=t("处理中，请等待采集或解析完成…","Waiting for capture or analysis…");
    try{
      const result=await task();
      await platformList(key);
      updateHeaderChrome();
      if(!status.isConnected || STATE.module!==key || document.getElementById("captureModal").style.display==="none"){
        if(STATE.module===key && STATE[key].view==="archive")renderApp();
        return;
      }
      closeCaptureModal();
      STATE[key].filters={};
      switchModuleView("report",result.id);
    }catch(e){status.textContent=e.message;}
    finally{busy=false;}
  }
  upload.onsubmit=e=>{
    e.preventDefault();
    const file=upload.querySelector("input").files[0];
    run(async()=>responseJson(await fetch(platformUrl(key,"import",{name:file.name}),{method:"POST",body:file})));
  };
  if(!apple)return;
  const hint=body.querySelector("#pcTargets");
  try{
    const {targets}=await apiGet(platformUrl(key,"targets"));
    if(!targets.length){hint.textContent=t("请在服务数据目录的 time-profiler-targets.json 配置授权设备和进程。","Configure time-profiler-targets.json in the server data directory.");return;}
    const select=record.querySelector("select");
    targets.forEach((r,i)=>select.add(new Option(r.process+" · "+r.udid,String(i))));
    record.querySelector("button").disabled=false;
    record.onsubmit=e=>{
      e.preventDefault();
      const target=targets[select.value],seconds=Number(record.querySelector("input").value);
      run(()=>apiPost(platformUrl(key,"capture"),{target,seconds}));
    };
  }catch(e){hint.textContent=e.message;}
}
function platformTable(headers,rows){
  return `<div class="pc-scroll"><table><thead><tr>${headers.map(h=>'<th>'+esc(h)+'</th>').join("")}</tr></thead>
    <tbody>${rows.join("")}</tbody></table></div>`;
}
function platformGroup(g,system){
  const number=v=>v==null?"—":v.toLocaleString();
  const ms=v=>v==null?"—":(v/1e6).toLocaleString(undefined,{maximumFractionDigits:6});
  const thread=`<td><button class="chip" data-thread="${system?g.utid:g.tid}">${system?g.utid:g.tid}</button></td>
    <td>${esc(g.comm||"—")}<br><small>PID ${g.pid??"—"} · TID ${g.tid??"—"}${g.idle_cpu==null?"":" · CPU "+g.idle_cpu}</small></td>`;
  if(system)return `<tr>${thread}${[g.running_ns,g.runnable_ns,g.sleep_ns,g.uninterruptible_ns].map(v=>"<td>"+ms(v)+"</td>").join("")}
    <td><details><summary>${esc(g.coverage)} · ${g.running_match==null?"—":g.running_match?"✓":"≠"}</summary>
    ${Object.entries(g.states_ns).map(([k,v])=>esc(k)+" "+ms(v)+" ms").join("<br>")}
    <br>${t("未结束","Unfinished")} ${g.unfinished_rows} · ${t("未观测","Unobserved")} ${ms(g.unobserved_state_ns)} ms</details></td></tr>`;
  return `<tr>${thread}<td>${esc(g.event)}</td><td>${number(g.samples)}</td>
    <td>${number(g.weight)} ${esc(g.unit)}</td><td>${number(g.with_callers)}</td>
    <td><details><summary>${g.paths.length} / ${g.path_count}</summary>
    ${g.paths.map(p=>`<details><summary>${number(p.weight)} ${esc(g.unit)} · ${esc(p.leaf_first[0]?.symbol||"?")} × ${p.samples}</summary>
    <ol>${p.leaf_first.map(f=>`<li>${esc(f.symbol)} · ${esc(f.image)} <code>${esc(f.vaddr)}</code></li>`).join("")}</ol></details>`).join("")}</details></td></tr>`;
}
async function platformWorkspace(app,key,state){
  const {label,thread}=platformCpu[key], system=key==="system-trace";
  app.className="pc-work";
  if(state.view==="archive"){
    if(state.error){await platformList(key);updateHeaderChrome();}
    app.innerHTML=`<section class="panel"><div class="panel-hdr"><h3>${label} · ${state.items.length}</h3>
      <input type="search" placeholder="${t("搜索文件或记录 ID","Find file or record ID")}">
      <button class="btn">${t("刷新","Refresh")}</button></div><div id="pcRows"></div></section>`;
    app.querySelector("button").onclick=()=>switchModule(key);
    const search=app.querySelector("input"), rows=app.querySelector("#pcRows");
    search.oninput=()=>{
      const items=state.items.filter(r=>(r.original_filename+" "+r.id).toLowerCase().includes(search.value.toLowerCase()));
      rows.innerHTML=items.length?platformTable([t("记录","Record"),t("导入时间","Imported"),t("解析器","Parser"),system?"sched / state":t("样本","Samples")],
        items.map(r=>`<tr><td><button class="chip" data-record="${esc(r.id)}">${esc(r.original_filename)}</button><br><small>${esc(r.id)}</small></td>
          <td>${r.imported_at_utc?new Date(r.imported_at_utc).toLocaleString():"—"}</td><td>${esc(r.evidence.parser)}</td>
          <td>${system?r.evidence.rows.sched+" / "+r.evidence.rows.state:r.evidence.sample_count}</td></tr>`)):
        `<p>${t("没有匹配的记录","No matching records")}</p><button class="btn" onclick="openCaptureModal()">${platformAction(key)}</button>`;
      rows.querySelectorAll("[data-record]").forEach(b=>b.onclick=()=>{state.filters={};switchModuleView("report",b.dataset.record);});
    };
    search.oninput();
    return;
  }
  const url=platformUrl(key,"report",{id:state.activeId,...state.filters});
  let report;
  try{report=await apiGet(url);}
  catch(error){
    showWorkspaceError(app,error,renderApp);
    const back=document.createElement("button");
    back.className="btn";
    back.textContent=t("返回记录","Back to records");
    back.onclick=()=>switchModuleView("archive");
    app.querySelector(".panel").append(back);
    return;
  }
  const {record,groups}=report;
  const fields=[thread,"start_ns","end_ns"];
  app.innerHTML=`<section class="panel"><div class="panel-hdr"><button class="btn" id="pcBack">← ${t("记录","Records")}</button>
    <h3>${label} · ${esc(record.original_filename)}</h3>
    <a class="btn" download="${key}-${record.id}.json" href="${esc(url)}">${t("导出 JSON","Export JSON")}</a></div>
    <details><summary>${esc(record.evidence.parser)} · ${esc(record.id)}</summary><pre>${esc(JSON.stringify(record,null,2))}</pre></details>
    <form class="pc-controls">${fields.map(k=>`<label>${k===thread?k.toUpperCase():k==="start_ns"?t("起点 ns（含）","Start ns (inclusive)"):t("终点 ns（不含）","End ns (exclusive)")}
      <input name="${k}" inputmode="numeric" pattern="[0-9]+" value="${esc(state.filters[k])}"></label>`).join("")}
      <button class="btn btn-primary">${t("筛选","Apply")}</button><button type="reset" class="btn">${t("重置","Reset")}</button></form>
    <p class="sub">${system?t("时长单位 ms。✓ 表示调度与线程状态的运行区间及 CPU 一致，— 表示缺少证据。","Durations in ms. ✓ means matching CPU and run intervals. — means unavailable."):
      t("按事件权重显示前 50 条调用路径，从叶端到调用者。采样权重不代表实际耗时。","Top 50 paths by event weight, leaf first. Weight is not elapsed time.")}</p>
    <div id="pcGroups"></div></section>`;
  app.querySelector("#pcBack").onclick=()=>switchModuleView("archive");
  const form=app.querySelector("form");
  const apply=filters=>{state.filters=filters;syncHash(true);renderApp();};
  form.onsubmit=e=>{
    e.preventDefault();
    const f=Object.fromEntries([...new FormData(form)].filter(([,v])=>v));
    if((f.start_ns||f.end_ns)&&(!f.start_ns||!f.end_ns||BigInt(f.start_ns)>=BigInt(f.end_ns))){
      alert(t("请填写有效的起止时间。","Enter a valid time range."));return;
    }
    apply(f);
  };
  form.onreset=e=>{e.preventDefault();apply({});};
  const host=app.querySelector("#pcGroups");
  groups.sort((a,b)=>system?(b.running_ns??-1)-(a.running_ns??-1):a.event.localeCompare(b.event)||b.weight-a.weight);
  let page=0;
  function show(){
    const headers=[thread.toUpperCase(),t("线程","Thread"),...(system?
      [t("运行","Running"),t("就绪","Runnable"),t("休眠","Sleep"),t("不可中断","Uninterruptible"),t("覆盖 / 核对","Coverage / Match")]:
      [t("事件","Event"),t("样本","Samples"),t("权重","Weight"),t("有调用者","With callers"),t("路径","Paths")])];
    host.innerHTML=groups.length?`<div class="panel-hdr"><button class="chip" ${page?"":"disabled"}>‹</button>
      <span>${page*50+1}–${Math.min(groups.length,page*50+50)} / ${groups.length}</span>
      <button class="chip" ${(page+1)*50>=groups.length?"disabled":""}>›</button></div>`+
      platformTable(headers,groups.slice(page*50,page*50+50).map(g=>platformGroup(g,system))):t("选区没有观测数据","No observations in this selection");
    if(!groups.length)return;
    host.querySelectorAll(".panel-hdr button").forEach((b,i)=>b.onclick=()=>{page+=i?1:-1;show();});
    host.querySelectorAll("[data-thread]").forEach(b=>b.onclick=()=>apply({...state.filters,[thread]:b.dataset.thread}));
  }
  show();
}
