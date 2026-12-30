// Portable ALT v1 replay. Keys stay strings: engine IDs can exceed 2^53.
function altReplay(raw){
  const base=raw.baseline||{}, events=raw.events||[], start=base.as_of_time_ms??0;
  const assets=new Map(),owners=new Map(),requests=new Map(),ops=new Map(),edges=new Map();
  const allocs=new Map(),names=new Map(),markers=[],samples=[],records=[],points=[];
  const values=o=>Object.values(o||{});
  const sites=new Map((raw.dictionary?.callsites||[]).map(s=>[s.site_id,s]));
  let total=0,gap=!!base.graph_tainted_by_gap,estimate=false,missing=false;
  const coverage=new Set();
  function asset(p,seq,time){
    const cause=p.first_load_cause,request=requests.get(p.root_request_id??cause?.root_request_id);
    const owner=owners.get(request?.owner_id??cause?.root_owner_id);
    const key='Asset:'+p.runtime_id;
    const item={...p,key,seq,time,owner:owner?.name??cause?.root_owner_name,request,
      operation:ops.get(p.trigger_op_id??cause?.trigger_op_id),site:sites.get(p.site_id??cause?.site_id),
      // Only an explicit complete load-time stack, in root-to-leaf order, qualifies.
      frames:Array.isArray(p.load_stack)&&p.load_stack.every(f=>typeof f==='string'&&f.trim())?p.load_stack:[]};
    names.set(key,p.name||p.asset_type||key);
    assets.set(p.runtime_id,item);
    return item;
  }
  function classify(o){
    if(!o)return 'unknown';
    if(/^(ManagedHeap|NativeBuffer|ThreadStack|RuntimeBuffer)$/.test(o.asset_type))return 'other';
    if(o.asset_key||o.bundle_id!=null||/^(Texture2D|Mesh|Material|AudioClip|Sprite|Shader|AnimationClip|TMP_FontAsset)$/.test(o.asset_type))return 'resource';
    return 'unknown';
  }
  function addAllocation(p,seq){
    if(!Number.isSafeInteger(p.bytes)||p.bytes<0){missing=true;return;}
    estimate||=/estimate/i.test(p.domain);
    const a={...p,seq,items:new Set(),types:new Set(),category:'unknown'};
    allocs.set(p.allocation_id,a);total+=p.bytes;
    return a;
  }
  function bind(a,o){
    if(!a)return;
    a.items.add(o);a.types.add(classify(o));
    a.category=a.types.size===1?[...a.types][0]:'unknown';

  }
  function addEdge(p){
    if(!['Reference','Lease','Retention'].includes(p.semantic))return;
    if(p.state&&!['Active','Pending'].includes(p.state))return;
    if(p.slot)for(const [id,prior] of edges){
      if(prior.slot===p.slot&&prior.source_kind===p.source_kind&&prior.source_id===p.source_id)edges.delete(id);
    }
    edges.set(p.edge_id,{...p,from:p.source_kind+':'+p.source_id,to:p.target_kind+':'+p.target_id});
  }
  function path(o){
    if(!o||gap)return [];
    return altRepresentative(o.key,edges,names);
  }
  function change(e,o,action,bytes,a){
    const row={seq:e.seq,time:e.monotonic_ms,o,action,bytes,a,type:o?.asset_type||'归属未确定',
      name:o?.name||a?.label||'—',chain:path(o),gap};
    records.push(row);
    return row;
  }
  for(const o of values(base.owners)){owners.set(o.owner_id,o);names.set((o.is_unknown_root?'UnknownRoot:':'Owner:')+o.owner_id,o.name);}
  for(const b of values(base.bundles))names.set('Bundle:'+b.bundle_id,b.bundle_name);
  for(const r of values(base.requests))requests.set(r.request_id,r);
  for(const op of values(base.operations))ops.set(op.op_id,op);
  for(const p of values(base.objects))if(p.destroyed_seq==null)asset(p,p.born_seq,p.born_time_ms);
  for(const a of values(base.allocations))if(a.freed_seq==null)addAllocation(a,a.created_seq);
  for(const p of values(base.edges))if(p.valid_to_seq==null){
    if(p.semantic==='MemoryBinding')bind(allocs.get(p.target_id),assets.get(p.source_id));
    else addEdge(p);
  }
  for(const f of values(base.footprint_samples))if(f.time_ms===start)samples.push({time:start,value:f.process_footprint_bytes});
  const initial=[...allocs.values()];
  points.push({time:start,total,seq:base.as_of_seq||0,gap});
  let prev=start;
  function destroy(e,o,time){
    if(!o)return;
    o.destroyed=time;o.endSeq=e.seq;change(e,o,'销毁',null);assets.delete(o.runtime_id);
    for(const [id,edge] of edges)if(edge.from===o.key||edge.to===o.key)edges.delete(id);
  }
  for(const e of events){
    const p=e.payload,time=e.monotonic_ms;
    if(!Number.isFinite(time)||time<prev)throw Error('缺少可靠的单调时间，无法按经过时间绘图');
    prev=time;
    const o=assets.get(p.runtime_id);
    switch(p.kind){
      case 'marker':markers.push({time,label:p.label,seq:e.seq});break;
      case 'footprint_sample':if(Number.isFinite(p.process_footprint_bytes))samples.push({time,value:p.process_footprint_bytes,seq:e.seq});break;
      case 'owner_opened':owners.set(p.owner_id,p);names.set('Owner:'+p.owner_id,p.name);break;
      case 'bundle_opened':names.set('Bundle:'+p.bundle_id,p.bundle_name);break;
      case 'request_begin':requests.set(p.request_id,p);break;
      case 'operation_begin':ops.set(p.op_id,p);break;
      case 'object_born':{
        const item=asset(p,e.seq,time);
        change(e,item,'加载',null);break;
      }
      case 'object_destroyed':destroy(e,o,time);break;
      case 'bundle_closed':
        if(p.unload_all_loaded_objects)for(const item of assets.values())if(item.bundle_id===p.bundle_id)destroy(e,item,time);
        break;
      case 'ambiguous_release':
        for(const id of p.candidate_edge_ids||[])edges.delete(id);
        break;
      case 'edge_added':addEdge(p);break;
      case 'edge_removed':edges.delete(p.edge_id);break;
      case 'edge_transferred':{
        const old=edges.get(p.old_edge_id);edges.delete(p.old_edge_id);
        if(old)addEdge({...old,edge_id:p.new_edge_id,source_kind:p.new_source_kind,source_id:p.new_source_id});
        break;
      }
      case 'allocation_attached':{
        const old=allocs.get(p.allocation_id),a=old||addAllocation(p,e.seq);
        bind(a,o);
        if(a)change(e,o,old?'共享绑定':'分配',old?0:a.bytes,a);
        break;
      }
      case 'allocation_detached':break; // Only allocation_freed changes physical stock.
      case 'allocation_freed':{
        const a=allocs.get(p.allocation_id);
        if(!a){missing=true;break;}
        total-=a.bytes;allocs.delete(p.allocation_id);
        // Do not assign shared physical bytes to one arbitrary runtime instance.
        const target=a.items.size===1?[...a.items][0]:null;
        const row=change(e,target,'释放',-a.bytes,a);
        if(target?.endSeq!=null)row.chain=[];
        break;
      }
      case 'trace_gap':gap=true;break;
    }
    points.push({time,total,seq:e.seq,gap});
  }
  // Historical allocation classification uses all confirmed bindings for that allocation.
  for(const a of [...initial,...records.filter(r=>r.a).map(r=>r.a)])coverage.add(a.category);
  const end=prev;
  function range(lo,hi){
    const before={resource:0,other:0,unknown:0},after={...before};
    for(const a of initial){before[a.category]+=a.bytes;after[a.category]+=a.bytes;}
    const selected=[];
    for(const r of records){
      if(r.time>hi)break;
      if(r.time>=lo)selected.push(r);
      if(r.a&&r.bytes!=null){
        if(r.time<lo)before[r.a.category]+=r.bytes;
        after[r.a.category]+=r.bytes;
      }
    }
    const atEnd=points.findLast(p=>p.time<=hi);
    const invalid=missing||atEnd?.gap||!coverage.size;
    const metric=k=>invalid||!coverage.has(k)?[null,null]:[before[k],after[k]];
    const fp=(t,last)=>samples[last?'findLast':'find'](p=>p.time===t)?.value??null;
    const sum=x=>x.resource+x.other+x.unknown;
    return {selected,seq:atEnd?.seq,fp:[fp(lo,false),fp(hi,true)],all:invalid?[null,null]:[sum(before),sum(after)],
      resource:metric('resource'),other:metric('other'),unknown:metric('unknown')};
  }
  return {start,end,points,samples,markers,records,range,estimate,gap,missing};
}

