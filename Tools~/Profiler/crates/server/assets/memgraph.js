// Native Memory Call Tree. The server owns tree construction and path alignment.
async function nativeRefresh(){
  const list=await apiGet('/api/memgraph/list');
  STATE.native.items=list.filter(g=>g.platform==='iOS');
  STATE.android.items=list.filter(g=>g.platform==='Android');
}
const nativeBasis=['project','platform','model','source','domain','observation','sampling','basis','build'];
const nativeCompatible=(a,b)=>nativeBasis.every(k=>a[k]!=null&&a[k]===b[k]);
const nativeTime=g=>typeof g.captured==="string"&&/(?:Z|[+-]\d\d:?\d\d)$/i.test(g.captured)?Date.parse(g.captured.replace(/^(\d{4}-\d\d-\d\d) /,'$1T').replace(/ ([+-]\d\d)(\d\d)$/,'$1:$2')):NaN;
const nativeLabel=g=>[g.project,g.platform,g.model,g.version||g.build?.slice(0,8),g.captured].map(v=>v||'—').join(' · ');
function nativeImport(btn,feedback){
  const file=document.createElement('input');
  file.type='file';file.accept='.memgraph';
  file.onchange=async()=>{
    if(!file.files.length)return;
    const input=file.files[0];
    if(!input.name.toLowerCase().endsWith('.memgraph')){alert('请选择 .memgraph 文件');return;}
    btn.disabled=true;feedback.textContent='正在本机解析 '+input.name+'…';
    try{
      const res=await fetch('/api/memgraph/import?'+importMetadata(input,"stack-import"),{method:'POST',body:input,mode:'same-origin'});
      const payload=await responseJson(res);
      if(!res.ok)throw Error(payload.error);
      await nativeRefresh();
      if(STATE.module==='native')switchModuleView('detail',payload.id);
    }catch(e){feedback.textContent=e.message;}
    finally{btn.disabled=false;}
  };
  file.click();
}

function openStackCapture(fmt){
  const app=document.getElementById("app");
  let dialog=app.querySelector("dialog.stack-capture");
  if(!dialog){
    dialog=document.createElement("dialog");
    dialog.className="modal stack-capture";
    dialog.innerHTML=`<div class="panel-hdr"><h3>${fmt==="android"?"Android":"iOS"} · Malloc Stack Log</h3><button class="btn">关闭</button></div><div data-device></div>`;
    dialog.querySelector("button").onclick=()=>dialog.close();
    app.append(dialog);
    const panel=dialog.querySelector("[data-device]");
    const date=document.createElement("label");
    date.innerHTML='导入文件采集时间（本地时间，仅在文件缺失时选填） <input id="stack-import-date-0" type="datetime-local" step="0.001">';
    const tabs=document.createElement("div"),imports=document.createElement("div");
    tabs.className="subtabs";
    tabs.innerHTML='<button class="active">真机录制</button><button>导入文件</button>';
    imports.className="form-row";
    imports.hidden=true;
    imports.append(date);
    panel.before(tabs);
    panel.after(imports);
    const [live,load]=tabs.children;
    function showImport(active){
      imports.hidden=!active;
      panel.hidden=active;
      live.classList.toggle("active",!active);
      load.classList.toggle("active",active);
    }
    live.onclick=()=>showImport(false);
    load.onclick=()=>showImport(true);
    dialog.addEventListener("close",()=>dialog.remove());
    dialog.addEventListener("close",()=>{date.querySelector("input").value="";});
    if(fmt==="android")androidCapture(panel,imports);
    else{
      nativeCapture(panel);
      panel.querySelector("details").open=true;
      const file=document.createElement("button");
      const feedback=document.createElement("div");
      feedback.setAttribute("role","status");
      file.className="btn";file.textContent="导入 .memgraph";file.onclick=()=>nativeImport(file,feedback);
      imports.append(file,feedback);
    }
  }
  dialog.showModal();
}
function stackTrendSeries(items,android){
  const series=new Map();
  for(const g of items){
    // Separate measurement definitions, never split by capture identity or build.
    const key=JSON.stringify([g.domain,g.observation,g.sampling,g.basis]);
    const linked=android&&g.observation==="cold_vm"&&["system_pss_map","system_pss_state"].includes(g.basis);
    const name=android?androidName(g.basis)+(linked?" · 已关联栈 PSS":""):"Call Tree Bytes";
    const metrics=g.basis==="smaps"?[{source:"RSS",value:g.rss},{source:"PSS",value:g.pss}]:
      [{source:name,value:linked?g.system_vm?.linked:g.bytes}];
    if(!series.has(key))series.set(key,[]);
    series.get(key).push({id:g.id,time:nativeTime(g),project:g.project,platform:g.platform,model:g.model,
      trendKey:key,scene:g.checkpoint,filename:g.filename,archiveName:!g.filename&&g.id+".json",context:[g.build,g.pid!=null?"PID "+g.pid:"",g.source].filter(Boolean).join(" · "),metrics});
  }
  return [...series.values()].map(rows=>rows.sort(trendByTime));
}
function stackTrend(body,items,android){
  const cards=stackTrendSeries(items,android).flatMap(rows=>rows[0].metrics.map(({source})=>
    archiveTrendPlot(rows,source,JSON.stringify([rows[0].trendKey,source]))));
  body.innerHTML=`<div class="trend-grid">${cards.join("")}</div>`;
  mountTrendOrder(body.querySelector(".trend-grid"),android?"android":"native");
  for(const el of body.querySelectorAll("[data-artifact]")){
    el.onclick=()=>switchModuleView("detail",el.dataset.artifact);
    el.onkeydown=e=>{if(["Enter"," "].includes(e.key)){e.preventDefault();el.onclick();}};
  }
}
async function nativeWorkspace(app){
  const android=STATE.module==="android",s=STATE[STATE.module];
  const listing=s.view==='archive';
  const ids=s.view==="compare"?[s.compLeft,s.compRight]:s.view==="trend"?s.trendIds:null;
  const byId=new Map(s.items.map(g=>[g.id,g]));
  const items=ids?.length?ids.map(id=>byId.get(id)).filter(Boolean):s.items;
  const title=(android?"Android":"iOS")+" Malloc Stack Log";
  const q=sel=>app.querySelector(sel);
  const val=(v,bytes=true)=>Number.isFinite(v)?bytes?fmtBytes(v):omInt(v):'—';
  const card=(title,value,note)=>`<div class="kpi"><div class="lbl">${esc(title)}</div><div class="val">${esc(value)}</div><div class="sub">${esc(note)}</div></div>`;
  app.innerHTML=`<section class="native-work">${listing?"":s.view==="trend"?trendHeader(items.length):`<div class="panel-hdr">${archiveBack()}<h2 class="panel-title">${title} · ${({detail:"详情",compare:"对比"})[s.view]||""}</h2></div>`}<div id="nativeBody"></div></section>`;
  const body=q('#nativeBody');
  if(s.view==="compare"&&(items.length!==2||items[0]===items[1])){body.textContent="请选择两份不同的可用记录";return;}
  if(s.view==="detail"&&!byId.has(s.activeId)){body.textContent="记录不可用";return;}
  if(!listing&&!items.length){body.textContent="当前筛选没有可用记录";return;}
  if(listing)return stackRecords(body,items,android,title);
  if(s.view==="trend")return stackTrend(body,items,android);
  if(android){
    if(s.view==="detail")return androidDetail(body,byId.get(s.activeId));
    return androidSeries(body,items,s.view);
  }
  const compare=s.view==='compare';
  let a=compare?items[0]:items.find(g=>g.id===s.activeId)||items[0],b;
  body.innerHTML='<div class="chip-row" id="nativePicker"></div><div id="nativeResult"></div>';
  const result=q('#nativeResult');
  if(compare)b=items[1];
  let revision=0;
  async function show(){
    const token=++revision;
    if(compare&&(!b||a===b)){result.textContent='需要两份独立采集。选择相同机型、同构建和同口径的记录。';return;}
    if(compare&&!nativeCompatible(a,b)){result.textContent='平台、机型、主镜像或采集口径不一致，无法对齐。';return;}
    result.textContent='读取调用树…';
    const params=new URLSearchParams({id:a.id});if(b)params.set('b',b.id);
    const g=await apiGet('/api/memgraph/summary?id='+a.id);
    if(token!==revision||!body.isConnected)return;
    const counts=[g.count,g.no_stack_malloc_count,g.no_stack_vm_count];
    const percent=counts.every(x=>Number.isSafeInteger(x)&&x>=0)
      ?100*g.count/(g.count+g.no_stack_malloc_count+g.no_stack_vm_count):null;
    const budgets=g.budgets||[];
    const metric=(label,key,bytes,note)=>card(label,b?val(b[key],bytes):val(g[key],bytes),b?'A '+val(g[key],bytes)+' · Δ '+(b[key]==null||g[key]==null?'—':bytes?fmtSignedBytes(b[key]-g[key]):omSigned(b[key]-g[key])):note);
    result.innerHTML=`<p>${esc(nativeLabel(g))} · ${esc(g.os||'—')}</p>
      <div class="native-metrics">${metric('Call Tree Bytes','bytes',true,omInt(g.bytes)+' B')}${metric('有栈记录','count',false,Number.isFinite(percent)?percent.toFixed(2)+'% · 按记录数':'覆盖未知')}
      ${metric('未符号化节点','unresolved',false,'共 '+omInt(g.nodes_count)+' 节点')}${metric('Footprint','footprint',true,g.footprint==null?'未获取':g.footprint_source==='xfootprint'?'xfootprint · '+omInt(g.footprint)+' B':'memgraph · physFootprint')}</div>
      <p class="alt-note">${esc(g.source)} · ${esc(g.observation)} · malloc + VM 计费大小。无栈 malloc ${omInt(g.no_stack_malloc_count)} 条 / ${val(g.no_stack_malloc_bytes)}，无栈 VM ${omInt(g.no_stack_vm_count)} 条 / ${val(g.no_stack_vm_bytes)}。未纳入树。</p>
      ${compare?'<p class="alt-note">显示 B 和 B−A，悬停查看 A。无匹配侧保留空值；按镜像 UUID、偏移、符号和父路径对齐。</p>':`<details class="panel native-budget"><summary>函数预算 · ${esc(g.config_error||g.tier||'未匹配配置')} · ${budgets.length?budgets.length+' 项':'未评估'}</summary>
      ${budgets.map(r=>`<div><b>${esc(r.label)} · ${esc(r.status)}</b>　${esc(r.module)} / ${esc(r.selector)} · ${esc((r.ancestors||[]).join(' → '))}
        <p>已观测 ${val(r.observed,r.metric==='bytes')} / 上限 ${val(r.limit,r.metric==='bytes')} · ${omInt(r.hits)} 条最外层路径</p>
        ${(r.examples||[]).map(x=>esc(x.symbol)+' @ '+esc(x.offset)).join(' · ')}</div>`).join('')||'未设置正式预算。仅对同口径的函数调用路径评估。'}</details>`}
      <section class="panel"><div class="panel-hdr"><h3 class="panel-title">Call Tree · ${compare?'B / Δ':'累计'}</h3><button class="chip" id="nativeReset">收起到首层</button></div>
      <div class="om-virtual" id="nativeTree"></div><div id="nativeSelected" class="alt-note"></div></section>`;
    let orientation;
    if(!compare){
      const info=document.createElement("div");
      info.className="ios-memory-details";
      info.innerHTML='<p class="alt-note">正在读取 xvmmap 和 xfootprint…</p>';
      info.append(result.querySelector('p.alt-note'));
      orientation=nativeTabs(result,info,result.querySelector('section.panel'),g);
      iosMemoryDetails(result,info,g);
      result.querySelector('p')?.remove();
    }
    await nativeTree(result,params,compare,g.bytes,b?.bytes,orientation);
  }
  await show();
}

