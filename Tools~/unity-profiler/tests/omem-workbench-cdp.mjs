// Real device fixture plus two explicitly synthetic fixtures, real parser and API.
// UPROF_WEB=http://127.0.0.1:18891 UPROF_CDP=http://127.0.0.1:18846 node tests/omem-workbench-cdp.mjs
import assert from "node:assert/strict";
import { writeFile,mkdir } from "node:fs/promises";
import { join } from "node:path";
const {UPROF_WEB:web,UPROF_CDP:cdp,UPROF_SHOTS:shots}=process.env;
if(!web||!cdp)throw Error("Set UPROF_WEB and UPROF_CDP");
for(const url of [web,cdp])assert(["localhost","127.0.0.1","[::1]"].includes(new URL(url).hostname));
const get=async path=>{const r=await fetch(web+path);if(!r.ok)throw Error(await r.text());return r.json();};
const records=(await get("/api/omem/workbench")).records;
const real=records.find(a=>a.original_filename==="iphone_live.omem");
const a=records.find(a=>a.original_filename===(process.env.UPROF_OMEM_FIXTURE_A||"synthetic-omem-a.omem"));
const b=records.find(a=>a.original_filename===(process.env.UPROF_OMEM_FIXTURE_B||"synthetic-omem-b.omem"));
const failedConfiguredMetric=b?.metrics?.find(m=>m.id!=="total_tracked"&&m.status==="fail");
assert(failedConfiguredMetric,"Fixture B must exceed a configured sub-budget");
assert(real,"real iphone_live.omem fixture");
assert(a&&b,"two synthetic fixtures");
const cat=await get("/api/omem/tree?id="+real.artifact_id+"&kind=category");
const asset=cat.nodes.find(n=>n.kind==="category"&&n.label==="Assets");
const tex=cat.nodes.find(n=>n.parent_id===asset.id&&n.label==="Texture2D");
const textures=cat.nodes.filter(n=>n.parent_id===tex.id);
assert.equal(textures.length,143);
const obj=new Map(cat.objects.map(o=>[o.index,o]));
const sampleObj=obj.get(textures.find(n=>n.self_objects.some(id=>obj.get(id)?.instance_id))?.self_objects[0]);
const syntheticDiff=await get("/api/omem/tree-diff?left="+a.artifact_id+"&right="+b.artifact_id+"&kind=category");
assert.notEqual(syntheticDiff.nodes[0].delta_bytes,0);
const target=await(await fetch(cdp+"/json/new?about:blank",{method:"PUT"})).json();
const ws=new WebSocket(target.webSocketDebuggerUrl);
let seq=0,checked=0;const requests=new Map(),errors=[];
ws.addEventListener("message",e=>{
  const m=JSON.parse(e.data);
  if(m.id){const cb=requests.get(m.id);if(cb){requests.delete(m.id);m.error?cb.reject(Error(m.error.message)):cb.resolve(m.result);}}
  if(m.method==="Runtime.exceptionThrown")errors.push(m.params.exceptionDetails.exception?.description||m.params.exceptionDetails.text);
});
await new Promise((resolve,reject)=>{ws.addEventListener("open",resolve,{once:true});ws.addEventListener("error",reject,{once:true});});
const rpc=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;requests.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}));});
const evalJS=async expression=>{const r=await rpc("Runtime.evaluate",{expression,awaitPromise:true,returnByValue:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description||r.exceptionDetails.text);return r.result.value;};
const q=JSON.stringify;
const sel=s=>"document.querySelector("+q(s)+")";
const click=s=>evalJS(sel(s)+".click()");
async function wait(label,expr){
  for(let i=0;i<100;i++){try{if(await evalJS(expr)){checked++;console.log("PASS",label);return;}}catch{}await new Promise(r=>setTimeout(r,60));}
  throw Error(label+" not visible: "+await evalJS("document.body.innerText.slice(0,3000)"));
}
async function screenshot(name){
  if(!shots)return;
  await mkdir(shots,{recursive:true});
  const {data}=await rpc("Page.captureScreenshot",{format:"png",fromSurface:true});
  await writeFile(join(shots,name+".png"),Buffer.from(data,"base64"));
}
try{
  await rpc("Page.enable");await rpc("Runtime.enable");
  await rpc("Emulation.setDeviceMetricsOverride",{width:1440,height:970,deviceScaleFactor:1,mobile:false});
  await rpc("Page.navigate",{url:web+"/#/omem/archive"});
  await wait("capture list is default and does not open objects",`!!${sel("[data-om-record]")} && !${sel("#omemLeftBox")}`);
  await click(`[data-om-open="${real.artifact_id}"]`);
  await wait("real detail and collapsed budget",`!!${sel("#omemLeftBox [data-om-expand]")} && !!${sel("[data-om-health]")} && !${sel("#omBudgetDetails")}.open`);
  await wait("only the four approved single-detail tabs",`${sel("#omemLensTabs")}.children.length===4 && !${sel("[data-om-tab=bundles]")} && !${sel("[data-om-tab=search]")}`);
  await click("#omBudgetDetails summary");
  await wait("explicit budget detail opens",sel("#omBudgetDetails")+".open");
  await click("#omBudgetDetails summary");
  const branch=id=>`#omemLeftBox [data-om-entry="${id}"] [data-om-expand]`;
  await click(branch(asset.id));
  await click(branch(tex.id));
  await wait("whole Texture2D subtree enters the model, not the viewport",`
    ${sel("#omemLeftBox [role=table]")}.ariaRowCount>143 &&
    document.querySelectorAll("#omemLeftBox .om-window-row").length<143`);
  const ordered=await evalJS(`(async()=>{
    const payload=await omCached("tree",{id:${q(real.artifact_id)},kind:"category"});
    const v=omLensState(omTabsState({artifact_id:${q(real.artifact_id)}}),"category",false);
    return omTreeRows(omTreeModel(payload,false),v,false).map(x=>x.node.id);
  })()`);
  const lastTex=ordered.filter(id=>textures.some(n=>n.id===id)).at(-1);
  await evalJS(`document.querySelector("#omemLeftBox").scrollTop=${ordered.indexOf(lastTex)*34}`);
  await wait("continuous scroll reaches the last Texture2D",`!!${sel(`#omemLeftBox [data-om-entry="${lastTex}"]`)}`);
  await click("#omemLeftBox [data-om-sort=total_bytes]");
  await wait("sorting toggles ascending for complete siblings",`${sel("#omemLeftBox [aria-sort=ascending]")}?.textContent.includes("Size")`);
  const sorted=await evalJS(`(async()=>{
    const payload=await omCached("tree",{id:${q(real.artifact_id)},kind:"category"});
    const m=omTreeModel(payload,false);
    const v=omLensState(omTabsState({artifact_id:${q(real.artifact_id)}}),"category",false);
    return omTreeRows(m,v,false).filter(x=>x.node.parent_id===${tex.id}).map(x=>x.node.total_bytes);
  })()`);
  assert.equal(sorted.length,143);
  assert.deepEqual(sorted,[...sorted].sort((a,b)=>a-b));
  await click(branch(asset.id));
  await evalJS(`(()=>{const q=document.querySelector("#omSearch");q.value=${q("id:"+sampleObj.instance_id)};q.dispatchEvent(new KeyboardEvent("keydown",{key:"Enter"}));})()`);
  const expected=cat.nodes.find(n=>n.kind==="object"&&n.self_objects.includes(sampleObj.index)).id;
  await wait("search finds a hidden Instance ID and includes its ancestors",`!!${sel(`#omemLeftBox [data-om-entry="${expected}"]`)}`);
  await click(`#omemLeftBox [data-om-entry="${expected}"] .om-link`);
  await wait("Inspector shows actual Instance ID",`${sel("#omemRightBox")}.textContent.includes(${q(sampleObj.instance_id)})`);
  await click("#omInspectorToggle");
  await wait("Inspector collapses and lets the tree widen",`!!${sel(".om-split.is-collapsed")} && ${sel("#omemRightBox")}.hidden`);
  await click("#omInspectorToggle");
  await wait("Inspector restores the selected object",`!${sel("#omemRightBox")}.hidden && ${sel("#omemRightBox")}.textContent.includes(${q(sampleObj.instance_id)})`);
  await screenshot("omem-real-category-tree");
  await click("[data-om-tab=orphans]");
  await wait("orphan candidates use the same object table",`!!${sel("#omemLeftBox [data-om-sort=instance_id]")}`);
  await click("[data-om-tab=duplicates]");
  await wait("duplicates are candidate groups",`!!${sel("#omemLeftBox [data-om-sort=copies]")}`);
  await click("[data-om-tab=references]");
  await wait("reference tree prioritizes Self and Children",`!!${sel("#omemLeftBox [data-om-sort=self_bytes]")} && !!${sel("#omemLeftBox [data-om-sort=child_bytes]")}`);
  const refs=await get("/api/omem/tree?id="+real.artifact_id+"&kind=references");
  const candidate=refs.nodes.find(n=>n.self_objects.includes(sampleObj.index));
  assert(candidate);
  await evalJS(`(()=>{const q=document.querySelector("#omSearch");q.value=${q("id:"+sampleObj.instance_id)};q.dispatchEvent(new KeyboardEvent("keydown",{key:"Enter"}));})()`);
  await wait("reference search reveals node",`!!${sel(`#omemLeftBox [data-om-entry="${candidate.id}"]`)}`);
  await click(`#omemLeftBox [data-om-entry="${candidate.id}"] .om-link`);
  await wait("Self objects appear below and first selection reaches Inspector",`!${sel("#omSelfPane")}.hidden && !!${sel("#omSelfPane .selected-row")} && ${sel("#omemRightBox")}.textContent.includes("Instance ID")`);
  await screenshot("omem-real-reference-tree");
  await click("[data-om-tab=category]");
  await wait("other tabs do not inherit the reference Self list",`${sel("#omSelfPane")}.hidden`);
  await click("#omReturn");
  await wait("detail returns to capture list",`!!${sel("[data-om-record]")}`);
  await click(`[data-om-compare="${a.artifact_id}"]`);
  await click(`[data-om-compare="${b.artifact_id}"]`);
  await wait("synthetic comparison has only two trees and signed delta",`!!${sel("#omemLeftBox [data-om-sort=delta_bytes]")} && ${sel("#omemLensTabs")}.children.length===2`);
  assert.equal(await evalJS(`omCached("tree-diff",{left:${q(a.artifact_id)},right:${q(b.artifact_id)},kind:"category"}).then(x=>x.nodes[0].delta_bytes)`),syntheticDiff.nodes[0].delta_bytes);
  await click("#omSwap");
  await wait("baseline swap updates URL",`location.hash.includes(${q("left="+b.artifact_id)}) && !!${sel("#omemLeftBox [data-om-sort=delta_bytes]")}`);
  assert.equal(await evalJS(`omCached("tree-diff",{left:${q(b.artifact_id)},right:${q(a.artifact_id)},kind:"category"}).then(x=>x.nodes[0].delta_bytes)`),-syntheticDiff.nodes[0].delta_bytes);
  await click("[data-om-tab=references]");
  await wait("second tree compares reference rollups",`!!${sel("#omemLeftBox [data-om-sort=delta_self_bytes]")}`);
  await click("#omOpenA");
  await wait("comparison links to capture detail",`STATE.omem.activeId===${q(b.artifact_id)} && !!${sel("#omBudgetDetails")}`);
  await click("#omReturn");
  await wait("detail return restores selected comparison",`STATE.omem.compLeft===${q(b.artifact_id)} && !!${sel("#omemLeftBox [data-om-sort=delta_self_bytes]")}`);
  await screenshot("omem-synthetic-compare");
  await click("#omReturn");
  await wait("comparison returns to the record list",`!!${sel("#omTrendOpen")}`);
  await click(`[data-om-include="${real.artifact_id}"]`);
  await click("#omTrendOpen");
  await wait("all configured trends show budgets and failing points",`!!${sel("[data-om-chart=total_tracked] .om-plot-guide")} && !!${sel(`[data-om-chart="${failedConfiguredMetric.id}"] .om-plot-over`)} && !!${sel("[data-om-chart=health]")}`);
  assert.equal(await evalJS(`!!${sel(`[data-om-point="${real.artifact_id}"]`)}`),false);
  await screenshot("omem-synthetic-trends");
  const trendOrder=await evalJS('[...document.querySelectorAll("#omTrendPlots > [data-trend-item]")].map(x=>x.dataset.trendItem)');
  assert.ok(trendOrder.length>1);
  const saved=await evalJS('localStorage.getItem("uprof.trend-chart-order.v1.omem")');
  await evalJS(`document.querySelector("#omTrendPlots > section:last-child .trend-order-handle").dispatchEvent(new KeyboardEvent("keydown",{key:"Home",cancelable:true}))`);
  await wait("Object Memory trends also have independent chart ordering",`document.querySelector("#omTrendPlots > section:first-child").dataset.trendItem===${q(trendOrder.at(-1))}`);
  await evalJS(saved==null?'localStorage.removeItem("uprof.trend-chart-order.v1.omem")':`localStorage.setItem("uprof.trend-chart-order.v1.omem",${q(saved)})`);
  assert.deepEqual(errors,[]);
  console.log("PASS",checked,"Object Memory browser checks");
}finally{
  ws.close();await fetch(cdp+"/json/close/"+target.id).catch(()=>{});
}