// Condense the observed incoming graph iteratively, then choose one longest
// predecessor chain. Cycles are displayed as components, never as fabricated edges.
function altRepresentative(target,edges,names){
  const incoming=new Map(),out=new Map();
  for(const {from,to} of edges.values()){
    if(!incoming.has(to))incoming.set(to,[]);
    if(!out.has(from))out.set(from,[]);
    incoming.get(to).push(from);out.get(from).push(to);
  }
  if(!incoming.has(target))return [];
  const seen=new Set(),order=[],stack=[[target,false]];
  while(stack.length){
    const [v,done]=stack.pop();
    if(done){order.push(v);continue;}
    if(seen.has(v))continue;
    seen.add(v);stack.push([v,true]);
    for(const w of incoming.get(v)||[])stack.push([w,false]);
  }
  const component=new Map(),groups=[];
  for(const root of order.reverse()){
    if(component.has(root))continue;
    const nodes=[],todo=[root],id=groups.length;
    while(todo.length){
      const v=todo.pop();
      if(!seen.has(v)||component.has(v))continue;
      component.set(v,id);nodes.push(v);todo.push(...(out.get(v)||[]));
    }
    groups.push(nodes.sort());
  }
  const best=[],depth=[];
  for(let i=groups.length-1;i>=0;i--){
    depth[i]=1;
    for(const v of groups[i])for(const p of incoming.get(v)||[]){
      const j=component.get(p);
      if(j===i)continue;
      if(depth[j]+1>depth[i]||(depth[j]+1===depth[i]&&groups[j][0]<groups[best[i]][0])){
        best[i]=j;depth[i]=depth[j]+1;
      }
    }
  }
  const path=[];
  for(let i=component.get(target);i!=null;i=best[i]){
    const group=groups[i];
    if(group.length===1&&group[0]===target)continue;
    const label=group.map(k=>names.has(k)?names.get(k)+' ['+k+']':k).join(' / ');
    path.push(group.length>1?'环 · '+label:label);
  }
  return path.reverse();
}