function iosSummaryTable(title,headers,source,foot=false){
  const section=document.createElement("section");
  section.className="panel ios-report";
  const total=row=>row[0]==="TOTAL"||row[0].startsWith("TOTAL,");
  const footer=source.filter(total),rows=source.filter(r=>!total(r));
  const rowHtml=row=>{
    const [name,...cells]=row;
    const note=!foot&&cells.length===headers.length?cells.pop():"";
    return `<tr><td>${esc(name)}${note?` <span title="${esc(note)}" aria-label="${esc(note)}">ⓘ</span>`:""}</td>${cells.map((v,i)=>foot&&i<3?
      `<td title="${omInt(v)} B">${esc(omBytes(v))}</td>`:`<td>${esc(String(v))}</td>`).join("")}</tr>`;
  };
  section.innerHTML=`<h3 class="panel-title">${esc(title)}</h3><div class="scroll-box" tabindex="0"><table class="data" aria-label="${esc(title)}">
    <thead><tr>${headers.map(h=>`<th scope="col"><button>${esc(h)}</button></th>`).join("")}</tr></thead>
    <tbody></tbody><tfoot>${footer.map(rowHtml).join("")}</tfoot></table></div>`;
  const body=section.querySelector('tbody'),buttons=section.querySelectorAll('button');
  let key=-1,sign=1;
  const number=v=>parseFloat(v)*1024**Math.max(0,"BKMGT".indexOf(String(v).slice(-1)));
  function draw(){
    body.innerHTML=rows.map(rowHtml).join("");
    buttons.forEach((b,i)=>{
      b.textContent=headers[i]+(i!==key?"":sign===1?" ↑":" ↓");
      b.parentElement.setAttribute("aria-sort",i!==key?"none":sign===1?"ascending":"descending");
    });
  }
  buttons.forEach((b,i)=>b.onclick=()=>{
    sign=key===i?-sign:i?-1:1;key=i;
    rows.sort((a,b)=>{
      if(!i)return sign*a[0].localeCompare(b[0]);
      const x=number(a[i]),y=number(b[i]);
      return Number.isNaN(x)||Number.isNaN(y)?Number(Number.isNaN(x))-Number(Number.isNaN(y)):sign*(x-y);
    });
    draw();body.closest(".scroll-box").scrollTop=0;
  });
  draw();
  return section;
}

async function iosMemoryDetails(result,info,g){
  const original=info.lastElementChild;
  const kpi=result.querySelector(".native-metrics .kpi:last-child");
  const message=(title,err)=>`<section class="panel"><h3 class="panel-title">${title}</h3><p class="alt-note">${esc(err)}</p></section>`;
  try{
    const {vmmap:vm,footprint:fp}=await apiGet("/api/memgraph/ios-details?id="+g.id);
    if(!info.isConnected)return;
    info.replaceChildren();
    if(vm.error)info.insertAdjacentHTML("beforeend",message("xvmmap -summary",vm.error));
    else{
      const table=iosSummaryTable("xvmmap -summary · 虚拟内存区域",["区域类型","虚拟","驻留","脏页","换出","Volatile","Nonvol","Empty","区域数"],vm.regions);
      const notes=vm.regions.filter(r=>r.at(-1)).map(r=>r[0]+" · "+r.at(-1));
      const details=document.createElement("details");
      details.innerHTML='<summary>区域说明与 MALLOC ZONE</summary>'+[...vm.notes,...notes,vm.warning].filter(Boolean).map(s=>`<p class="alt-note">${esc(s)}</p>`).join("");
      if(vm.zones.length)details.append(iosSummaryTable("MALLOC ZONE · 分区明细",["分区","虚拟","驻留","脏页","换出","分配数","已分配","碎片","碎片率","区域数"],vm.zones));
      table.append(details);info.append(table);
    }
    if(fp.error)info.insertAdjacentHTML("beforeend",message("xfootprint",fp.error));
    else{
      const table=iosSummaryTable("xfootprint · "+omBytes(fp.bytes),["类别","脏页 Dirty","干净页 Clean","可回收","区域数"],fp.rows,true);
      if(fp.warning)table.insertAdjacentHTML("beforeend",`<details><summary>XTools 提示</summary><pre>${esc(fp.warning)}</pre></details>`);
      info.append(table);
      if(g.footprint==null){
        kpi.querySelector(".val").textContent=omBytes(fp.bytes);
        kpi.querySelector(".sub").textContent="xfootprint · "+omInt(fp.bytes)+" B";
      }
    }
    info.append(original);
  }catch(e){
    if(info.isConnected)info.innerHTML=message("xvmmap -summary / xfootprint",e.message)+original.outerHTML;
  }
}

function mslShare(bytes,total){
  return Number.isFinite(bytes)&&Number.isFinite(total)&&total>0?bytes/total:null;
}
function mslPercent(value){
  return value==null?'—':value===1?'100%':(100*value).toFixed(2)+'%';
}
function mslDirection(container,source){
  const input=document.createElement('select');
  input.setAttribute('aria-label','调用方向');
  input.innerHTML='<option value="forward">正向</option><option value="inverted">倒置</option>';
  input.value=source.source_direction;
  const caption=document.createElement('span');
  caption.className='alt-note';
  const evidence={explicit:'导出参数',inferred:'顶层帧推断',fallback:'证据不足，默认正向'};
  caption.textContent=(source.source_direction==='inverted'?'源栈倒置':'源栈正向')+' · '+evidence[source.direction_evidence];
  container.append(input,caption);
  return input;
}
function vmIntervalRows(host,rows,index){
  const items=index===null?rows:rows.filter(r=>r[0].includes(index));
  if(!items.length)return;
  const table=document.createElement('div');
  table.className='scroll-box';
  table.style.maxHeight='240px';
  table.innerHTML=`<table class="data"><thead><tr><th>区间 [起，止)</th><th>PSS 字节</th><th>系统调用 · 原始行</th><th>调用长度（字节）</th><th>核对方式</th></tr></thead>
  <tbody>${items.map(([,lo,hi,n,line,op,size,how,reason,tid,us,category])=>`<tr><td>${esc(lo)} – ${esc(hi)}</td><td>${omInt(n)}</td><td title="TID ${esc(tid??'—')} · BOOTTIME ${esc(us??'—')} µs">${op?esc(op)+' · '+esc(line):esc(reason)}${category?' · '+esc(category)+(op&&index===null?' · '+esc(reason):''):''}</td><td>${size==null?'—':omInt(size)}</td><td>${esc(how)}</td></tr>`).join('')}</tbody></table>`;
  host.append(document.createTextNode(' · 同一调用可跨多个区间，调用长度不可逐行相加。'),table);
}

// The focus owner survives omWindow replacing its visible row elements.
function stackNavigation(host,step=15,rowHeight=34){
  host.tabIndex=0;
  host.classList.add('stack-nav');
  if(!host.hasAttribute('aria-label'))host.setAttribute('aria-label','树表，使用上下键选择，左右键折叠或展开');
  const rail=document.createElement('input');
  rail.type='range';rail.className='stack-pan';rail.min=0;rail.max=0;rail.value=0;
  rail.setAttribute('aria-label','函数列横向滚动');
  host.after(rail);
  const ctx=document.createElement('canvas').getContext('2d');
  let rows=[],current=null,action=null,width=0,total=0;
  function pan(x,animate){
    rail.value=String(Math.round(x));
    host.classList.toggle('stack-smooth',animate);
    host.style.setProperty('--stack-x',-Number(rail.value)+'px');
  }
  rail.oninput=()=>pan(rail.value,false);
  function wheel(e){
    if(!e.target.closest('[role="cell"]:first-child,td:first-child')||e.ctrlKey)return;
    const dx=e.shiftKey?e.deltaY:e.deltaX;
    if(!dx||(!e.shiftKey&&Math.abs(dx)<Math.abs(e.deltaY)))return;
    if(!rail.hidden){e.preventDefault();pan(Number(rail.value)+dx,false);}
  }
  host.addEventListener('wheel',wheel,{passive:false});
  function fit(){
    const head=host.querySelector('[role="columnheader"],th');
    if(!head||!head.clientWidth)return;
    width=head.clientWidth-16;
    rail.style.width=head.clientWidth+'px';
    rail.max=String(Math.max(0,Math.ceil(total-width)));
    rail.hidden=total<=width;
    const left=(current?.depth||0)*step;
    const right=left+(current?.span||0);
    const x=Number(rail.value);
    // Keep the disclosure arrow and the beginning of an oversized name visible.
    pan(!current?0:Math.min(left,Math.max(x,right-width)),true);
  }
  const resize=new ResizeObserver(()=>{
    if(!host.isConnected){resize.disconnect();return;}
    fit();
  });
  resize.observe(host);
  host.onkeydown=e=>{
    if(e.target!==host||e.altKey||e.ctrlKey||e.metaKey||!rows.length)return;
    if(!['ArrowDown','ArrowUp','ArrowLeft','ArrowRight'].includes(e.key))return;
    e.preventDefault();
    const i=rows.indexOf(current);
    if(i<0){action(rows[0],false);return;}
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){
      const target=rows[i+(e.key==='ArrowDown'?1:-1)];
      if(target)action(target,false);
    }else if(e.key==='ArrowRight'){
      if(!current.kids||current.loading)return;
      if(!current.open)action(current,true);
      else if(rows[i+1]?.depth===current.depth+1)action(rows[i+1],false);
    }else if(current.open&&current.kids)action(current,true);
    else if(current.depth>0)action(current.parent,false);
  };
  return {
    dispose(){resize.disconnect();rail.remove();host.onkeydown=null;host.removeEventListener('wheel',wheel);host.classList.remove('stack-nav');},
    clear(){rows=[];current=null;rail.hidden=true;pan(0,false);},
    sync(list,selected,activate,view){
      rows=list;current=selected;action=activate;
      const sample=host.querySelector('.om-link,.marker-name');
      if(sample)ctx.font=getComputedStyle(sample).font;
      total=0;
      for(const row of rows){
        row.span??=Math.ceil(ctx.measureText(row.name).width)+24;
        total=Math.max(total,row.depth*step+row.span);
      }
      fit();
      if(!selected)return;
      const index=rows.indexOf(selected);
      if(index<0)return;
      const y=index*rowHeight;
      const bottom=y+rowHeight*2-host.clientHeight;
      if(y<host.scrollTop||bottom>host.scrollTop){
        host.scrollTop=y<host.scrollTop?y:bottom;
        view.draw();
      }
      if(document.activeElement===host){
        host.querySelector('.selected-row')?.scrollIntoView({block:'nearest',inline:'nearest'});
      }
    }
  };
}
async function nativeTree(panel,params,compare,rootA,rootB,shared,intervals,drill,android=false){

  const denominator=compare?rootB:rootA;
  const share=r=>mslShare((compare?r.b:r.a)?.bytes,denominator);
  const host=panel.querySelector('#nativeTree'),detail=panel.querySelector('#nativeSelected');
  const reset=panel.querySelector('#nativeReset');
  const nav=stackNavigation(host);
  const jump=drill?document.createElement('button'):null;
  if(jump){
    jump.className='chip';jump.textContent='查看关联内存明细';
    jump.disabled=true;reset.after(jump);
  }
  let direction=shared;
  if(!direction){
    const ref=await apiGet('/api/memgraph/summary?id='+params.get('b'));
    if(!panel.isConnected||!reset.isConnected)return;
    const box=document.createElement('span');box.className='chip-row';reset.before(box);
    direction=mslDirection(box,ref);
    box.lastChild.textContent='B '+box.lastChild.textContent;
  }
  let root,revision=0;
  const total=document.createElement('span');total.className='alt-note';reset.before(total);
  let sort={key:'bytes',asc:false},selected=null;
  const label=n=>n.named?n.symbol:(n.module&&n.offset?n.module+' + '+n.offset:n.symbol);
  async function load(row){
    const query=new URLSearchParams(params);
    query.set('direction',direction.value);
    if(row.ia!=null)query.set('pa',row.pa);
    if(row.ib!=null)query.set('pb',row.pb);
    row.rows=await apiGet('/api/memgraph/children?'+query);
    for(const r of row.rows){
      if(r.ia!=null)r.pa=row.pa+r.ia+'.';
      if(r.ib!=null)r.pb=row.pb+r.ib+'.';
      if(nav)r.parent=row;
      r.depth=row.depth+1;r.node=r.b||r.a;r.name=label(r.node);r.module=r.node.module||'—';
    }
  }
  function metric(key,title,bytes){
    const fmt=bytes?fmtBytes:omInt;
    return {key,title,fr:compare?'185px':'105px',cell:r=>{
      const a=r.a?.[key],b=r.b?.[key],delta=a==null||b==null?null:b-a;
      if(!compare)return `<span title="${omInt(a)}">${fmt(a)}</span>`;
      return `<span class="snap-pair" title="A ${a==null?'—':fmt(a)}"><span>${b==null?'—':fmt(b)}</span><span class="${delta>0?'up':delta<0?'down':'flat'}">${delta==null?'—':bytes?fmtSignedBytes(delta):omSigned(delta)}</span></span>`;
    }};
  }
  function draw(){
    if(!host.isConnected)return;
    const rows=[],stack=[];
    function push(parent){
      const k=sort.key,read=r=>k==='share'?share(r):k==='name'||k==='module'?r[k]:(compare?r.b:r.a)?.[k];
      parent.rows.sort((a,b)=>{
        const x=read(a),y=read(b);
        if(x==null||y==null)return (x==null)-(y==null);
        return (sort.asc?1:-1)*(typeof x==='string'?x.localeCompare(y):x-y)||a.name.localeCompare(b.name);
      });
      for(let i=parent.rows.length-1;i>=0;i--)stack.push(parent.rows[i]);
    }
    push(root);
    while(stack.length){
      const r=stack.pop();rows.push(r);if(r.open&&r.rows)push(r);
    }
    const view=omWindow(host,[
      {key:'name',title:'函数 / 镜像偏移',fr:nav?'minmax(0,3fr)':'minmax(285px,3fr)',cell:r=>`<span class="om-tree-label" style="padding-left:${nav?r.depth*15:Math.min(145,r.depth*15)}px">
        ${r.kids?`<button class="om-toggle" aria-expanded="${!!r.open}" aria-label="${r.open?'折叠':'展开'} ${esc(r.name)}">${r.loading?'…':r.open?'▾':'▸'}</button>`:'<span class="om-toggle"></span>'}
        <button class="om-link" title="${esc(r.name)}">${esc(r.name)}</button></span>`},
      {key:'module',title:'镜像',fr:'minmax(140px,1fr)',cell:r=>esc(r.module)},
      metric('bytes','累计大小',true),
      {key:'share',title:compare?'内存占比 B':'内存占比',fr:'105px',cell:r=>mslPercent(share(r))},
      panel.dataset.counts==='off'?{title:'累计次数',fr:'105px',cell:()=>'<span title="当前导出未提供逐帧次数">—</span>'}:metric('count','累计次数',false)
    ],rows,{sort,scroll:host.scrollTop,selected:r=>selected===r,onSort:k=>{sort={key:k,asc:k===sort.key?!sort.asc:['module','name'].includes(k)};draw();},
      onClick:(r,e)=>activate(r,!!e.target.closest('.om-toggle')&&r.kids)});
    nav?.sync(rows,selected,activate,view);
  }
  async function activate(r,toggle){
    if(nav)host.focus({preventScroll:true});
    if(!toggle||nav){
      selected=r;
      detail.textContent=[r.name,r.module,r.node.uuid,r.node.offset,r.node.named||(intervals&&!r.node.offset)?'':'缺符号'].filter(Boolean).join(' · ');
      if(drill){
        const scope={path:r.pa.split('.').filter(Boolean).map(Number),reverse:direction.value==='inverted',name:r.name};
        jump.disabled=false;
        jump.onclick=()=>{drill.select(scope);drill.show();};
        drill.select(scope);
      }else if(intervals&&direction.value==='forward')vmIntervalRows(detail,intervals,r.ia);
    }
    if(toggle){
      if(r.loading){if(nav){r.open=false;draw();}return;}
      r.open=!r.open;
      if(r.open&&!r.rows){
        const token=revision;
        r.loading=true;draw();
        try{await load(r);}catch(err){
          r.open=false;
          if(token===revision&&(!nav||selected===r))detail.textContent=err.message;
        }finally{r.loading=false;}
        if(token!==revision)return;
      }
    }
    draw();
  }
  async function reload(){
    nav?.clear();
    const token=++revision,next={mode:direction.value,ia:0,ib:compare?0:null,pa:'.',pb:'.',depth:-1};
    if(drill){drill.select(null);jump.disabled=true;jump.onclick=null;}selected=null;reset.disabled=true;host.scrollTop=0;detail.textContent='';host.textContent='读取调用栈…';
    await load(next);
    if(token!==revision)return;
    root=next;
    total.textContent=(compare?'A '+omBytes(rootA)+' · B ':'Root ')+omBytes(denominator)+' · '+mslPercent(mslShare(denominator,denominator));
    reset.disabled=false;draw();
  }
  const update=()=>reload().catch(e=>host.textContent=e.message);
  direction.addEventListener('change',()=>{if(!host.closest('[hidden]'))update();});
  direction.addEventListener('showtree',()=>{if(root?.mode!==direction.value)update();});
  await reload();
  panel.querySelector('#nativeReset').onclick=()=>{for(const r of root.rows)r.open=false;host.scrollTop=0;if(drill){drill.select(null);jump.disabled=true;jump.onclick=null;}selected=null;detail.textContent='';draw();};
}

