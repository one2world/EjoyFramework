import {traceMarkers,checkMarkerPlot} from "./chart-checks.mjs";
/**
 * Opt-in browser acceptance on a disposable server and a dedicated Chromium profile.
 * UPROF_WEB (default http://127.0.0.1:18767), UPROF_CDP (default http://127.0.0.1:18766).
 * Seed with the two iPhone RAWs and optional OMEM/SNAP/ALT. No capture is checked into Git.
 * UPROF_SCREENSHOTS optionally saves actual captures outside the repo.
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
const web=process.env.UPROF_WEB||"http://127.0.0.1:18767";
const cdp=process.env.UPROF_CDP||"http://127.0.0.1:18766";
const screenshots=process.env.UPROF_SCREENSHOTS;
const get=async p=>{const r=await fetch(web+p); if(!r.ok)throw Error(await r.text());return r.json();};
const samples=(await get("/api/artifacts?format=raw")).artifacts;
const primary=samples.find(a=>a.original_filename==="iphone.raw");
assert.ok(primary,"seed iphone.raw test artifact");
const id=primary.artifact_id;
const result=(await get("/api/cpu/workbench")).records.find(x=>x.artifact_id===id);
assert.equal(result.frame_count,118);
assert.equal(result.device_model,"iPhone10,3");
assert.equal(result.target_fps,30);
const expectedHealth=(await get("/api/cpu/budget?id="+encodeURIComponent(id))).health;
const target=await(await fetch(cdp+"/json/new?about:blank",{method:"PUT"})).json();
const ws=new WebSocket(target.webSocketDebuggerUrl);
const requests=new Map(), errors=[], network=[];
let seq=0, checked=0;
ws.addEventListener("message",e=>{
  const msg=JSON.parse(e.data);
  if(msg.id){const p=requests.get(msg.id);if(p){requests.delete(msg.id);msg.error?p.reject(Error(msg.error.message)):p.resolve(msg.result);}}
  if(msg.method==="Runtime.exceptionThrown")errors.push(msg.params.exceptionDetails.exception?.description||msg.params.exceptionDetails.text);
  if(msg.method==="Network.requestWillBeSent")network.push(msg.params.request.url);
});
await new Promise((res,rej)=>{ws.addEventListener("open",res,{once:true});ws.addEventListener("error",rej,{once:true});});
const send=(method,params={})=>new Promise((resolve,reject)=>{const mid=++seq;requests.set(mid,{resolve,reject});ws.send(JSON.stringify({id:mid,method,params}));});
const evalJs=async expression=>{const r=await send("Runtime.evaluate",{expression,awaitPromise:true,returnByValue:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description||r.exceptionDetails.text);return r.result.value;};
const wait=async(expr,label=expr)=>{for(let i=0;i<100;i++){try{if(await evalJs(expr)){checked++;return;}}catch{}await new Promise(r=>setTimeout(r,70));}throw Error(label+" not visible: "+await evalJs("document.body.innerText.slice(0,1000)"));};
const q=s=>JSON.stringify(s);
const has=s=>"!!document.querySelector("+q(s)+")";
const click=s=>evalJs("document.querySelector("+q(s)+").click()");
const jump=hash=>send("Page.navigate",{url:web+hash});
const capture=async(name,sel=null)=>{
  if(!screenshots)return;
  await send("Page.bringToFront");
  let clip;
  if(sel) {
    clip=await evalJs(`(()=>{const el=document.querySelector(${q(sel)});const r=el.getBoundingClientRect();return {x:r.left+window.scrollX,y:r.top+window.scrollY,width:r.width,height:r.height,scale:1};})()`);
  }
  const {data}=await send("Page.captureScreenshot",{format:"png",fromSurface:true,...(clip?{clip,captureBeyondViewport:true}:{})});
  await fs.mkdir(screenshots,{recursive:true});
  await fs.writeFile(path.join(screenshots,name+".png"),Buffer.from(data,"base64"));
};
try {
  await send("Page.enable");await send("Runtime.enable");await send("Network.enable");
  await send("Emulation.setDeviceMetricsOverride",{width:1440,height:930,deviceScaleFactor:1,mobile:false});
  await jump("/#/raw/archive");
  await wait("document.body.innerText.includes('iphone.raw')","collection list");
  await wait("!document.querySelector('#cvFlame')","no detail on list");
  assert.ok(!network.some(x=>x.includes("/api/cpu/deep?")));
  await capture("01-CPU-采集记录");
  await evalJs(`openCpuDetails(${q(id)})`);
  await wait(has("#cvFlame"));
  const healthValue=expectedHealth?.score==null?"—":expectedHealth.score.toFixed(2)+" / 100";
  await wait(`document.querySelector('.cpu-core .kpi:first-child[data-cpu-health] .val').textContent===${q(healthValue)}`,"health card reflects the configured score or no score");
  if(expectedHealth?.components?.length){
    await wait("!document.querySelector('#cpuHealthDetails').open","score breakdown collapsed on entry");
    await click("#cpuHealthDetails summary");
    await wait("document.querySelector('#cpuHealthDetails').open && document.querySelector('#cpuHealthDetails table').innerText.includes('GC.Alloc')","score breakdown exposes components");
    await capture("02c-CPU-健康分明细","#cpuHealthDetails");
    await click("#cpuHealthDetails summary");
  }
  await wait("document.querySelectorAll('.cpu-stamp.pass').length>0 && document.querySelectorAll('.cpu-stamp.fail').length>0","independent budget stamps");
  await wait("!document.querySelector('#cvFrameHist,#cpuMarkerTableBox')","old histogram and table removed");
  assert.equal(await evalJs("document.querySelector('[data-frame-field=count]').value"),"118");
  await wait("!document.querySelector('#cpuBudgetDetails').open && document.querySelector('#cpuBudgetDetails table').getClientRects().length === 0","budget metrics collapsed on entry");
  await click("#cpuBudgetDetails summary");
  await wait("document.querySelector('#cpuBudgetDetails').open && document.querySelector('#cpuBudgetDetails table').getClientRects().length > 0","budget metrics shown on expand");
  await wait("Array.from(document.querySelectorAll('#cpuBudgetDetails tbody tr')).every(row=>JSON.parse(row.dataset.cpuBudgetMetric)[1]==='mean') && !document.querySelector('.cpu-core [data-cpu-spike]') && !!document.querySelector('#cpuRangeControls [data-cpu-spike]')","only per-frame mean is rated and the slow-frame shortcut lives in the timeline");
  assert.ok(result.metrics.filter(m=>m.stat!=="mean").every(m=>m.budget==null));
  await capture("02b-CPU-预算已展开","#cpuBudgetDetails");
  await click("#cpuBudgetDetails summary");
  await wait("!document.querySelector('#cpuBudgetDetails').open","budget metrics close on second click");
  await capture("02-CPU-详情预算与时间轴");
  const edit=(field,n)=>evalJs(`(()=>{const e=document.querySelector('[data-frame-field=${field}]');e.value=${q(String(n))};e.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));})()`);
  await edit("count",119);
  await wait("document.querySelector('#cpuRangeFeedback').textContent.length>0 && document.querySelector('[data-frame-field=count]').value==='118'","invalid count retains full range");
  await edit("start",100);
  await wait("document.querySelector('[data-frame-field=start]').value==='100' && document.querySelector('[data-frame-field=end]').value==='118'");
  await edit("count",25);
  await wait("document.querySelector('[data-frame-field=start]').value==='94' && document.querySelector('[data-frame-field=end]').value==='118'","count shifts start at end boundary");
  await click("#cpuClearSelection");
  await wait("document.querySelector('[data-frame-field=count]').value==='118' && typeof cpuDetailData.ctx.redrawTimeline==='function'");
  for(let i=0;i<5;i++)await evalJs(`(()=>{const c=document.querySelector('#cvFrameTimeline'),r=c.getBoundingClientRect();c.dispatchEvent(new WheelEvent('wheel',{deltaY:-100,cancelable:true,clientX:r.left+r.width/2}));})()`);
  await wait("Number(document.querySelector('#cvFrameTimeline').dataset.visibleCount)<118 && document.querySelector('[data-frame-field=count]').value==='118'","X-axis zoom never changes selected frame count");
  await wait("!document.querySelector('#cpuMarkerTimelinePanel select,#cpuMarkerTimelinePanel input') && document.querySelector('#cvMarkerSeries').getClientRects().length===0","no independent selectors or chart before a pick");
  assert.ok(!network.some(x=>x.includes("/api/cpu/marker-series?")));
  await capture("03a-未选Marker","#cpuMarkerTimelinePanel");
  await traceMarkers(evalJs);
  await wait(has("#cvFlame"),"aggregate flame loaded after resetting selection");
  await evalJs(`(()=>{const c=document.querySelector('#cvFlame'),r=c.getBoundingClientRect();c.dispatchEvent(new MouseEvent('click',{bubbles:true,clientX:r.left+80,clientY:r.top+58}));})()`);
  await wait("STATE.raw.markerSelection?.name==='PlayerLoop' && document.querySelector('#cpuMarkerSummary').innerText.includes('PlayerLoop') && document.querySelector('#cvMarkerSeries').getClientRects().length>0","real flame box drives Marker and thread");
  await wait(has("#cpuInspector h3"),"clicked flame node inspector visible");
  const markerUrl=new URL(network.find(x=>x.includes("/api/cpu/marker-series?")));
  const {points}=await get(markerUrl.pathname+markerUrl.search);
  await checkMarkerPlot(evalJs,[points],true);
  await evalJs('document.querySelector("#cpuMarkerTimelinePanel").scrollIntoView({block:"center",behavior:"instant"})');
  await capture("marker-recorded","#cpuMarkerTimelinePanel");
  const inspectLine=()=>evalJs(`(()=>{const c=document.querySelector('#cvMarkerSeries'),r=c.getBoundingClientRect();c.dispatchEvent(new MouseEvent('click',{bubbles:true,clientX:r.left+r.width/2}));})()`);
  const markerBefore=network.filter(x=>x.includes("/api/cpu/marker-series?")).length;
  await inspectLine();
  await wait("STATE.raw.focusFrame!=null && document.querySelector('#cpuFocusedFrame').textContent.length>0","line focuses a real frame");
  await wait(has("#cvFlame"));
  assert.equal(network.filter(x=>x.includes("/api/cpu/marker-series?")).length,markerBefore);
  assert.equal(await evalJs("document.querySelector('[data-frame-field=count]').value"),"118");
  await evalJs(`(()=>{const e=document.querySelector('#cpuFlameDirection');e.value='inverted';e.dispatchEvent(new Event('change'));})()`);
  await wait("!!document.querySelector('#cvFlame') && STATE.raw.invertedFlame===true");
  await capture("03-CPU-Marker逐帧","#cpuMarkerTimelinePanel");
  await capture("04-CPU-倒置火焰图","#cpuFlamePanel");
  await click('#cpuFlameSubtabs [data-fm="swimlanes"]');
  await wait(has("#cvSwim"),"real Focus frame swimlanes");
  const focus=await evalJs("STATE.raw.focusFrame");
  const timeline=await get(`/api/cpu/swimlanes?id=${id}&start=${focus}&end=${focus}`);
  const ln=timeline.lanes.find(x=>x.thread_name.includes("Main Thread"));
  const sp=ln.spans.find(x=>x.marker_name==="Camera.Render");
  assert.equal(sp.frame_index,focus);
  const rec=await get(`/api/cpu/sample?id=${id}&frame=${focus}&tid=${ln.thread_key}&sample=${sp.sample_index}`);
  assert.equal(rec.marker_name,"Camera.Render");
  const li=timeline.lanes.indexOf(ln);
  const top=30+timeline.lanes.slice(0,li).reduce((sum,x)=>sum+Math.min(x.max_depth+1,12)*16+16,0);
  assert.ok(sp.depth<12,"selected test sample fits default lane height");
  const swimBox=()=>evalJs(`(async()=>{const c=document.querySelector('#cvSwim'),p=c.parentElement;
    p.scrollIntoView({block:'center',behavior:'instant'});p.scrollTop=0;
    await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)));
    const r=c.getBoundingClientRect();return {x:r.left,y:r.top,w:c.clientWidth,h:c.clientHeight};})()`);
  const mouse=(type,x,y,params={})=>send("Input.dispatchMouseEvent",{type,x,y,...params});
  const gesture=async(x,y,u,v,mods=0)=>{
    await mouse("mouseMoved",x,y,{modifiers:mods});
    await mouse("mousePressed",x,y,{button:"left",buttons:1,clickCount:1,modifiers:mods});
    if(x!==u||y!==v){
      await mouse("mouseMoved",(x+u)/2,(y+v)/2,{buttons:1,modifiers:mods});
      await mouse("mouseMoved",u,v,{buttons:1,modifiers:mods});
      await evalJs("new Promise(done=>requestAnimationFrame(()=>done(true)))");
    }
    await mouse("mouseReleased",u,v,{button:"left",clickCount:1,modifiers:mods});
  };
  let box=await swimBox();
  const x=box.x+148+(sp.start_ms+sp.duration_ms/2)/Math.max(timeline.total_duration_ms,.001)*(box.w-156);
  const y=box.y+top+8+sp.depth*16+7;
  await gesture(x,y,x,y);
  await wait("STATE.raw.markerSelection?.name==='Camera.Render' && document.querySelector('#cpuInspector')?.innerText.includes('Camera.Render') && document.querySelector('#cpuMarkerSummary').innerText.includes('Camera.Render')","real Timeline span drives curve and sample inspector");
  assert.equal(await evalJs("document.querySelector('[data-frame-field=count]').value"),"118");
  await capture("03b-Timeline样本联动","#cpuMarkerTimelinePanel");
  const scopeBefore=await evalJs("STATE.raw.frameRange");
  const focusBefore=await evalJs("STATE.raw.focusFrame");
  const lanesBefore=await evalJs("JSON.parse(document.querySelector('#cvSwim').dataset.laneRows)");
  const firstResizable=timeline.lanes.findIndex(x=>x.max_depth+1>2);
  assert.ok(firstResizable>=0,"fixture needs a lane that can hide and reveal depth");
  const gtop=30+timeline.lanes.slice(0,firstResizable).reduce((n,x)=>n+Math.min(12,x.max_depth+1)*16+16,0);
  box=await swimBox();
  await gesture(box.x+65,box.y+gtop+4,box.x+65,box.y+gtop-28);
  await wait(`JSON.parse(document.querySelector('#cvSwim').dataset.laneRows)[${firstResizable}][1]<${lanesBefore[firstResizable][1]}`,"divider hides depth in the lane below");
  await gesture(box.x+65,box.y+gtop+4,box.x+65,box.y+gtop+36);
  await wait(`JSON.parse(document.querySelector('#cvSwim').dataset.laneRows)[${firstResizable}][1]>=${lanesBefore[firstResizable][1]}`,"divider reveals the hidden depth again");
  const afterRows=await evalJs("JSON.parse(document.querySelector('#cvSwim').dataset.laneRows)");
  assert.deepEqual(afterRows.filter((_,j)=>j!==firstResizable),lanesBefore.filter((_,j)=>j!==firstResizable));
  await capture("03c-独立泳道高度","#cpuFlamePanel");
  box=await swimBox();
  const start=box.x+148+(box.w-156)*.25, end=box.x+148+(box.w-156)*.55, my=box.y+76;
  await gesture(start,my,end,my);
  await wait("Number(document.querySelector('#cvSwim').dataset.measureMs)>0 && document.querySelector('#swimMeasurement').textContent.includes('Δ')","drag measures time and paints a selection");
  const measured=await evalJs("Number(document.querySelector('#cvSwim').dataset.measureMs)");
  assert.ok(Math.abs(measured-timeline.total_duration_ms*.30)<.05);
  await capture("03d-Timeline时间尺测量","#cpuFlamePanel");
  const initialDur=await evalJs("Number(document.querySelector('#cvSwim').dataset.viewDuration)");
  await mouse("mouseWheel",start,my,{deltaX:0,deltaY:-100});
  await wait(`Number(document.querySelector('#cvSwim').dataset.viewDuration)<${initialDur}`,"mouse wheel zooms time axis");
  const wStart=await evalJs("Number(document.querySelector('#cvSwim').dataset.viewStart)");
  await gesture(end,my,start,my,8);
  await wait(`Number(document.querySelector('#cvSwim').dataset.viewStart)>${wStart}`,"Shift drag pans rather than measures");
  assert.equal(await evalJs("Number(document.querySelector('#cvSwim').dataset.measureMs)"),measured);
  assert.equal(await evalJs("STATE.raw.focusFrame"),focusBefore);
  assert.equal(await evalJs("STATE.raw.frameRange"),scopeBefore);
  assert.deepEqual(await evalJs("JSON.parse(document.querySelector('#cvSwim').dataset.laneRows)"),afterRows);
  await click("#swimClearMeasure");
  await wait("document.querySelector('#cvSwim').dataset.measureMs===''","clear removes measurement");
  await evalJs("document.querySelector('#cpuSwimScroller').style.maxHeight='145px'"); // exercise multi-lane overflow on any fixture
  box=await swimBox();
  await mouse("mouseWheel",box.x+40,box.y+85,{deltaX:0,deltaY:90});
  await wait("document.querySelector('#cpuSwimScroller').scrollTop>0","gutter wheel moves the vertical lane viewport");
  await wait(`(()=>{const v=document.querySelector('#cpuSwimScroller'), c=document.querySelector('#cvSwim');return Math.abs(c.getBoundingClientRect().top-v.getBoundingClientRect().top)<3 && Number(c.dataset.viewDuration)<${initialDur};})()`,"vertical scroll keeps the ruler pinned and does not zoom time");
  await evalJs("document.querySelector('#cpuSwimScroller').style.maxHeight=''");


  await click('#cpuFlameSubtabs [data-fm="left_heavy"]');
  await wait(has("#cvFlame"));
  await evalJs(`(()=>{const s=document.querySelector('#cpuFlameThread');s.selectedIndex=1;s.dispatchEvent(new Event('change'));})()`);
  await wait("STATE.raw.markerSelection===null && document.querySelector('#cvMarkerSeries').getClientRects().length===0","changing flame thread clears prior thread's selection");
  await wait(has("#cvFlame"));
  const flameBox=await evalJs(`(()=>{const c=document.querySelector('#cvFlame');
    c.parentElement.scrollIntoView({block:'center'});const r=c.getBoundingClientRect();return {x:r.left,y:r.top,w:c.clientWidth};})()`);
  const fx=flameBox.x+flameBox.w*.42, fy=flameBox.y+36;
  await wait("document.querySelector('#cvFlame').dataset.xZoom==='1' && document.querySelector('#cvFlame').dataset.xPadding==='6'","single-thread flame starts at overview with margins");
  for(let i=0;i<25;i++)await mouse("mouseWheel",fx,fy,{deltaX:0,deltaY:-90});
  await wait("Number(document.querySelector('#cvFlame').dataset.xZoom)>1 && Number(document.querySelector('#cvFlame').dataset.xZoom)<=128","single-thread horizontal zoom is bounded");
  const flameZoom=await evalJs("document.querySelector('#cvFlame').dataset.xZoom");
  const flameStart=await evalJs("document.querySelector('#cvFlame').dataset.xStart");
  await gesture(fx,fy,fx-150,fy,8);
  await wait(`document.querySelector('#cvFlame').dataset.xStart!==${q(flameStart)} && document.querySelector('#cvFlame').dataset.xZoom===${q(flameZoom)}`,"single-thread Shift drag pans without zooming");
  await capture("04b-单线程横向放大","#cpuFlamePanel");
  await click("#flameResetBtn");
  await wait("document.querySelector('#cvFlame').dataset.xZoom==='1' && document.querySelector('#cvFlame').dataset.xStart==='0'","single-thread reset restores overview");

  assert.equal(await evalJs("cpuTimelineCeiling([{frame_ms:33},{frame_ms:33},{frame_ms:33},{frame_ms:1000}],33.33,false)"),40);
  assert.equal(await evalJs("cpuEditSelection([1,3,5,7],2,3,'count',3).start"),3);
  assert.equal(await evalJs("cpuEditSelection([1,3,5],0,2,'count',4)"),null);
  for(const [mod,view,api,label,selector] of [["omem","analyze","/api/artifacts?format=omem","Object Memory","#omemLensTabs"],["snap","summary","/api/artifacts?format=snap","Memory Snapshot","#snapTreeCrumbs"],["alt","overview","/api/lifetime/sessions","Asset Lifetime","#altSeqLiveLabel"]]){
    const r=await get(api), artifact=(r.artifacts||r.sessions||[])[0];
    if(!artifact)continue;
    await evalJs(`switchModule(${q(mod)},${q(view)},${q(artifact.artifact_id||artifact.session_id)})`);
    await wait(`document.body.dataset.module===${q(mod)} && ${has(selector)}`,label);
  }
  assert.deepEqual(errors,[]);
  console.log(`PASS: ${checked} awaited UI assertions, RAW iPhone identity & 118 frames, tape/selection math, focus without refetch, real metadata and optional independent module smoke.`);
} finally {
  ws.close();
  await fetch(cdp+"/json/close/"+target.id);
}