function altCancel(rows){
  const byLife=new Map();
  for(const r of rows)if(r.o){
    if(!byLife.has(r.o))byLife.set(r.o,[]);
    byLife.get(r.o).push(r);
  }
  const removed=new Set(),net=[];
  for(const group of byLife.values()){
    const load=group.find(r=>r.action==='加载'),destroy=group.find(r=>r.action==='销毁');
    if(!load||!destroy||destroy.seq<=load.seq||group.some(r=>r.gap))continue;
    const changes=group.filter(r=>r.bytes!=null);
    if(!changes.length)continue;
    const bytes=changes.reduce((v,r)=>v+r.bytes,0);
    group.forEach(r=>removed.add(r));
    if(bytes)net.push({...destroy,action:'净变动',bytes,events:group});
  }
  return rows.filter(r=>!removed.has(r)).concat(net);
}

function altArchive(app,sessions){
  const records=sessions.map(g=>({artifact_id:g.session_id,original_filename:g.original_filename||g.session_id,
    project:g.project,scene:g.scene_label,platform:g.platform,app_version:g.build_id,blob_available:true,
    captured_at_utc:g.captured_at_utc,g}));
  renderCaptureList(app,{
    module:"alt",detail:"overview",title:t("Asset Lifetime 采集记录","Asset Lifetime captures"),
    nav:captureListState(STATE.alt),records,timeLabel:t("采集时间","Capture time"),
    search:t("项目、场景、版本或会话","Project, scene, version or session"),
    extra:{label:t("状态","Status"),values:[...new Set(sessions.map(g=>g.status))]},
    accept:({g},status)=>!status||g.status===status,
    headers:[t("事件","Events"),t("状态","Status")],
    cells:({g})=>`<td>${omInt(g.total_events)}</td><td>${esc(g.status)}</td>`
  });
  if(!sessions.length){
    const demo=document.createElement("button");demo.className="chip";demo.textContent="生成示范会话";demo.onclick=seedAltDemoSession;app.append(demo);
  }
}