function nativeCapture(panel){
  panel.innerHTML=`<details class="panel native-capture"><summary>iOS 真机采集 · Malloc Stack Logging</summary>
    <p>仅本机 USB 授权目标。通过 MallocStackLogging=1 和 MallocStackLoggingNoCompact=1 启动所选 App。会重启已运行的 App 并中断当前操作。</p>
    <div class="chip-row"><button class="btn" data-find>刷新授权设备</button>
    <select aria-label="授权设备" disabled></select><select aria-label="授权 App" disabled></select>
    <button class="btn btn-primary" data-start disabled>启动采集</button><button class="chip" data-stop hidden>取消采集</button></div>
    <label>超时（秒） <input type="number" min="30" max="900" required value="180" data-timeout></label>
    <label><input type="checkbox" data-consent> 确认启动或重启所选开发 App 并采集 .memgraph</label>
    <p role="status"></p></details>`;
  const [devices,apps]=panel.querySelectorAll('select');
  const start=panel.querySelector('[data-start]'),find=panel.querySelector('[data-find]'),status=panel.querySelector('[role=status]');
  const url='/api/memgraph/capture/';
  const cancel=panel.querySelector('[data-stop]'),confirmLaunch=panel.querySelector('[data-consent]');
  let targets=[],timer,jobId;
  cancel.onclick=async()=>{
    const id=jobId;
    if(!id)return;
    cancel.disabled=true;
    try{await apiPost(url+'cancel',{job:id});if(jobId===id)status.textContent='正在取消…';}
    catch(e){if(jobId===id){cancel.disabled=false;status.textContent=e.message;}}
  };
  confirmLaunch.onchange=()=>start.disabled=!apps.value||!confirmLaunch.checked;
  apps.onchange=()=>{confirmLaunch.checked=false;start.disabled=true;};
  const failed=error=>{
    status.textContent=error.message;
    jobId=null;cancel.hidden=true;find.disabled=confirmLaunch.disabled=false;
    panel.querySelector("[data-timeout]").disabled=false;
    devices.disabled=!targets.length;apps.disabled=!devices.value;apps.onchange();
  };
  const poll=async job=>{
    if(!panel.isConnected)return;
    if(jobId&&jobId!==job.job)return;
    jobId=job.running?job.job:null;
    status.textContent=job.message;
    cancel.hidden=!job.running||!job.cancellable;
    cancel.disabled=!!job.cancel;
    devices.disabled=apps.disabled=!!job.running||!targets.length;
    start.disabled=!!job.running||!apps.value||!confirmLaunch.checked;find.disabled=!!job.running;
    panel.querySelector("[data-timeout]").disabled=confirmLaunch.disabled=!!job.running;
    if(job.running){
      clearTimeout(timer);
      timer=setTimeout(async()=>{
        timer=null;
        try{await poll(await apiGet(url+'status?job='+encodeURIComponent(jobId)));}
        catch(e){failed(e);}
      },900);
    }else if(job.id){
      await nativeRefresh();
      if(panel.isConnected&&STATE.module==='native')switchModuleView('detail',job.id);
    }
  };
  devices.onchange=()=>{
    apps.innerHTML='<option value="">选择 App</option>'+targets.filter(t=>t.udid===devices.value).map(t=>`<option>${esc(t.bundle)}</option>`).join('');
    apps.disabled=!devices.value;apps.onchange();
  };
  find.onclick=async()=>{
    find.disabled=start.disabled=devices.disabled=apps.disabled=true;
    status.textContent="读取授权设备与 App…";
    targets=[];confirmLaunch.checked=false;devices.innerHTML=apps.innerHTML='';
    try{
      const data=await apiGet(url+'targets');
      if(!data.installed){status.textContent='本机未部署 xmsl-collector 或解析器';return;}
      targets=data.targets;
      devices.innerHTML='<option value="">选择设备</option>'+[...new Set(targets.map(t=>t.udid))].map(id=>`<option value="${esc(id)}">USB · ${esc(id)}</option>`).join('');
      devices.disabled=!targets.length;devices.onchange();
      status.textContent=targets.length?'请选择设备与 App':'未找到同时在线、已安装且已授权的 App，请核对设备与本机 memgraph-devices.json。';
      if(data.invalid)status.textContent+=' · 已忽略 '+data.invalid+' 条无效设备配置';
    }catch(e){status.textContent=e.message;}
    finally{if(!timer)find.disabled=false;}
  };
  start.onclick=async()=>{
    const target={udid:devices.value,bundle:apps.value};
    const timeout=panel.querySelector("[data-timeout]");
    if(!target.bundle||!confirmLaunch.checked||!timeout.reportValidity())return;
    confirmLaunch.checked=false;
    timeout.disabled=confirmLaunch.disabled=start.disabled=find.disabled=devices.disabled=apps.disabled=true;
    try{
      const res=await fetch(url+'start',{method:'POST',mode:'same-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify({target,confirm_launch:true,timeout_secs:timeout.valueAsNumber})});
      const job=await responseJson(res);if(!res.ok)throw Error(job.error);
      await poll(job);
    }catch(e){failed(e);}
  };
  window.__windowCleanups.push(()=>clearTimeout(timer));
  find.onclick();
}

function stackRecords(body,items,android,title){
  const module=android?"android":"native",nav=captureListState(STATE[module]);
  const basisName=k=>k==="smaps"?"smaps":androidName(k);
  const records=items.map(g=>{
    const time=nativeTime(g);
    const phase=g.checkpoint||({early:"启动早期",startup_10s:"约 10 秒",loaded:"Unity 加载结束",after:"采集后"})[g.stage]||"";
    const identity=android?[g.project,g.pid!=null?"PID "+g.pid:"",basisName(g.basis)].filter(Boolean).join(" · "):
      g.filename||[g.project,g.version,g.id.slice(0,8)].filter(Boolean).join(" · ");
    return {artifact_id:g.id,original_filename:g.filename||identity,blob_available:true,
      captured_at_utc:Number.isFinite(time)?new Date(time).toISOString():null,
      platform:g.platform,device_model:g.model,tier:g.tier,scene:android&&g.filename?[phase,identity].filter(Boolean).join(" · "):phase,
      app_version:g.version||g.build?.slice(0,12),keywords:[g.build,g.id,g.basis].join(" "),g};
  }).sort((a,b)=>(cpuDateMs(b)||0)-(cpuDateMs(a)||0)||a.artifact_id.localeCompare(b.artifact_id));
  renderCaptureList(body,{
    module,nav,records,detail:"detail",title:title+t(" 采集记录"," captures"),
    search:android?t("进程、包名或 PID","Process, package or PID"):t("项目、机型或构建","Project, device or build"),
    extra:android?{label:t("观测域","Domain"),values:[...new Set(items.map(g=>g.basis))],name:basisName}:null,
    accept:({g},basis)=>!android||(basis?g.basis===basis:!g.balance||g.basis==="smaps"),
    headers:android?[t("独立观测","Observation")]:["Call Tree",t("有栈记录","With stacks"),t("未符号化节点","Unresolved")],
    cells:({g})=>android?`<td>${g.basis==="smaps"?"RSS "+omBytes(g.rss)+" / PSS "+omBytes(g.pss):g.observation==="cold_vm"&&["system_pss_map","system_pss_state"].includes(g.basis)?
        "已关联栈 PSS "+(Number.isFinite(g.system_vm?.linked)?omBytes(g.system_vm.linked):"—")+"<small>smaps PSS "+omBytes(g.bytes)+"</small>":omBytes(g.bytes)}<small>${esc(g.sampling||"")}</small></td>`:
      `<td>${omBytes(g.bytes)}</td><td>${omInt(g.count)}</td><td>${omInt(g.unresolved)}</td>`
  });
}
function androidSnapshot(g,phase,items){
  const time=g.timing?.[phase]||g.timing?.startup?.[phase]?.captured_at;
  if(g.basis!=='sampled_live'||!g.snapshot_run||!time||!g.start_ticks)return;
  const matches=items.filter(r=>r.source==='android-tools.smaps'&&r.basis==='smaps'&&
    r.run===g.snapshot_run&&r.pid===g.pid&&r.start_ticks===g.start_ticks&&r.project===g.project&&r.captured===time);
  return matches.length===1?matches[0]:undefined;
}
function bindAndroidPss(panel){
  if(!panel?.querySelector('svg'))return;
  const rows=[...panel.querySelectorAll('tbody tr')];
  const slices=[...panel.querySelectorAll('svg path,svg circle')];
  function choose(i,fromPie){
    const row=rows[i];
    rows.forEach(r=>r.setAttribute('aria-selected',String(row===r)));
    slices.forEach(s=>s.classList.toggle('selected',Number(s.dataset.slice)===i));
    if(fromPie){
      const box=row.closest('.pss-list'), bounds=box.getBoundingClientRect();
      const item=row.getBoundingClientRect(), top=bounds.top+box.querySelector('thead').offsetHeight;
      if(item.top<top)box.scrollTop+=item.top-top;
      else if(item.bottom>bounds.bottom)box.scrollTop+=item.bottom-bounds.bottom;
      const rect=row.getBoundingClientRect();
      if(rect.top<0||rect.bottom>window.innerHeight)row.scrollIntoView({block:'nearest'});
    }
  }
  slices.forEach(s=>s.onclick=()=>choose(Number(s.dataset.slice),true));
  rows.forEach((row,i)=>{
    row.tabIndex=0;
    row.setAttribute('aria-selected','false');
    row.onclick=()=>choose(i,false);
    row.onkeydown=e=>{
      if(e.key==='Enter'||e.key===' '){e.preventDefault();choose(i,false);}
      if(e.key==='ArrowDown'||e.key==='ArrowUp'){
        e.preventDefault();
        rows[i+(e.key==='ArrowDown'?1:-1)]?.focus();
      }
    };
  });
}
function androidPssBreakdown(sys,ki){
  const valid=n=>Number.isSafeInteger(n)&&n>=0;
  const size=n=>!valid(n)?'—':n>=1024?(n/1024).toFixed(2)+' MiB':ki(n);
  const categories=Object.entries(sys.categories||{});
  // Only the mutually exclusive MemoryInfo rows and its separate SwapPss.
  const rows=categories.filter(([key])=>key!=='SwapPss');
  const complete=rows.length>0 && rows.length===categories.length && valid(sys.pss) &&
    valid(sys.swap) && rows.every(([,n])=>valid(n));
  rows.push(['SwapPss',sys.swap]);
  rows.sort(([,a],[,b])=>(valid(b)?b:-1)-(valid(a)?a:-1));
  const sum=complete?rows.reduce((total,[,n])=>total+n,0):null;
  const closed=sum===sys.pss && sys.pss>0;
  const reason=!complete?'分类或 SwapPss 缺测或重复':sum!==sys.pss?'分类合计 '+size(sum)+'，与总 PSS 不符':'总 PSS 为零';
  const names=new Map([['Dalvik Heap','Java/ART 堆（Dalvik Heap）'],['Dalvik Other','Java/ART 其他（Dalvik Other）']]);
  const palette=['#6595ed','#2bc4b6','#f5b754','#ae8df7','#f47e88','#54c4fb','#99ce67',
    '#e99256','#da86cd','#7dd9c5','#9ea9f9','#ecd569','#5da590','#d37959','#bfabdf',
    '#7cc4a4','#f5a9bc','#81a9c9','#bbcd84'];
  const point=n=>{
    const angle=2*Math.PI*n/sys.pss;
    return n===0||n===sys.pss?'0 -100':(100*Math.sin(angle))+' '+(-100*Math.cos(angle));
  };
  let cursor=0;
  const slices=[];
  const detail=rows.map(([key,n],i)=>{
    const label=esc(names.get(key)||key);
    const color=palette[i]||'hsl('+((i*137.508)%360)+' 65% 68%)';
    const pct=closed?100*n/sys.pss:null;
    const share=!closed?'—':pct>0&&pct<0.01?'&lt;0.01%':pct.toFixed(2)+'%';
    const title=label+' · '+ki(n)+' · '+share;
    if(closed&&n>0){
      const shape=n===sys.pss?'<circle r="100"':'<path d="M0 0 L'+point(cursor)+' A100 100 0 '+(n*2>sys.pss?1:0)+' 1 '+point(cursor+n)+' Z"';
      slices.push(shape+' data-slice="'+i+'" fill="'+color+'"><title>'+title+'</title>'+(n===sys.pss?'</circle>':'</path>'));
      cursor+=n;
    }
    return `<tr title="${title}"><td><span class="pss-key"><i style="background:${closed?color:'var(--muted)'}"></i>${label}</span></td><td>${size(n)}</td><td>${share}</td></tr>`;
  }).join('');
  const comparable=[sys.pss,sys.smaps,sys.egl,sys.gl,sys.swap].every(valid);
  const bridge=comparable?`分时读取（KiB） · MemoryInfo ${omInt(sys.pss)} − smaps ${omInt(sys.smaps)} − EGL/GL ${omInt(sys.egl+sys.gl)} − SwapPss ${omInt(sys.swap)} = 未解释差额 ${ki(sys.pss-sys.smaps-sys.egl-sys.gl-sys.swap)}`:'MemoryInfo 与 smaps 分时读取，缺少对账数据。';
  return `<div class="android-pss"><div class="pss-pair">
    <figure>${closed?`<svg viewBox="-101 -101 202 202" role="img" aria-label="MemoryInfo 各分类占主进程总 PSS 的比例">${slices.join('')}</svg>`:`<p>${reason}，不显示占比。</p>`}
      <figcaption title="${ki(sys.pss)}">MemoryInfo 总 PSS · ${size(sys.pss)}</figcaption></figure>
    <div class="pss-list"><table class="data"><thead><tr><th>分类</th><th>大小</th><th>占比</th></tr></thead><tbody>${detail}</tbody></table></div>
  </div></div><p>${bridge}</p>`;
}
function androidTreeMode(basis){
  if(basis==='system_pss_map')return '按映射创建归栈';
  if(basis==='system_pss_state')return '按最后设权归栈';
  return androidName(basis);
}
function vmPathMatch(ids,selection,canonical){
  if(!selection)return true;
  if(!selection.reverse)return ids.includes(selection.path.at(-1));
  return selection.path.every((id,i)=>i<ids.length&&canonical[id]===canonical[ids[ids.length-1-i]]);
}
// All rows belong to the same report. A path alone cannot identify a file.
function vmSortedRows(items,mode,data,intervals,sort,perVma,filtered=false,includeEmpty=()=>true){
  const groups=new Map(),roots=[];
  // Only VMA rows contribute to file totals. A path filter narrows their contribution
  // to the matching intervals, while the raw smaps value stays in the inspector.
  const matches=new Map();
  if(!mode&&data){
    for(const i of items){
      const id=data.links[i][0];
      if(!matches.has(id))matches.set(id,[]);
      matches.get(id).push(i);
    }
  }
  const source=!mode&&data?data.vmas.keys():items;
  for(const x of source){
    if(mode===1){
      roots.push({x,id:x[0],line:x[0],op:x[1],time:x[3],
        length:x[1]==='brk'?null:BigInt(x[5][1]),result:BigInt(x[6])});
      continue;
    }
    const v=data?.vmas[x],path=v?.[2]||'';
    const ids=v?(matches.get(x)||[]):[x];
    const count=v?(perVma.get(x)?.length||0):1;
    if(!ids.length&&(count||!includeEmpty(v)))continue;
    const name=path.startsWith('/')?path.split('/').pop():path||'无路径匿名映射';
    const segment=i=>{
      const r=intervals[i];
      return {id:'interval:'+i,x:i,v,name:v?'计账区间':r[11],address:BigInt(r[1]),end:r[2],
        pss:r[3],perm:v?.[3],offset:v?BigInt(v[6]):null,line:r[4],op:r[5],reason:r[8]};
    };
    if(!v){roots.push(segment(x));continue;}
    const single=count===1?segment(ids[0]):null;
    const subtotal=ids.reduce((n,i)=>n+intervals[i][3],0);
    const row={id:'vma:'+x,v,name,address:BigInt(v[0]),end:v[1],perm:v[3],offset:BigInt(v[6]),
      pss:filtered&&count?subtotal:v[7],subtotal,
      x:single?.x,line:single?.line,op:single?.op,reason:single?.reason,count};
    if(count>1)row.children=ids.map(segment);
    // A device node can back unrelated buffers. Keep these and anonymous VMAs independent.
    if(!path.startsWith('/')||path.startsWith('/dev/')||!v[4]||v[4]==='00:00'||!/^\d+$/.test(v[5])||BigInt(v[5])===0n){
      roots.push(row);continue;
    }
    const file=v[4]+'/'+v[5];
    if(!groups.has(file)){
      const group={id:'file:'+file,file,name:row.name,pss:0,children:[],v};
      groups.set(file,group);roots.push(group);
    }
    const group=groups.get(file);
    group.pss+=row.pss;
    group.children.push(row);
  }
  const {key,asc}=sort;
  const cmp=(a,b)=>{
    const u=a[key],v=b[key];
    if(u==null||v==null)return Number(u==null)-Number(v==null);
    return (asc?1:-1)*(u===v?0:u<v?-1:1);
  };
  function sortChildren(row){
    if(!row.children)return;
    row.children.forEach(sortChildren);
    row.children.sort(cmp);
    if(row.file?!['pss','name'].includes(key):['op','line'].includes(key))
      row[key]=row.children[0][key];
  }
  roots.forEach(sortChildren);
  return roots.sort(cmp);
}
function androidVmDetails(host,g){
  const intervals=g.vm_intervals, missing='未采集';
  let data,loading,selection=null,mode=0,active=null;
  const sorts=[{key:'pss',asc:false},{key:'line',asc:true}];
  const opens=[new Set(),new Set()];
  const byLine=new Map(), related=new Map(), perVma=new Map();
  const bytes=n=>n==null?missing:omInt(n)+' B';
  const range=(a,b)=>a+' – '+b;
  const fileName=v=>v?(v[2]||'无路径匿名映射'):missing;
  const fd=e=>e?.[1]==='mmap'?String(BigInt.asIntN(32,BigInt(e[5][4]))):missing;
  const length=e=>e&&e[1]!=='brk'?Number(e[5][1]):null;
  const formatEvent=e=>{
    if(!e)return '无已核实事件';
    const [line,op,tid,enter,exit,args,ret,status,witness,changes]=e;
    const labels={mmap:['addr','length','prot','flags','fd','offset'],mprotect:['addr','length','prot'],
      munmap:['addr','length'],madvise:['addr','length','advice'],brk:['addr'],
      mremap:['old_addr','old_size','new_size','flags',...(BigInt(args[3])&2n?['new_addr']:[])]};
    const params=labels[op].map((k,i)=>k+'='+(k==='fd'?fd(e):args[i])).join(', ');
    const result=status==='failed'?'失败 · errno '+String(-BigInt.asIntN(64,BigInt(ret))):status==='success'?'成功':'仅返回值';
    return `<p><b>#${line} ${esc(op)}</b> · TID ${tid} · BOOTTIME ${enter} → ${exit} µs · ${result} ${esc(ret)}</p>
      <div>${esc(params)} · ${op==='brk'?'':op==='mremap'?'原长度 '+bytes(length(e))+' → 新长度 '+bytes(Number(args[2])):'调用长度 '+bytes(length(e))}</div>
      ${op==='mmap'?'<div>调用时设备 / inode · '+(witness?esc(witness.join(' / ')):missing)+'</div>':''}
      ${changes.length?`<details><summary>存活区间变化 · ${changes.length}</summary>${changes.map(([action,a,b,origin,last,uncertain])=>
        `<div>${esc(action)} · ${esc(range(a,b))} · 创建 #${origin??'—'} · 上次或本次 #${last??'—'} ${uncertain?'· 代次待核':''}</div>`).join('')}</details>`:''}`;
  };
  host.innerHTML=`<div class="chip-row"><button class="chip">VMA 与计账区间</button><button class="chip">系统调用</button>
    <input type="search" aria-label="筛选内存明细" placeholder="操作 / 文件 / 地址 / #行号"><button class="chip" data-all>显示全部</button><button class="chip" data-expand hidden>全部展开</button></div>
    <p class="alt-note"></p><div class="om-virtual android-vm-records" aria-label="内存记录" tabindex="0" style="height:420px;font-size:12px"></div>
    <div style="overflow-wrap:anywhere;margin:10px 0;max-height:260px;overflow:auto"><div data-path class="alt-note"></div><div data-info></div></div>
    <details style="overflow-wrap:anywhere"><summary>证据来源 · PID ${g.pid} · ${esc(g.checkpoint)}</summary>
    <p>映射文件来自检查点 smaps，未采集 dlopen 参数。调用长度、VMA 大小与区间 PSS 分开计量。事件列表包含采集窗口内已释放或未归栈的记录。</p>
    <p>事件行号 · ${esc(g.run)} · 启动 ticks ${g.start_ticks}</p>
    ${Object.entries(g.sources||{}).map(([k,v])=>'<div>'+esc(k)+' · '+esc(v.evidence_id)+'</div>').join('')}</details>`;
  const q=s=>host.querySelector(s),search=q('input'),table=q('.om-virtual'),info=q('[data-info]');
  const controls=[...host.querySelectorAll('.chip-row:first-child button')].slice(0,2);
  const describeVma=v=>v?`<div>smaps · ${esc(range(v[0],v[1]))} · ${esc(v[3])} · 映射大小 ${bytes(Number(BigInt(v[1])-BigInt(v[0])))} · 整段 PSS ${bytes(v[7])}</div>
    <div>映射文件 / 标记 · ${esc(fileName(v))} · 设备 ${esc(v[4])} · inode ${esc(v[5])} · offset ${esc(v[6])}${v[2].startsWith("/")?" · dlopen 参数未采集":""}</div>`:'原始 VMA 未采集';
  function draw(){
    const term=search.value.trim().toLowerCase();
    const selected=selection?intervals.map((r,i)=>vmPathMatch(r[0],selection,g.frame_ids)?i:-1).filter(i=>i>=0):null;
    const allowed=selected&&new Set(selected.flatMap(i=>[intervals[i][4],...(data?.links[i].slice(1,3)||[])].filter(x=>x!=null)));

    const matches=parts=>!term||(/^#\d+$/.test(term)?parts.includes(term):parts.join(' ').toLowerCase().includes(term));
    const items=mode===0?(selected||intervals.map((_,i)=>i)).filter(i=>{
      const r=intervals[i],v=data?.vmas[data.links[i][0]];
      return matches([r[1],r[2],r[5],r[11],r[8],'#'+r[4],...(v?[...v,fileName(v)]:[]),...(data?.links[i].slice(1,3).map(x=>'#'+x)||[])]);
    }):(data?.events||[]).filter(e=>(!allowed||allowed.has(e[0]))&&matches(['#'+e[0],e[1],e[2],...e[5],e[6],e[7],...(related.get(e[0])||[]).map(i=>fileName(data.vmas[data.links[i][0]]))]));
    controls.forEach((b,i)=>b.classList.toggle('active',mode===i));
    const sort=sorts[mode],expanded=opens[mode],filtered=!!(selection||term);
    const roots=vmSortedRows(items,mode,data,intervals,sort,perVma,filtered,
      v=>!selection&&matches([...v,fileName(v)]));
    const branches=[];
    let vmas=0,unbalanced=0;
    function index(row,depth){
      row.depth=depth;
      if(row.count!=null){
        vmas++;
        if(!filtered&&row.subtotal!==row.pss)unbalanced++;
      }
      if(row.children){branches.push(row);row.children.forEach(c=>index(c,depth+1));}
    }
    if(!mode)roots.forEach(r=>index(r,0));
    const total=mode?'':omBytes(roots.reduce((n,r)=>n+r.pss,0));
    q('[data-path]').textContent=selection?.name||'';
    q('.alt-note').textContent=[selection?'已选路径':'全部路径',
      mode?omInt(items.length)+' 条 · 按原始行号去重':
      [data?omInt(vmas)+' 个 VMA':'仅归档区间',omInt(items.length)+' 个计账区间',
        (filtered?'匹配 PSS ':'PSS ')+total,unbalanced?unbalanced+' 个 VMA 区间未对平，按原始 VMA 计':'子项已计入父行'].join(' · ')].join(' · ');
    const toggle=q('[data-expand]');
    toggle.hidden=!branches.length;
    const col=(key,title,fr,cell)=>({key,title,fr,cell});
    const link=(r,label)=>`<button type="button" class="om-link" title="${esc(r.v?.[2]||label)}">${esc(label)}</button>`;
    const columns=mode===1?[
      col('line','行号','85px',r=>link(r,'#'+r.line)),
      col('op','操作','105px',r=>esc(r.op)),
      col('time','进入 µs','minmax(140px,1fr)',r=>r.time),
      col('length','调用长度','minmax(140px,1fr)',r=>bytes(length(r.x))),
      col('result','返回值','minmax(150px,1fr)',r=>esc(r.x[6]))
    ]:[
      col('name','映射文件 / 标记','minmax(180px,1fr)',r=>{
        const open=expanded.has(r.id);
        const toggle=r.children?`<button class="om-toggle" aria-expanded="${open}" aria-label="${open?'收起':'展开'} ${esc(r.name)}">${open?'▾':'▸'}</button>`:
          '<span class="om-toggle" aria-hidden="true"></span>';
        const count=r.children?.length;
        const suffix=r.file?' ('+count+')':count?' ('+(count===r.count?count:count+'/'+r.count)+' 区间)':'';
        return `<span class="om-tree-label" style="padding-left:${r.depth*24}px">${toggle}${link(r,r.name+suffix)}</span>`;
      }),
      col('pss',filtered?'匹配 PSS':'PSS','105px',r=>`<span title="${bytes(r.pss)}">${omBytes(r.pss)}</span>`),
      col('address','地址区间','245px',r=>r.file?esc(r.file):esc(range('0x'+r.address.toString(16),r.end))),
      col('offset','VMA offset','115px',r=>r.file||r.offset==null?'—':esc(r.v[6])),
      col('perm','权限','68px',r=>r.file?'—':esc(r.perm||'—')),
      col('op','操作','112px',r=>r.children?'—':esc(r.op||r.reason||'—')),
      col('line','行号','76px',r=>r.children||r.line==null?'—':'#'+r.line)
    ];
    function select(row){
      info.parentElement.scrollTop=0;
      active=row?.id;
      if(row?.file){
        info.innerHTML=`<b>${esc(row.name)} · ${row.children.length} 个 VMA · PSS ${bytes(row.pss)}</b> · 设备 / inode ${esc(row.file)}<div>${esc(row.v[2])}</div>`;
        return;
      }
      if(row?.count!=null&&row.count!==1){
        info.innerHTML=describeVma(row.v)+(row.count?
          `<div>匹配 ${row.children.length} / ${row.count} 个计账区间 · 区间 PSS ${bytes(row.subtotal)} · 展开查看各区间</div>`:
          '<div>无关联计账区间</div>');
        return;
      }
      const x=row?.x;
      if(x==null){info.textContent='没有匹配的记录';return;}
      if(mode===0){
        const r=intervals[x],link=data?.links[x];
        info.innerHTML=`<b>${esc(r[11])} · 区间 PSS ${bytes(r[3])}</b> · ${esc(r[7])} · ${esc(r[8])} · ${esc(range(r[1],r[2]))}
          ${describeVma(link&&data.vmas[link[0]])}${link?[...new Set(link.slice(1,3).filter(i=>i!=null))].map(i=>formatEvent(byLine.get(i))).join(''):'调用长度 '+bytes(r[6])+' · 其他参数未采集'}`;
      }else{
        const links=related.get(x[0])||[];
        info.innerHTML=formatEvent(x)+
          (links.length?`<details><summary>关联计账区间 · ${links.length}</summary>${links.map(i=>{const r=intervals[i],l=data.links[i];return `<div>${esc(range(r[1],r[2]))} · ${bytes(r[3])} · 创建 #${l[1]??'—'} · 设权或创建 #${l[2]??'—'} · ${esc(fileName(data.vmas[l[0]]))}</div>`;}).join('')}</details>`:'无已核实的计账区间关联');
      }
    }
    function paint(scroll){
      const rows=[];
      function append(r){
        rows.push(r);
        if(r.children&&expanded.has(r.id))r.children.forEach(append);
      }
      roots.forEach(append);
      select(rows.find(r=>r.id===active)||rows[0]);
      const view=omWindow(table,columns,rows,{sort,scroll,selected:r=>r.id===active,
        step:24,tree:mode===0?r=>({key:r.id,name:r.name,open:expanded.has(r.id),kids:!!r.children}):null,
        onFocus:r=>{select(r);view.draw();},
        onSort:key=>{
          sorts[mode]={key,asc:sort.key===key?!sort.asc:key!=='pss'};
          active=null;draw();
        },
        onClick:r=>{
          if(r.children){
            expanded.has(r.id)?expanded.delete(r.id):expanded.add(r.id);
            active=r.id;paint(table.scrollTop);
          }else{select(r);view.draw();}
          table.focus({preventScroll:true});
        }});
      toggle.textContent=branches.every(r=>expanded.has(r.id))?'全部收起':'全部展开';
      toggle.onclick=()=>{
        const collapse=branches.every(r=>expanded.has(r.id));
        for(const r of branches)collapse?expanded.delete(r.id):expanded.add(r.id);
        active=null;paint(0);
      };
    }
    paint(0);
  }
  table.addEventListener("keydown",e=>{
    if(e.defaultPrevented||mode===0&&e.key.startsWith("Arrow"))return;
    const y=table.scrollTop,step=Math.max(34,table.clientHeight-68);
    const target={ArrowUp:y-34,ArrowDown:y+34,Home:0,End:table.scrollHeight,PageUp:y-step,PageDown:y+step}[e.key];
    if(typeof target==='number'){e.preventDefault();table.focus({preventScroll:true});table.scrollTop=target;}
  });
  const reset=()=>{active=null;delete table.focusKey;draw();};
  controls.forEach((b,i)=>b.onclick=()=>{mode=i;reset();});
  search.oninput=reset;
  q('[data-all]').onclick=()=>{selection=null;search.value='';reset();};
  return {select(value){selection=value;mode=0;active=null;search.value='';},async open(){
    if(!loading)info.textContent='正在读取检查点映射和系统调用…';
    if(!loading)loading=apiGet('/api/memgraph/vm-detail?id='+g.id).then(d=>{
      if(!d){controls.slice(1).forEach(b=>b.disabled=true);return;}
      if(d.id!==g.id||d.links.length!==intervals.length)throw Error('归档索引不匹配');
      data=d;
      for(const e of d.events)byLine.set(e[0],e);
      const add=(m,k,i)=>{if(!m.has(k))m.set(k,[]);m.get(k).push(i);};
      d.links.forEach(([v,m,p],i)=>{add(perVma,v,i);for(const line of new Set([m,p]))if(line!=null)add(related,line,i);});
    });
    try{await loading;draw();}catch(e){info.textContent=e.message;}
  }};
}
async function androidDetail(body,g){
  if(!g){body.textContent='未找到 Android 报告';return;}
  const related=STATE.android.items.filter(r=>r.id===g.id || (g.evidence_id && r.evidence_id===g.evidence_id &&
    r.run===g.run && r.start_ticks===g.start_ticks && r.checkpoint===g.checkpoint && r.pid===g.pid && r.upid===g.upid));
  const ending=androidSnapshot(g,'after',STATE.android.items);
  const beginning=androidSnapshot(g,'before',STATE.android.items);
  const vma=related.find(r=>r.basis==='smaps')||ending;
  const trees=related.filter(r=>r.basis!=='smaps');
  const pick=trees.includes(g)?g:trees.find(r=>r.basis==='requested')||trees[0];
  const params=new URLSearchParams({id:pick?.id});
  if(['system_pss_map','system_pss_state'].includes(pick?.basis))params.set('view','frames');
  const graph=pick?await apiGet('/api/memgraph/summary?'+params):null;
  const cold=g.timing?.mode==='cold';
  const stages={early:'启动早期',startup_10s:'约 10 秒',loaded:'Unity 加载结束',after:'采集后'};
  const points=cold?[beginning,androidSnapshot(g,'startup_10s',STATE.android.items),androidSnapshot(g,'loaded',STATE.android.items),ending]:[beginning,ending];
  const coverage=graph?.coverage;
  const groups=Object.entries(vma?.mapping_summary||{}).sort((a,b)=>b[1].pss_kb-a[1].pss_kb);

  const ledger=vma?.source==='android-tools.smaps'?await apiGet('/api/memgraph/meminfo?id='+vma.id):null;
  const kb=x=>Number.isFinite(x)?omBytes(x*1024):'—';
  const data=g.balance;
  const card=(k,v,sub)=>`<div class="kpi"><div class="lbl">${esc(k)}</div><div class="val">${esc(v)}</div>${sub?`<div class="sub" style="white-space:normal">${esc(sub)}</div>`: ""}</div>`;
  const audit=graph?.vm_audit;
  const sys=graph?.system_vm;
  const ki=value=>Number.isFinite(value)?omInt(value)+' KiB':'—';
  const linkKind=graph?.basis==='anon_pss_map'?'create':'state';
  const coverageRatio=sys?mslShare(sys.linked,Number.isFinite(sys.smaps)?sys.smaps*1024:null):null;
  body.innerHTML=`<h3>${esc([g.project||('PID '+g.pid),g.model,g.captured||'时间未知',g.checkpoint||stages[g.stage]].filter(Boolean).join(' · '))}</h3>
    ${sys?`<div class="native-metrics">${card('主进程 PSS · Memory Info',kb(sys.pss))}</div>
    <details class="panel"><summary>系统对账 · 进程 PSS 分类与 smaps 差额</summary>
    ${androidPssBreakdown(sys,ki)}
    <details><summary>口径说明</summary>
    <p>EGL mtrack ${ki(sys.egl)} · GL mtrack ${ki(sys.gl)}。分时差额不分摊至调用栈。</p>
    ${graph.mapping_classes?`<p>smaps 映射分类（含未关联区间） · ${Object.entries(graph.mapping_classes).sort((a,b)=>b[1]-a[1]).map(([k,n])=>esc(k)+' '+ki(n/1024)).join(' · ')}</p>`:''}
    ${sys.split ? `<p>未关联调用栈中的系统来源（KiB，按映射名称或设备文件归类） · ${Object.entries(sys.split.labels).map(([k,n])=>esc(k)+' '+omInt(n/1024)).join(' · ')}</p>` : ''}
    ${sys.split?.depth ? `<p>到达线程入口 ${ki(sys.split.depth.thread_entry/1024)}（其中全帧有符号 ${ki(sys.split.depth.thread_entry_named/1024)}） · 多帧未到入口 ${ki(sys.split.depth.partial/1024)} · 单帧 ${ki(sys.split.depth.one_site/1024)}。到达入口不保证每个内联函数都可见。</p>` : ''}
    ${sys.split?.leaf_bytes ? `<p>已关联栈中有 ${ki(sys.split.leaf_bytes/1024)} 仅恢复到一个调用点（单帧 LR）。偏移为映像文件偏移，上层函数未知。</p>` : ''}
    <p>主进程 PID ${esc(g.pid)} · 启动请求至开始记录约 ${omInt(sys.gap)} ms。两种归栈方式共用同一份 smaps。最后设权不代表首次触页。</p>
    <p>kgsl 映射 ${omBytes(sys.kgsl)}，关联栈 ${omBytes(sys.gpu_linked)}。Gfx dev 与 KGSL 可能重叠，不重复计入。GPU Memory ${omBytes(sys.driver)}，在窗口开始后约 ${omInt(sys.gpu_delay)} ms 读取，驱动计数与 PSS 不相加。</p>
    <p>驻留位核对 ${omBytes(sys['驻留位核对'])} · 整段保留 ${omBytes(sys['整段 PSS'])}。累计次数为树内计账区间数，非 API 调用次数。树内占比以当前模式已关联 PSS 为分母，系统调用事件见区间明细。</p></details></details>`:''}
    ${audit?`<div class="native-metrics">${card('主进程 PSS · Memory Info',kb(audit.pss))}${card('主进程 smaps PSS',kb(audit.smaps))}</div>
    <details class="panel"><summary>覆盖与对账 · 仅主进程 · 整 App 未核齐</summary>
    <p>PID ${esc(audit.pid)} · 启动请求至观察器开始约 ${esc(audit.gap_ms)} ms。初始继承映射、首个可交互时刻、包内其他进程与外部共享计费未核实。</p>
    <p>Graphics 包含 Gfx dev ${ki(audit.gfx)}、EGL mtrack ${ki(audit.egl)}、GL mtrack ${ki(audit.gl)}。smaps 的 kgsl 为 ${ki(audit.kgsl)}。不重复累加，缺少 GPU 资源与驱动分配的对应证据。</p>
    <p>Memory Info PSS 减去 smaps PSS、EGL、GL 和 SwapPss（${ki(audit.swap)}）后差额 ${ki(audit.residual)}。两次读取分时进行。</p>
    <p>按映射区间核对 · 单事件 ${ki(audit.links[linkKind+'_single'])} · 多事件 ${ki(audit.links[linkKind+'_merged'])} · 无记录 ${ki(audit.links[linkKind+'_unknown'])}。有事件仍可能缺栈。两棵树共用匿名 PSS，池内存活分配未采集。</p>
    <p>系统调用含失败尝试 · ${Object.entries(audit.operations).map(([k,n])=>esc(k)+' '+omInt(n)).join(' · ')}</p></details>`:''}
    ${ledger?`<p>${cold?'冷启动 · ':g.timing?.mode==='attached'?'运行中接入 · ':''}主进程 PID ${esc(g.pid)} · ${esc(vma.captured)} · PSS 按共享比例计入，RSS 包含共享页</p>
    <div class="native-metrics">${card('进程 PSS · Memory Info',kb(ledger.totals?.pss_kb))}${card('进程 RSS · Memory Info',kb(ledger.totals?.rss_kb))}</div>`:''}
    <div class="native-metrics">${vma?card(ledger?'smaps RSS':'RSS',omBytes(vma.rss))+card(ledger?'smaps PSS':'PSS',omBytes(vma.pss)):''}
    ${sys?card('smaps PSS 覆盖总量',kb(sys.smaps))+card('已关联调用栈',omBytes(sys.linked),'占 smaps PSS '+mslPercent(coverageRatio))+
      card('未关联调用栈',omBytes(sys.unknown),sys.split?'仅系统来源 '+omBytes(sys.split.system_only)+' · 未知 '+omBytes(sys.split.missing):null)
      :graph?card(androidName(graph.basis),omBytes(graph.bytes))+(graph.frame_counts===false?card('无栈估算',omBytes(graph.unattributed)):card(audit?'驻留 VMA 数':'记录数',omInt(graph.count))):''}</div>
    ${coverage?`<p class="alt-note">仅 libc.malloc 存活估算 · 栈帧均有符号 ${omBytes(coverage.symbolized)} · 含未符号化帧 ${omBytes(coverage.partial)} · 展栈错误路径 ${omBytes(coverage.unwind)} · 与进程 PSS 分开核算</p>`:''}
    <details class="panel native-budget"><summary>函数栈预算 · ${esc(graph?.tier||graph?.config_error||'未评估')}</summary>
    ${(graph?.budgets||[]).map(r=>`<div>${esc(r.label)} · ${esc(r.module)} / ${esc(r.selector)} · ${esc(r.status)} · ${(r.metric==='bytes'?omBytes:omInt)(r.observed)} / ${(r.metric==='bytes'?omBytes:omInt)(r.limit)} · ${r.hits} 条路径</div>`).join('')||'缺少匹配配置或可靠函数栈。'}</details>
    <section id="callPane" data-counts="${graph?.frame_counts===false?'off':'on'}" class="panel"><div class="chip-row">${trees.map(r=>`<button class="chip ${r===pick?'active':''}" data-tree="${esc(r.id)}">${esc(androidTreeMode(r.basis))}</button>`).join('')}
    ${graph?'<button class="chip" id="nativeReset">收起到首层</button>':'本检查点没有关联调用栈'}</div><div class="om-virtual" id="nativeTree"></div><div id="nativeSelected"></div></section>
    <section id="memPane" class="panel">${sys?'':`
      ${ending?`<p>采集后独立水位 · ${esc(ending.captured)} · 不按分配栈分摊</p>`:''}
      ${points.map((r,i)=>r?`<button class="chip" data-tree="${esc(r.id)}">打开${esc(stages[r.stage]||(i?'采集后':'采集前'))}检查点</button>`:'').join('')}
      ${groups.length?`<h3>smaps 来源 · 映射类别</h3>
      <p class="alt-note">按路径互斥分组，未取得创建栈。GPU 设备映射与 Graphics 可能重叠，不重复相加。</p>
      <table class="data"><thead><tr><th>映射类别</th><th>区间数</th><th>PSS</th><th>RSS</th></tr></thead><tbody>
      ${groups.map(([name,r])=>`<tr><td>${esc(name)}</td><td>${omInt(r.count)}</td><td>${kb(r.pss_kb)}</td><td>${kb(r.rss_kb)}</td></tr>`).join('')}</tbody></table>`:''}
      <h3>Memory Info</h3><div class="memoryInfo"></div><p>${esc(g.confidence)} · PID ${esc(g.pid)} · ${esc(g.source)}</p>
      ${g.timing?`<p>${cold?'冷启动 · 已核对 from_startup':g.timing.mode==='attached'?'运行后接入 · 采集结束时刻':'测试进程启动 · 检查点时刻'} · 主机请求 ${esc(g.timing.requested||'未知')} ·
      ${(cold||g.timing.mode==='attached')?'首份堆转储 '+esc(g.timing.first_dump_ns??'未知')+' ns · 首笔事件时间未知':'基线 '+esc(g.timing.baseline_ns??'未知')+' ns · 首笔记录 '+esc(g.timing.first_event_ns??'未知')+' ns'}</p>`:''}
      ${cold?`<p>预采集就绪 ${esc(g.timing.startup?.armed)} · 启动请求 ${esc(g.timing.startup?.launch_request)} · ${omInt(g.timing.startup?.packets?.length)} 份堆包 · 采样间隔 ${omBytes(g.timing.startup?.packets?.[0]?.interval)}</p>`:''}
      <p>原件 ${esc(g.evidence_id)}</p>
      ${Object.entries(g.sources||{}).map(([k,r])=>`<p>${esc(k)} · ${esc(r.evidence_id)}</p>`).join('')}
      ${g.basis==='sampled_live'?`Trace ${esc(g.trace_digest)} · 存活记录估算 ${omInt(g.estimate_count)}`:g.basis==='sampled_live_top'?`活分配估算 ${omBytes(g.profile_live)} · 未列入树 ${omBytes(g.profile_live-g.bytes)}`:''}
      ${data?androidBalance(data):''}
      <div id="vmaPane"></div>`}</section>`;
  bindAndroidPss(body.querySelector('.android-pss'));
  const info=body.querySelector('#memPane');
  const switchDirection=STATE.android.modeChange;
  delete STATE.android.modeChange;
  for(const b of body.querySelectorAll('[data-tree]'))b.onclick=()=>{
    if(b.dataset.tree===g.id)return;
    if(graph?.mapping_classes)STATE.android.modeChange={id:b.dataset.tree,value:body.querySelector('[aria-label="调用方向"]').value};
    switchModuleView('detail',b.dataset.tree,!b.closest('#callPane'));
  };
  if(graph?.mapping_classes){
    const drill=androidVmDetails(info,graph);
    const tree=body.querySelector('#callPane');
    const orientation=nativeTabs(body,info,tree,graph,()=>drill.open(),drill);
    if(switchDirection?.id===g.id)orientation.value=switchDirection.value;
    return nativeTree(tree,params,false,graph.bytes,undefined,orientation,graph.vm_intervals,drill,true);
  }
  if(g.ledger)androidLedger(info,g);
  const summary=info.querySelector('.memoryInfo');
  if(vma)androidMemoryInfo(summary,vma,ledger).catch(e=>summary.textContent=e.message);
  else summary.textContent='未采集独立 Memory Info 汇总';
  const orientation=nativeTabs(body,info,body.querySelector('#callPane'),graph,()=>{if(vma&&!info.querySelector('#vmaPane h4'))androidVmas(info.querySelector('#vmaPane'),vma);});
  if(graph)await nativeTree(body.querySelector('#callPane'),params,false,graph.bytes,undefined,orientation,graph.vm_intervals,null,true);
}
async function androidVmas(body,g){
  body.innerHTML='<h4>smaps · 逐映射</h4><div class="om-virtual vmaRows"></div><div class="vmaSelection"></div>';
  const rows=await apiGet('/api/memgraph/vmas?id='+g.id);
  let sort={key:'rss_kb',asc:false},active;
  function draw(){
    omSortRows(rows,sort,(r,k)=>r[k],(a,b)=>a.start.localeCompare(b.start));
    omWindow(body.querySelector('.vmaRows'),[
      {title:'映射路径',key:'path',fr:'minmax(270px,3fr)',cell:r=>`<button class="om-link" title="${esc(r.path)}">${esc(r.path||'[anonymous]')}</button>`},
      {title:'起址',key:'start',fr:'122px',cell:r=>esc(r.start)},
      {title:'文件偏移',key:'offset',fr:'100px',cell:r=>esc(r.offset)},
      ...['size','rss','pss'].map(k=>({title:k.toUpperCase(),key:k+'_kb',fr:'110px',cell:r=>r[k+'_kb']==null?'—':fmtBytes(r[k+'_kb']*1024)}))
    ],rows,{sort,selected:r=>active===r,onSort:k=>{sort={key:k,asc:sort.key===k?!sort.asc:false};draw();},onClick:r=>{
      active=r;body.querySelector('.vmaSelection').textContent=[r.path||'[anonymous]',r.start+'–'+r.end,r.permissions,r.baseline_match?'与基线身份相同 · 创建栈未知':'','offset '+r.offset,'start_ticks '+g.start_ticks].join(' · ');draw();
    }});
  }
  draw();
}

function androidLedger(body,g){
  const x=g.ledger,source=g.sources||{};
  const links=['events','smaps'].map(k=>{
    const l=source[k];
    return (k==='events'?'原始事件':'原始 smaps')+' · '+(!l?'未附':l.evidence_id.slice(0,12)+' · '+
      (l.status==='identity_only'?'仅身份一致，未核验区间':'未关联 '+l.missing_or_different.join(', ')));
  });
  const ledger=document.createElement('details');
  ledger.className='panel native-budget';
  ledger.innerHTML=`<summary>进程 RSS 对账 · 差额 ${omBytes(x.difference)} · ${x.complete===true?'工具归属已核实':'工具归属未完整核实'}</summary>
    <p>进程 ${omBytes(x.process_rss)} = malloc 驻留 ${omBytes(x.payload)} + 映射剩余 ${omBytes(x.mapping)} + 未归属 ${omBytes(x.unknown)}</p>
    <p>已核实工具独占 ${omBytes(x.collector)}　扣除后保留 ${omBytes(x.retained)}　原始请求 ${omBytes(x.requested)}　可用 ${omBytes(x.usable)}</p>
    <p>缺栈分组 ${omInt(g.missing_stack_groups)}　未采用的映射证据 ${omInt(g.omitted_credits)}　检查点 ${esc(g.checkpoint??'未知')}</p>
    <p>${links.map(esc).join('<br>')}</p><div></div>`;
  body.append(ledger);
  if(!g.corrections_count)return;
  ledger.ontoggle=async()=>{
    if(!ledger.open)return;
    ledger.ontoggle=null;
    const table=ledger.querySelector('div');
    try{
      const rows=await apiGet('/api/memgraph/corrections?id='+g.id);
      table.className='om-virtual om-self-virtual';
      omWindow(table,[{title:'VMA',fr:'minmax(180px,2fr)',cell:r=>esc(r.backing)+' · 0x'+r.start.toString(16)},
        ...[['before_rss','原 RSS'],['payload_rss','malloc'],['mapping_rss','映射'],['unknown_rss','未知'],['verified_tool_rss','工具独占'],['after_rss','扣除后'],['difference','差额']].map(([k,title])=>({title,fr:'110px',cell:r=>omBytes(r[k])}))
      ],rows,{sort:{key:null}});
    }catch(e){table.textContent=e.message;}
  };
}

function androidWatermarks(body,items,view){
  const groups=new Map();
  for(const g of items){
    if(g.basis!=='smaps'||!g.run||!Number.isFinite(nativeTime(g))||!Number.isFinite(g.rss)||!Number.isFinite(g.pss))continue;
    if(!groups.has(g.run))groups.set(g.run,[]);
    groups.get(g.run).push(g);
  }
  body.innerHTML='<p>仅比较同一设备、包名、PID 与进程启动标识的 smaps 观测。缺少机型或构建时不跨进程对齐。采样调用树与水位分开。</p>';
  if(!groups.size){body.append('没有可核实进程与时间的检查点。');return;}
  for(const entries of groups.values()){
    if(items.length!==2||STATE.android.view!=='compare')entries.sort((a,b)=>nativeTime(a)-nativeTime(b));
    const first=entries[0],last=entries.at(-1),section=document.createElement('section');
    section.className='panel';
    body.append(section);
    section.innerHTML=`<h3 class="panel-title">${esc(first.project)} · PID ${esc(first.pid)} · ${entries.length} 个检查点</h3>`;

    if(entries.length<2){section.append('缺少第二个检查点。');continue;}
    const options=entries.map((g,i)=>`<option value="${i}">${esc(g.captured)}</option>`).join('');
    section.insertAdjacentHTML('beforeend',`<div class="chip-row">A <select aria-label="检查点 A">${options}</select>B <select aria-label="检查点 B">${options}</select></div><div class="scroll-box"></div>`);
    const [a,b]=section.querySelectorAll('select');
    b.value=String(entries.length-1);
    const draw=()=>section.querySelector('.scroll-box').innerHTML=a.value===b.value?'请选择两个不同检查点':
      `<table class="data"><thead><tr><th>逐 VMA 求和</th><th>A</th><th>B</th><th>B−A</th></tr></thead><tbody>${['rss','pss'].map(k=>{
        const v=entries[a.value][k],w=entries[b.value][k];
        return `<tr><td>${k.toUpperCase()}</td><td>${omBytes(v)}</td><td>${omBytes(w)}</td><td>${fmtSignedBytes(w-v)}</td></tr>`;
      }).join('')}</tbody></table>`;
    a.onchange=b.onchange=draw;draw();
  }
}

function nativeTabs(body,info,tree,g,load,drill){
  const bar=document.createElement('div'),flame=document.createElement('section');
  bar.className='chip-row';flame.className='panel';
  bar.innerHTML='<button class="chip active">Call Tree</button><button class="chip">火焰图</button><button class="chip">内存明细</button>';
  const buttons=[...bar.children];
  const controls=document.createElement('span');controls.className='chip-row';
  const direction=g?mslDirection(controls,g):null;
  bar.append(controls);
  tree.before(bar);tree.after(flame,info);
  const change=active=>{
    [tree,flame,info].forEach((pane,i)=>{
      pane.hidden=i!==active;bar.children[i].classList.toggle('active',i===active);
    });
    controls.hidden=active===2;
    if(active===0)direction?.dispatchEvent(new Event('showtree'));
    if(active===1)direction?.dispatchEvent(new Event('showflame'));
    if(active===2)load?.();
    if(active===1&&!flame.childNodes.length){
      if(!g)flame.textContent='无关联调用栈，无法绘制火焰图';
      else nativeFlame(flame,g,direction).catch(e=>flame.textContent=e.message);
    }
  };
  if(drill)drill.show=()=>{change(2);bar.scrollIntoView({block:"nearest"});};
  buttons.forEach((b,i)=>b.onclick=()=>change(i));
  change(0);
  return direction;
}
function androidName(k){
  return ({system_pss_map:'系统 PSS · 创建栈',system_pss_state:'系统 PSS · 最后设权栈',anon_pss_map:'匿名 PSS · mmap 创建',anon_pss_prot:'匿名 PSS · 最后设权',gpu:'GPU 请求',anon:'匿名映射 Size',file:'文件映射 Size',requested:'malloc 请求',sampled_live:'采样活分配估算',sampled_live_top:'采样 Top',rss:'进程 RSS',usable:'可用大小'})[k]||k;
}
function androidBalance(x){
  return `<p>smaps 分解 · 独占映射 RSS ${omBytes(x.matched)} · 剩余未归属 ${omBytes(x.residual)} · 驱动驻留未测</p>
    <p>观测至事件 ${x.seq} · 读取耗时 ${((x.end-x.begin)/1e6).toFixed(2)} ms · 缺栈缺陷 ${x.missing.length} 条</p>
    ${x.missing.map(m=>`<p>#${m.seq} ${esc(m.op)} · ${esc(m.kind)} ${omBytes(m.bytes)} · 检查埋点与栈展开</p>`).join('')}
    <table class="data"><thead><tr><th>来源</th><th>请求或映射 Size</th><th>可归属 RSS</th><th>关联依据</th></tr></thead>
    <tbody>${x.links.map(l=>`<tr><td>${esc(androidName(l.kind))} ${esc(l.addr)}</td><td>${omBytes(l.bytes)}</td><td>${omBytes(l.rss)}</td><td>${esc(l.note)}</td></tr>`).join('')}
    <tr><td>GPU</td><td>${omBytes(x.sizes.gpu)}</td><td>—</td><td>仅逻辑申请量</td></tr></tbody></table>`;
}
function androidCapture(panel,imports){
  const url='/api/memgraph/capture/android/';
  panel.className='panel';
  panel.innerHTML='<div class="chip-row"><button class="chip">刷新设备</button><select aria-label="开发版设备"></select><select aria-label="采集方式"><option value="attach">运行中接入</option><option value="cold">冷启动 · 预采集</option></select><button class="btn" disabled>开始采集</button><button class="chip">导入 Android JSON</button><input type="file" accept=".json" hidden></div><p class="alt-note"></p>';
  const [find,start,upload]=panel.querySelectorAll('button'),select=panel.querySelector('select'),input=panel.querySelector('input'),msg=panel.querySelector('p');
  const mode=panel.querySelector('[aria-label="采集方式"]');
  const feedback=document.createElement("div");
  feedback.setAttribute("role","status");
  imports.append(upload,input,feedback);
  const stop=document.createElement('button');
  stop.className='chip';stop.textContent='取消采集';stop.hidden=true;start.after(stop);
  const consent=document.createElement('label');
  consent.innerHTML='<input type="checkbox"> 确认停止并冷启动所选开发包，当前操作将中断';
  consent.hidden=true;msg.before(consent);
  const fields=document.createElement("div");
  fields.className="chip-row";
  fields.innerHTML='<label>时长（秒）<input type="number" required max="120"></label><label>采样间隔（字节）<input type="number" required max="1048576"></label>';
  const [seconds,interval]=fields.querySelectorAll("input");
  msg.before(fields);
  mode.onchange=()=>{
    const cold=mode.value==="cold";
    seconds.min=cold?25:5;
    seconds.value=cold?25:10;
    interval.value=interval.min=cold?65536:4096;
  };
  const ok=consent.querySelector('input');
  let targets=[],busy=false,timer,jobId,inventory={};
  function lock(running){
    busy=running;
    stop.hidden=!running||!jobId;
    seconds.disabled=interval.disabled=running;
    find.disabled=select.disabled=mode.disabled=ok.disabled=upload.disabled=running;
    start.disabled=running||!targets[select.value]||(!consent.hidden&&!ok.checked);
  }
  select.onchange=()=>{
    const t=targets[select.value];
    consent.hidden=!t?.system;ok.checked=false;
    fields.hidden=!t?.package||!!t.system;
    mode.hidden=!t?.package;
    mode.innerHTML=t?.system?'<option value="system">冷启动 · 系统映射与 PSS · +42s</option>':
      '<option value="attach">运行中接入</option><option value="cold">冷启动 · 预采集</option>';
    mode.onchange();
    lock(busy);
  };
  ok.onchange=()=>lock(busy);
  async function poll(job,follow=true){
    if(!panel.isConnected)return;
    clearTimeout(timer);
    if(jobId&&jobId!==job.job)return;
    jobId=job.running?job.job:null;
    lock(!!job.running);
    stop.disabled=!!job.cancel;
    if(job.running||follow)msg.textContent=job.message;
    if(job.running){
      timer=setTimeout(()=>apiGet(url+'status?job='+encodeURIComponent(jobId)).then(j=>poll(j)).catch(fail),1200);
    }else if(follow&&job.id){
      await nativeRefresh();
      if(panel.isConnected&&STATE.module==='android'){
        STATE.android.captureList=null;
        switchModuleView('detail',job.id);
      }
    }
  }
  function fail(e){jobId=null;lock(false);msg.textContent=e.message;}
  stop.onclick=async()=>{
    const id=jobId;
    if(!id)return;
    stop.disabled=true;
    try{await apiPost(url+'cancel',{job:id});if(jobId===id)msg.textContent='正在取消…';}
    catch(e){if(jobId===id){stop.disabled=false;msg.textContent=e.message;}}
  };
  find.onclick=async()=>{
    targets=[];select.replaceChildren();select.onchange();lock(true);msg.textContent='读取授权目标…';
    try{
      inventory=await apiGet(url+'targets');
      targets=inventory.targets.filter(t=>t.system?inventory.system_ready:(!t.package||inventory.perfetto));
      select.innerHTML='<option value="">选择设备和应用</option>'+targets.map((t,i)=>`<option value="${i}">${esc(t.serial)} · ${esc(t.package||'UP Allocation Probe')} · ${esc(t.build.slice(0,12))}${t.system?' · 系统映射':t.package?' · Perfetto':''}</option>`).join('');
      select.onchange();
      msg.textContent=targets.length?'仅限授权开发版':(!inventory.devices?'ADB 未检测到在线设备。':'没有匹配的授权设备。')+(!inventory.configured?' 未配置 android-devices.json。':'');
      if(inventory.warnings?.length)msg.textContent+=' · '+inventory.warnings.join(' · ');
      lock(false);
    }catch(e){fail(e);}
  };
  async function submit(action,body){
    lock(true);
    const status=action==="import"?feedback:msg;
    status.textContent=action==='start'?'运行测试并读取检查点…':'正在解析并对账…';
    try{
      const res=await fetch(url+action+(action==='import'?'?'+importMetadata(body,"stack-import"):''),{method:'POST',headers:{'Content-Type':'application/json'},body});
      const data=await responseJson(res);if(!res.ok||data.error)throw Error(data.error||'导入失败');
      await nativeRefresh();
      const imported=new Set(data.ids||[]);
      const fresh=STATE.android.items.filter(g=>imported.has(g.id));
      const g=fresh.find(g=>g.checkpoint==='touched'&&g.basis==='requested')||fresh.find(g=>g.basis==='sampled_live')||fresh[0];
      if(panel.isConnected&&STATE.module==="android"&&g){STATE.android.captureList=null;switchModuleView('detail',g.id);}
      else status.textContent='已入库 · 未新增记录';
    }catch(e){status.textContent=e.message;}
    finally{lock(false);input.value='';}
  }
  upload.onclick=()=>input.click();
  input.onchange=()=>{if(input.files[0])submit('import',input.files[0]);};
  start.onclick=()=>{
    if(busy||!targets[select.value])return;
    const target=targets[select.value],cold=mode.value==='cold'&&!!target.package;
    if(target?.system){
      if(!ok.checked||busy)return;
      const {serial,package:pkg,build}=target;
      ok.checked=false;lock(true);
      apiPost(url+'system',{target:{serial,package:pkg,build},confirm:true,cold:true}).then(j=>poll(j)).catch(fail);
      return;
    }
    if(!fields.hidden&&(!seconds.reportValidity()||!interval.reportValidity()))return;
    const params=fields.hidden?{}:{seconds:seconds.valueAsNumber,interval:interval.valueAsNumber};
    const prompt=cold?'预先开启 '+params.seconds+' 秒 Perfetto 并启动 '+target.package+'？若进程仍在运行将取消。':
      target.package?'采集运行中开发版的 '+params.seconds+' 秒 heapprofd 和前后水位？不会重启 App。':'启动独立 UP Allocation Probe 测试进程并采集内存检查点？';
    if(confirm(prompt))submit('start',JSON.stringify({confirm:true,target,cold,...params}));
  };
  window.__windowCleanups.push(()=>clearTimeout(timer));
  find.onclick();
}
function androidSeries(body,items,view){
  const groups=new Map();
  const system=g=>g.observation==='cold_vm'&&g.system_vm&&g.checkpoint&&['system_pss_map','system_pss_state'].includes(g.basis);
  const scope=g=>system(g)?'cold:'+g.checkpoint:g.run;
  for(const g of items){
    if(!g.run||(view!=="compare"&&!Number.isFinite(nativeTime(g)))||g.basis==='smaps'||!nativeCompatible(g,g))continue;
    const key=JSON.stringify([scope(g),...nativeBasis.map(k=>g[k])]);
    if(!groups.has(key))groups.set(key,[]);
    groups.get(key).push(system(g)?{...g,bytes:g.system_vm.linked}:g);
  }
  if(view==='compare'&&items.length===2&&(scope(items[0])!==scope(items[1])||!nativeCompatible(...items))){
    body.textContent='需要同一进程的同口径检查点，或同构建、同机型、同时点的两次系统冷启动。';return;
  }
  if(items.some(g=>g.basis==='smaps'))androidWatermarks(body,items,view);
  if(view==='compare'&&items.length===2&&items.every(g=>g.balance&&g.basis==='smaps')){
    for(const k of ['requested','anon','file','gpu']){
      const pair=items.map(g=>STATE.android.items.find(r=>r.evidence_id===g.evidence_id&&r.checkpoint===g.checkpoint&&r.basis===k));
      if(pair.every(Boolean))groups.set(k,pair);
    }
  }
  for(const entries of groups.values()){
    if(items.length!==2)entries.sort((a,b)=>nativeTime(a)-nativeTime(b));
    const g=entries[0],section=document.createElement('section');
    section.className='panel';body.append(section);
    section.innerHTML=`<h3>${esc(g.project)} · ${esc(androidName(g.basis))} · PID ${entries.map(r=>esc(r.pid)).join(" / ")}${system(g)?" · 已关联栈 PSS":""}</h3>`;
    if(entries.length<2){section.append('缺少同口径检查点');continue;}

    const opts=entries.map((r,i)=>`<option value="${i}">PID ${esc(r.pid)} · ${esc(r.checkpoint)} · ${esc(r.captured)}</option>`).join('');
    section.insertAdjacentHTML('beforeend',`<div class="chip-row">A<select>${opts}</select>B<select>${opts}</select></div><div class="pairTree"></div>`);
    const [a,b]=section.querySelectorAll('select');b.value=String(entries.length-1);
    const draw=()=>{
      const l=entries[a.value],r=entries[b.value],host=document.createElement('div');
      section.querySelector('.pairTree').replaceChildren(host);
      if(l===r){host.textContent='请选择两个不同检查点';return;}
      host.innerHTML=`<p>A ${omBytes(l.bytes)}　B ${omBytes(r.bytes)}　B−A ${fmtSignedBytes(r.bytes-l.bytes)} <button class="chip" id="nativeReset">收起到首层</button></p><div class="om-virtual" id="nativeTree"></div><div id="nativeSelected"></div>`;
      if(l.frame_counts===false)host.dataset.counts='off';
      nativeTree(host,new URLSearchParams({id:l.id,b:r.id,...(system(l)?{view:"frames"}:{})}),true,l.bytes,r.bytes).catch(e=>host.textContent=e.message);
    };
    a.onchange=b.onchange=draw;draw();
  }
  if(!body.children.length)body.textContent='缺少同一进程的可比检查点。';
}
async function androidMemoryInfo(host,g,ledger){
  const info=ledger||await apiGet('/api/memgraph/meminfo?id='+g.id);
  if(info?.stats&&Object.keys(info.stats).length){
    host.innerHTML='<table class="data"><thead><tr><th>Debug.MemoryInfo</th><th>KiB</th></tr></thead><tbody>'+
      Object.entries(info.stats).map(([k,v])=>`<tr><td>${esc(k)}</td><td>${esc(v)}</td></tr>`).join('')+'</tbody></table>';
    return;
  }
  const rows=[...(info?.categories||[]),info?.totals].filter(Boolean);
  if(!rows.length){host.textContent='未采集独立 Memory Info 汇总';return;}
  const cols=['rss_kb','pss_kb','private_dirty_kb','private_clean_kb','swap_pss_kb'];
  host.innerHTML=`<div class="scroll-box" style="max-height:240px"><table class="data"><thead><tr><th>分类</th><th>RSS</th><th>PSS</th><th>Private Dirty</th><th>Private Clean</th><th>Swap PSS</th></tr></thead><tbody>${rows.map(r=>`<tr><td>${esc(r.category)}</td>${cols.map(k=>`<td>${Number.isFinite(r[k])?omBytes(r[k]*1024):'—'}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`;
}

async function nativeFlame(host,g,direction){
  const missing=g.platform==='iOS'?'未纳入树的无栈 malloc '+omBytes(g.no_stack_malloc_bytes)+' · VM '+omBytes(g.no_stack_vm_bytes):
    (g.basis?.startsWith('anon_pss_')||g.basis?.startsWith('system_pss_'))?g.confidence:g.balance?'缺栈缺陷 '+g.balance.missing.length+' 条':g.basis==='sampled_live'?'无栈估算 '+omBytes(g.unattributed):'缺栈覆盖未知';
  host.classList.add('msl-flame');
  host.innerHTML=`<div class="chip-row">
    <strong></strong><span class="alt-note">${esc(missing)}</span></div>
    <div class="msl-chart"><canvas></canvas></div>
    <div class="msl-readout"><span></span><span></span><b></b></div>
    <div class="alt-note">点击帧聚焦，点击上方灰色祖先帧返回。祖先与焦点等宽，详情显示实际字节。小于 1 px 的帧保留空间。</div>`;
  if(!g.bytes){host.textContent='此检查点没有可绘制的栈字节 · '+missing;return;}
  const canvas=host.querySelector('canvas');
  const [nameEl,moduleEl,amount]=host.querySelector('.msl-readout').children;
  const describe=r=>{
    nameEl.textContent=nameEl.title=r?.[5]||'悬停查看函数';
    moduleEl.textContent=moduleEl.title=r?.[6]||'';
    amount.textContent=r?'Total '+omBytes(r[3])+' · Self '+omBytes(r[4]):'';
  };
  const viewport=canvas.parentElement;
  let token=0,chart=null,animation=0,paintedWidth=0,disposed=false;
  const schedule=()=>{
    if(disposed||animation)return;
    animation=requestAnimationFrame(()=>{
      animation=0;
      const width=viewport.clientWidth;
      if(!width){paintedWidth=0;return;}
      if(chart&&width!==paintedWidth){
        paint(chart.data,chart.path,width);
        paintedWidth=width;
      }
    });
  };
  const observer=new ResizeObserver(schedule);
  observer.observe(viewport);
  window.__windowCleanups.push(()=>{
    disposed=true;token++;observer.disconnect();cancelAnimationFrame(animation);
    canvas.onmousemove=canvas.onmouseleave=canvas.onclick=null;
    chart=null;
  });
  async function render(path=[]){
    const id=++token;
    const params=new URLSearchParams({id:g.id,width:4096});
    if(g.mapping_classes)params.set('view','frames');
    const mode=direction.value;
    if(mode!==g.source_direction)params.set('reverse',path.join('.')||'.');
    else params.set('focus',path.at(-1)||0);
    const data=await apiGet('/api/memgraph/flame?'+params);
    if(id!==token||disposed||mode!==direction.value)return;
    chart={data,path,mode};paintedWidth=0;
    viewport.scrollTop=0;
    schedule();
  }
  function paint(data,path,w){
    describe(null);
    const h=22,depth=data.frames.reduce((x,r)=>Math.max(x,r[2]),0),height=h*(depth+1);
    const scale=Math.min(2,window.devicePixelRatio||1,16000/height);
    canvas.width=w*scale;canvas.height=height*scale;
    canvas.style.width='100%';canvas.style.height=height+'px';
    const ctx=canvas.getContext('2d');
    ctx.scale(scale,scale);ctx.font='12px system-ui';ctx.textBaseline='middle';
    const levels=[];
    for(const row of data.frames){
      const [i,start,d,size,self,name,module]=row,x=start*w/data.total,len=row[7]?w:size*w/data.total,y=d*h;
      if(len<1)continue;
      (levels[d]??=[]).push(row);
      const hash=[...(module||name)].reduce((a,c)=>(a*31+c.charCodeAt(0))>>>0,0);
      ctx.fillStyle=row[7]?'#66768c':d===path.length?'#9dc8ec':`hsl(${16+hash%39} 78% ${58+(d*7+hash)%19}%)`;
      ctx.fillRect(x,y,Math.max(.5,len-.65),h-1);
      if(len>34){
        ctx.save();ctx.beginPath();ctx.rect(x,y,len-2,h);ctx.clip();ctx.fillStyle=row[7]?'#ffffff':'#20212a';
        ctx.fillText(name+'  '+omBytes(size),x+5,y+h/2);ctx.restore();
      }
    }
    host.querySelector('strong').textContent=omBytes(data.total)+' / '+omBytes(g.bytes);
    const at=(depth,pos)=>levels[depth]?.find(r=>r[7]||(r[1]<=pos&&pos<r[1]+r[3]));
    const position=e=>e.offsetX*data.total/canvas.clientWidth;
    const hit=e=>at(Math.floor(e.offsetY/h),position(e));
    canvas.onmousemove=e=>describe(hit(e));
    canvas.onmouseleave=()=>describe(null);
    canvas.onclick=e=>{
      const r=hit(e);
      if(!r||r[2]===path.length)return;
      const next=[];
      for(let level=1;level<=r[2];level++){
        const parent=at(level,position(e));
        if(!parent)return;
        next.push(parent[0]);
      }
      refresh(next);
    };

  }
  const refresh=path=>render(path).catch(e=>nameEl.textContent=e.message);
  direction.addEventListener('change',()=>{if(!host.hidden)refresh([]);});
  direction.addEventListener('showflame',()=>{if(chart?.mode!==direction.value)refresh([]);});
  await render();
}