function altPeaks(model){
  const peak=(rows,key)=>rows.reduce((max,r)=>Number.isFinite(r[key])?Math.max(max??0,r[key]):max,null);
  const valid=model.range(model.start,model.end).all[1]!=null&&!model.gap&&!model.missing;
  return {fp:peak(model.samples,"value"),live:valid?peak(model.points,"total"):null};
}

async function altTrend(host,sessions){
  host.textContent="读取追踪记录…";
  const rows=[],missing=[];
  for(const session of sessions){
    if(!host.isConnected)return;
    const id=session.session_id,time=Date.parse(session.captured_at_utc||"");
    const row={id,time,filename:session.original_filename||session.filename,created:session.created_at_utc,context:id,project:session.project,platform:session.platform,scene:session.scene_label,metrics:[]};
    try{
      const model=altReplay(await apiGet('/api/lifetime/export?kind=alt&id='+encodeURIComponent(id)));
      const {fp,live}=altPeaks(model);
      row.metrics=[{source:"Footprint 采样峰值",value:fp},{source:model.estimate?"追踪分配峰值（含估算）":"追踪分配峰值",value:live}];
      rows.push(row);
    }catch{missing.push(id);}
  }
  if(!host.isConnected)return;
  host.innerHTML=`${missing.length?"无法读取 · "+esc(missing.join("、")):""}
    <div class="trend-grid" data-plots></div><div class="scroll-box" data-session-table></div>`;
  const plots=host.querySelector("[data-plots]");
  if(rows.length){
    rows.sort(trendByTime);
    const sources=new Set(rows.flatMap(r=>r.metrics.map(m=>m.source)));
    for(const source of sources){
      plots.insertAdjacentHTML("beforeend",archiveTrendPlot(rows,source));
    }
    mountTrendOrder(plots,"alt");
    host.querySelector("[data-session-table]").insertAdjacentHTML("beforeend",`<table class="data"><thead><tr><th>文件名</th><th>采集时间</th>${[...sources].map(k=>`<th>${esc(k)}</th>`).join("")}</tr></thead><tbody>${rows.map(r=>`<tr><td><button class="chip" data-artifact="${esc(r.id)}">${esc(r.filename||r.id)}</button></td><td>${esc(cpuDateLabel(r))}</td>${[...sources].map(k=>{const v=r.metrics.find(m=>m.source===k)?.value;return `<td>${v==null?"—":fmtBytes(v)}</td>`}).join("")}</tr>`).join("")}</tbody></table>`);
  }
  if(!rows.length)plots.textContent="没有可用记录";
  for(const el of host.querySelectorAll("[data-artifact]")){
    el.onclick=()=>{STATE.alt.seq=null;switchModuleView("overview",el.dataset.artifact);};
    if(el.tagName!=="BUTTON")el.onkeydown=e=>{if(["Enter"," "].includes(e.key)){e.preventDefault();el.onclick();}};
  }
}

function altLoads(rows){
  const loads=new Map();
  for(const r of rows){
    if(r.action==='加载')loads.set(r.o,{...r,allocations:[]});
    const load=loads.get(r.o);
    if(load&&r.action==='分配'){
      load.allocations.push(r.a);
      load.bytes=(load.bytes??0)+r.bytes;
    }
  }
  return [...loads.values()];
}

function altGroup(rows,mode){
  const root={children:new Map()};
  for(const r of rows){
    const path=mode==='events'?[r.type]:mode==='stack'?(r.o?.frames.length?r.o.frames:['未采集完整加载栈']):
      r.chain.length?r.chain:['无可证实引用链',r.type];
    let p=root;
    for(const label of path){
      if(!p.children.has(label))p.children.set(label,{name:label,children:new Map(),rows:[],bytes:null,seq:r.seq,time:r.time,count:0});
      p=p.children.get(label);p.count++;
      if(r.bytes!=null)p.bytes=(p.bytes??0)+r.bytes;
    }
    p.rows.push(r);
  }
  return root;
}

async function altDetail(host,session){
  const id=encodeURIComponent(session.session_id);
  const raw=await apiGet('/api/lifetime/export?kind=alt&id='+id);
  if(!host.isConnected)return;
  let model;
  try { model=altReplay(raw); }
  catch(error){host.textContent=error.message+" · "+t("可从其他分析工具查看原始统计","Open raw statistics under other tools");return;}
  const {start,end,samples,points,markers}=model;
  const ms=t=>+(t-start).toFixed(6),display=v=>v==null?'—':fmtBytes(v);
  const bounded=(n,a,b)=>Math.max(a,Math.min(b,n));
  let lo=start,hi=end,left=start,right=end,mode='events',range,selected=null,closed=false,epoch=0;
  const views=new Map();
  const requested=points.find(p=>p.seq===STATE.alt.seq);
  if(requested)lo=hi=requested.time;
  host.innerHTML=`<div class="alt-detail">
    <div class="panel alt-time"><div class="panel-hdr"><h3 class="panel-title">${esc(session.project)} · ${esc(session.platform)}</h3>
    <span>${esc(session.scene_label)} · ${raw.events.length} 事件</span></div>
    <div class="chip-row alt-tools"><strong class="alt-fp">● Footprint · 左轴</strong><strong class="alt-live">━ 唯一活分配 · 右轴</strong>
    <select id="altPhase" aria-label="定位阶段"><option value="">阶段路标 (${markers.length})</option>
    ${markers.map((m,i)=>`<option value="${i}">${ms(m.time)} ms · ${esc(m.label)}</option>`).join('')}</select>
    <button class="chip" data-act="out">−</button><button class="chip" data-act="in">＋</button><button class="chip" data-act="fit">重置缩放</button></div>
    <svg id="altPlot" role="img" aria-label="按经过时间显示 Footprint 和去重分配"></svg>
    <div class="chip-row alt-tools"><span>选区 ms</span><input id="altLo" type="number" step="any" aria-label="起点毫秒">至<input id="altHi" type="number" step="any" aria-label="终点毫秒">
    <button class="chip" data-act="apply">应用</button><button class="chip" data-act="all">全选</button>
    <button class="chip" data-act="samples" ${samples.length?'':'disabled'}>首末实测点</button><span id="altHint"></span></div>
    <div class="alt-note">拖选 · 单击定位 · 滚轮缩放 · Shift 拖动平移　起点事件前 → 终点事件后，同刻按 seq 顺序。Footprint 仅取端点实测。</div>
    </div>
    <div id="altMetrics"></div>
    <div class="alt-note" id="altCoverage"></div>
    <div class="om-split alt-split"><section class="panel om-lens">
    <div class="snap-analysis-tabs" role="tablist"><button role="tab" data-mode="events">资源变动</button><button role="tab" data-mode="stack">加载堆栈</button><button role="tab" data-mode="refs">引用链聚合</button></div>
    <div class="alt-controls"><label><input type="checkbox" id="altCancel"> 抵消选区内成对的加载与卸载</label><span id="altCount"></span></div>
    <div id="altTable" class="om-virtual"></div></section>
    <aside class="panel om-inspector"><div class="panel-hdr"><h3 class="panel-title">事件详情</h3><button class="chip" id="altToggle" aria-label="收起详情">›</button></div><div id="altInspect"></div></aside></div></div>`;
  const q=s=>host.querySelector(s),plot=q('#altPlot'),box=q('#altInspect'),table=q('#altTable');
  const hint=q('#altHint'),lower=q('#altLo'),upper=q('#altHi'),cancel=q('#altCancel');
  const margin=92, height=214, top=22,bottom=181;
  const hasStock=model.range(start,end).all[1]!=null;
  function draw(preview){
    const w=Math.max(320,plot.clientWidth),span=right-left||1;
    const x=time=>margin+(w-2*margin)*(time-left)/span;
    const peak=(rows,k)=>rows.reduce((v,p)=>Math.max(v,p[k]),0);
    const minF=samples.length?Math.max(0,samples.reduce((v,p)=>Math.min(v,p.value),Infinity)*.98):0;
    const maxF=peak(samples,'value')*1.02,maxA=peak(points,'total')*1.06;
    const fy=value=>y(value-minF,maxF-minF);
    const y=(value,max)=>bottom-(bottom-top)*value/(max||1);
    const ticks=[0,.25,.5,.75,1];
    const tx=(x,y,s,anchor,color)=>`<text x="${x}" y="${y}" text-anchor="${anchor}" fill="${color}">${s}</text>`;
    const [a,b]=preview||[lo,hi];
    let svg='<defs><clipPath id="altClip"><rect x="'+margin+'" y="0" width="'+(w-2*margin)+'" height="'+(bottom+2)+'"/></clipPath></defs>';
    for(const k of ticks){
      const yy=y(k,1);
      svg+=`<path stroke="#314057" d="M${margin} ${yy}H${w-margin}"/>`;
      if(samples.length)svg+=tx(margin-7,yy+4,fmtBytes(minF+k*(maxF-minF)),'end','#79cdfc');
      if(maxA)svg+=tx(w-margin+7,yy+4,fmtBytes(k*maxA),'start','#f6c25b');
      svg+=tx(x(left+k*span),204,ms(left+k*span).toFixed(span>20?1:3)+' ms','middle','#a1b4cc');
    }
    svg+='<g clip-path="url(#altClip)">';
    svg+=`<rect x="${x(a)}" y="${top}" width="${Math.max(1,x(b)-x(a))}" height="${bottom-top}" fill="#5189dd20" stroke="#648ede"/>`;
    let last=-100;
    markers.forEach((m,i)=>{
      const xx=x(m.time);if(xx<margin||xx>w-margin)return;
      svg+=`<path stroke="#94a3b8" stroke-dasharray="3 5" d="M${xx} 17V${bottom}"><title>${esc(m.label)} · ${ms(m.time)} ms</title></path>`;
      if(xx-last>38){svg+=tx(xx,13,'◆'+(i+1),'middle','#c5d2eb');last=xx;}
    });
    if(samples.length)svg+=`<polyline fill="none" stroke="#79cdfc" stroke-width="2" points="${samples.map(p=>x(p.time)+','+fy(p.value)).join(' ')}"/>`+
      samples.map(p=>`<circle cx="${x(p.time)}" cy="${fy(p.value)}" r="3" fill="#79cdfc"><title>${ms(p.time)} ms · ${fmtBytes(p.value)}</title></circle>`).join('');
    if(hasStock)svg+=`<path fill="none" stroke="#f6c25b" stroke-width="2" d="${points.map((p,i)=>i?'H'+x(p.time)+'V'+y(p.total,maxA):'M'+x(p.time)+' '+y(p.total,maxA)).join('')}"/>`;
    plot.setAttribute('viewBox','0 0 '+w+' '+height);
    plot.innerHTML=svg+'</g>';
  }
  function inspect(r){
    selected=r;const token=++epoch;
    if(closed)return;
    if(!r){box.textContent='选择一条变动记录';return;}
    const o=r.o,a=r.a;
    const line=(k,v)=>`<div><small>${k}</small><br>${esc(String(v??'—'))}</div>`;
    box.innerHTML=`<strong>${esc(r.name)}</strong>`+line('事件',r.action+' · '+ms(r.time)+' ms · #'+r.seq)+
      line('运行时实例',o?.runtime_id)+line('首次加载者',o?.owner)+line('加载事件',o?.seq!=null?'#'+o.seq+' · '+ms(o.time)+' ms':null)+
      line('触发操作',o?.operation?[o.operation.stage,o.operation.op_id,o.operation.asset_key].join(' · '):null)+
      line('分配',r.allocations?.length?r.allocations.map(v=>[v.allocation_id,v.domain,omInt(v.bytes)+' B'].join(' · ')).join(' / '):a?[a.allocation_id,a.domain,omInt(a.bytes)+' B',a.label].join(' · '):null)+
      line('当时代表路径',r.chain.join(' → ')||'无可证实引用链')+
      line('加载堆栈',o?.frames.join(' → ')||'未采集完整栈')+
      (o?.site?line('单一调用点',o.site.function+' · '+o.site.file+':'+o.site.line):'')+
      (r.events?line('配对事件',r.events.map(e=>'#'+e.seq+' '+e.action).join(' / ')):'')+
      '<div class="alt-current"></div>';
    if(!o)return;
    const live=q('.alt-current');
    if(o.endSeq!=null&&o.endSeq<=range.seq){live.innerHTML=line('选区末持有路径','该实例已销毁');return;}
    apiGet('/api/lifetime/asset-detail?id='+id+'&runtime_id='+encodeURIComponent(o.runtime_id)+'&seq='+range.seq).then(d=>{
      if(token!==epoch||!live.isConnected)return;
      live.innerHTML=line('选区末持有路径 · #'+range.seq,d.object.born_seq===o.seq?d.active_root_paths.map(p=>p.join(' ')).join(' / ')||'未观察到':'未匹配该生命周期');
    }).catch(()=>{if(token===epoch)live.textContent='选区末持有路径不可得';});
  }
  q('#altToggle').onclick=e=>{
    closed=!closed;q('.alt-split').classList.toggle('is-collapsed',closed);box.hidden=closed;
    e.target.textContent=closed?'‹':'›';e.target.setAttribute('aria-label',closed?'展开详情':'收起详情');
    if(!closed)inspect(selected);
  };
  function tree(){
    const key=mode+(mode==='events'&&cancel.checked?'-net':'');
    let state=views.get(key);
    if(!state){
      let rows=range.selected;
      if(mode==='events'&&cancel.checked)rows=altCancel(rows);
      if(mode==='stack')rows=altLoads(rows);
      state={root:altGroup(rows,mode),rows,open:new Set(),sort:{key:'bytes',asc:false},scroll:0};
      views.set(key,state);
    }
    cancel.closest('label').hidden=mode!=='events';
    for(const b of host.querySelectorAll('[data-mode]'))b.setAttribute('aria-selected',String(b.dataset.mode===mode));
    q('#altCount').textContent=mode==='stack'?
      state.rows.filter(r=>r.action==='加载').length+' 次加载 · '+state.rows.filter(r=>r.action==='加载'&&!r.o.frames.length).length+' 次缺栈':
      state.rows.length+' 条事件 · '+(mode==='refs'?'按事件时点，销毁取前态':'仅分配与实际释放计字节');
    function paint(){
      const sort=state.sort,visible=[],todo=[];
      function push(group,depth){
        const entries=[...group.children.values(),...(group.rows||[])];
        entries.sort((a,b)=>{
          const k=sort.key,u=a[k],v=b[k];
          if(u==null||v==null)return (u==null)-(v==null)||a.seq-b.seq;
          return (sort.asc?1:-1)*(typeof u==='string'?u.localeCompare(v):u-v)||a.seq-b.seq;
        });
        for(let i=entries.length-1;i>=0;i--)todo.push({item:entries[i],depth});
      }
      push(state.root,0);
      while(todo.length){
        const n=todo.pop();visible.push(n);
        if(state.open.has(n.item))push(n.item,n.depth+1);
      }
      omWindow(table,[
        {key:'name',title:mode==='events'?'类型 / 资源':mode==='stack'?'加载帧 / 资源':'代表引用路径 / 资源',fr:'minmax(210px,3fr)',cell:({item:r,depth})=>{
          const open=state.open.has(r);
          return `<span class="om-tree-label" style="padding-left:${depth*15}px">${r.children?`<button class="om-toggle" aria-expanded="${open}" aria-label="${open?'折叠':'展开'} ${esc(r.name)}">${open?'▾':'▸'}</button>`:'<span class="om-toggle"></span>'}<button class="om-link" title="${esc(r.name)}">${esc(r.name)}</button></span>`;
        }},
        {key:'action',title:'动作',fr:'88px',cell:({item:r})=>r.children?omInt(r.count)+' 条':r.action},
        {key:'time',title:'时间 ms',fr:'104px',cell:({item:r})=>r.children?'—':ms(r.time)},
        {key:'bytes',title:'变化',fr:'112px',cell:({item:r})=>`<span class="${r.bytes>0?'alt-plus':r.bytes<0?'alt-minus':''}" title="${r.bytes==null?'无独立字节记录':omSigned(r.bytes)+' B'}">${omDelta(r.bytes)}</span>`}
      ],visible,{tree:({item})=>({key:item,name:item.name,kids:!!item.children,open:state.open.has(item)}),groupOnly:true,sort,scroll:state.scroll,onScroll:y=>state.scroll=y,selected:n=>n.item===selected,
        onSort:k=>{state.sort={key:k,asc:k===sort.key?!sort.asc:k!=='bytes'};paint();},
        onClick:({item})=>{
          if(item.children){if(state.open.has(item))state.open.delete(item);else state.open.add(item);}
          else {state.active=item;inspect(item);}
          paint();
        }});
    }
    inspect(state.active||null);paint();
  }
  function update(){
    range=model.range(lo,hi);lower.value=ms(lo);upper.value=ms(hi);
    STATE.alt.seq=range.seq;STATE.alt.simReport=null;
    document.getElementById('altCSV').href='/api/lifetime/export?id='+id+'&kind=csv&seq='+range.seq;
    hint.textContent='Δt '+(hi-lo).toFixed(3)+' ms';
    const card=(label,[a,b])=>{
      const delta=a==null||b==null?null:b-a;
      return `<div><span>${label}</span><strong class="${delta>0?'alt-plus':delta<0?'alt-minus':''}" title="${delta==null?'端点缺测':omSigned(delta)+' B'}">${omDelta(delta)}</strong><small>${display(a)} → ${display(b)}</small></div>`;
    };
    q('#altMetrics').innerHTML=card('Footprint Δ',range.fp)+card('追踪分配去重 Δ',range.all)+card('资源 Δ',range.resource)+card('非资源 Δ',range.other);
    q('#altCoverage').textContent=[
      session.sync_prerequisite,samples.length+' 个 Footprint 实测点',model.estimate?'分配含 GPU 估算':'按已记录分配统计',
      '未归属 '+range.unknown.map(display).join(' → '),
      range.other[1]==null?'无独立非资源覆盖':'',
      model.gap||model.missing?'记录存在缺口，相关总量不可得':'','— 表示缺测或未覆盖'
    ].filter(Boolean).join('  ·  ');
    views.clear();draw();tree();
  }
  for(const b of host.querySelectorAll('[data-mode]'))b.onclick=()=>{mode=b.dataset.mode;tree();};
  cancel.onchange=tree;
  function zoom(factor,ratio=.5){
    const span=right-left;
    if(!span)return;
    const next=bounded(span*factor,Math.min(.001,end-start),end-start);
    left=bounded(left+ratio*(span-next),start,end-next);right=left+next;draw();
  }
  function choose(a,b){
    lo=a;hi=b;
    if(a<left||b>right){left=start;right=end;}
    update();
  }
  q('#altPhase').onchange=e=>{
    const m=markers[e.target.value];if(m)choose(m.time,m.time);
    e.target.value='';
  };
  for(const b of host.querySelectorAll('[data-act]'))b.onclick=()=>{
    switch(b.dataset.act){
      case 'out':zoom(1.6);break;
      case 'in':zoom(.625);break;
      case 'fit':left=start;right=end;draw();break;
      case 'all':choose(start,end);break;
      case 'samples':choose(samples[0].time,samples.at(-1).time);break;
      case 'apply':{
        const a=lower.valueAsNumber,b=upper.valueAsNumber;
        if(!(a>=0&&b>=a&&b<=ms(end))){hint.textContent='请输入有效的起止毫秒';return;}
        const exact=v=>points.find(p=>ms(p.time)===v)?.time??start+v;
        choose(exact(a),exact(b));break;
      }
    }
  };
  const plotSpan=()=>Math.max(1,plot.clientWidth-2*margin);
  const ratio=e=>bounded((e.clientX-plot.getBoundingClientRect().left-margin)/plotSpan(),0,1);
  const time=e=>left+ratio(e)*(right-left);
  let drag;
  plot.onwheel=e=>{e.preventDefault();zoom(e.deltaY>0?1.25:.8,ratio(e));};
  plot.onpointerdown=e=>{
    drag={x:e.clientX,time:time(e),left,span:right-left,pan:e.shiftKey||e.button===1};
    plot.setPointerCapture(e.pointerId);
  };
  plot.onpointermove=e=>{
    if(!drag){hint.textContent=ms(time(e)).toFixed(3)+' ms';return;}
    if(drag.pan){
      left=bounded(drag.left-(e.clientX-drag.x)*drag.span/plotSpan(),start,end-drag.span);
      right=left+drag.span;draw();
    }else draw([Math.min(drag.time,time(e)),Math.max(drag.time,time(e))]);
  };
  plot.onpointerup=e=>{
    if(!drag)return;
    const d=drag;drag=null;if(d.pan)return;
    const cursor=time(e);
    if(Math.abs(e.clientX-d.x)<3){
      const near=[...samples,...markers].filter(p=>p.time>=left&&p.time<=right)
        .sort((a,b)=>Math.abs(a.time-cursor)-Math.abs(b.time-cursor))[0];
      const t=near&&Math.abs(near.time-cursor)<4*(right-left)/plotSpan()?near.time:cursor;
      choose(t,t);
    }else choose(Math.min(d.time,cursor),Math.max(d.time,cursor));
  };
  plot.onpointercancel=()=>{drag=null;draw();};
  const resize=new ResizeObserver(()=>{if(plot.isConnected)draw();else resize.disconnect();});
  resize.observe(plot);
  update();
}
