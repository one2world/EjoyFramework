import {traceMarkers,checkMarkerPlot} from "./chart-checks.mjs";
// Node 22+, running local Unity Profiler and a disposable Chrome with CDP enabled.
// UPROF_WEB=http://127.0.0.1:PORT UPROF_CDP=http://127.0.0.1:PORT node tests/cpu-compare-cdp.mjs
// The isolated test repo needs two available .raw records of a common platform/tier,
// with a configured FPS limit and a measured module budget. UPROF_SHOTS is an optional screenshot output directory.
import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const { UPROF_WEB: web, UPROF_CDP: cdp, UPROF_SHOTS: shots } = process.env;
assert(web && cdp, 'Set UPROF_WEB and UPROF_CDP');
const endpoint = new URL(cdp);
assert(['localhost', '127.0.0.1', '[::1]'].includes(endpoint.hostname), 'Use an isolated local CDP endpoint');
const fetchJson = async url => {
  const r = await fetch(url);
  assert(r.ok, `HTTP ${r.status}: ${url}`);
  return r.json();
};
const { records } = await fetchJson(new URL('/api/cpu/workbench', web));
const matchable = records.filter(a => a.blob_available && a.platform && a.tier &&
  a.metrics?.some(m => m.id === 'fps' && m.stat === 'mean' &&
    Number.isFinite(m.value) && Number.isFinite(m.budget)));
const first = matchable.find(a => matchable.some(b =>
  b.artifact_id !== a.artifact_id && b.platform === a.platform && b.tier === a.tier));
assert(first, 'Comparison fixture needs two real available captures with a shared platform/tier and FPS budgets');
const target = await fetch(new URL('/json/new?about:blank', cdp), { method: 'PUT' }).then(r => {
  assert(r.ok, `Failed to open disposable CDP tab: ${r.status}`);
  return r.json();
});
const ws = new WebSocket(target.webSocketDebuggerUrl);
const pending = new Map(), errors = [], requests = [];
let seq = 0;
ws.addEventListener('message', ({ data }) => {
  const m = JSON.parse(data);
  if (m.id && pending.has(m.id)) {
    const p = pending.get(m.id);
    pending.delete(m.id);
    clearTimeout(p.timer);
    if (m.error) p.reject(Error(m.error.message));
    else p.resolve(m.result);
  }
  if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.text);
  if (m.method === 'Network.requestWillBeSent') {
    const { url, method } = m.params.request;
    if (url.startsWith(web)) requests.push({ url, path: new URL(url).pathname, method });
  }
});
const rpc = (method, params = {}) => new Promise((resolve, reject) => {
  const id = ++seq;
  const timer = setTimeout(() => {
    pending.delete(id); reject(Error(`CDP timeout: ${method}`));
  }, 10000);
  pending.set(id,{ resolve, reject, timer });
  ws.send(JSON.stringify({id,method,params}));
});
const evalJs = async expression => {
  const r = await rpc('Runtime.evaluate',{ expression, awaitPromise:true, returnByValue:true });
  if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
  return r.result.value;
};
const sleep = ms => new Promise(resolve => setTimeout(resolve,ms));
async function check(label, expression) {
  let error;
  for (let i=0;i<80;i++) {
    try { if (await evalJs(expression)) { console.log(`PASS ${label}`); return; } }
    catch (e) { error = e; }
    await sleep(100);
  }
  const view = await evalJs("location.hash + '\\n' + document.body.innerText.slice(0,1000)");
  throw Error(`${label}\\n${view}`,{ cause:error });
}
async function shot(filename) {
  if (!shots) return;
  await mkdir(shots,{ recursive:true });
  const { data } = await rpc('Page.captureScreenshot',{ format:'png', fromSurface:true });
  await writeFile(join(shots,filename),Buffer.from(data,'base64'));
}
const js = JSON.stringify;
const click = selector => evalJs(`document.querySelector(${js(selector)}).click()`);
const inputFor = (k, value) => `[data-facet=${k}] input[value=${js(value)}]`;
try {
  await new Promise((resolve,reject) => {
    const timeout = setTimeout(()=>reject(Error('CDP websocket open timeout')),8000);
    ws.addEventListener('open', ()=>{clearTimeout(timeout);resolve();},{once:true});
    ws.addEventListener('error', ()=>{clearTimeout(timeout);reject(Error('CDP websocket connection failed'));},{once:true});
  });
  await rpc('Page.enable');
  await rpc('Runtime.enable');
  await rpc('Network.enable');
  await rpc('Emulation.setDeviceMetricsOverride',{width:1450,height:980,deviceScaleFactor:1,mobile:false});
  await rpc('Page.navigate',{url:web});
  await check('default CPU page is capture list','STATE.raw.view==="archive" && document.querySelector("[data-cpu-row]")');
  const [a,b] = matchable.filter(x=>x.platform===first.platform&&x.tier===first.tier);
  await click(`[data-cpu-compare=${js(a.artifact_id)}]`);
  await click(`[data-cpu-compare=${js(b.artifact_id)}]`);
  await check("comparison executes immediately",'!!document.querySelector("#rawCompBox .kpis") && !document.querySelector("#cvDualHist,#cpuApplyCompare")');
  const rangeFields=i=>["start","end","count"].map(f=>`#cpuCompareSide${i} [data-frame-field=${f}]`);
  // Set independent count fields via the same End/Start/Count logic as single capture.
  const edit=(selector,value)=>evalJs(`(()=>{const x=document.querySelector(${js(selector)});x.value=${js(String(value))};x.dispatchEvent(new KeyboardEvent("keydown",{key:"Enter",bubbles:true}));})()`);
  await edit(rangeFields("A")[2],4);
  await edit(rangeFields("B")[2],8);
  await check("unequal range counts displayed without alignment",'document.querySelector("#cpuCompareCoverage").innerText.includes("4 ") && document.querySelector("#cpuCompareCoverage").innerText.includes("8 ")');
  await check("three signed deltas and two percentages, columns present",`document.querySelectorAll(".cpu-compare-tree thead th").length===16`);
  const original = await evalJs('[...document.querySelectorAll(".cpu-compare-tree tr[data-row] td")].slice(1,6).map(c=>c.innerText)');
  const scientific = await evalJs(`(()=>{const n={a:{total_ns:"9007199254740993",calls:"3"},b:{total_ns:"9007199254740994",calls:"1"}};return cpuCmpValues(n,[1,1],[true,true],n).slice(0,5).map(x=>String(x));})()`);
  assert.deepEqual(scientific,["0.000001","0.000001","-2","100","100"]);
  const zero = await evalJs(`(()=>{const root={a:{total_ns:"9"},b:{total_ns:"9"}}, n={a:{total_ns:"1"},b:{total_ns:"7"}};return cpuCmpValues(n,[2,2],[true,true],root).slice(3,5);})()`);
  assert.deepEqual(zero,[null,null]);
  const counterbalance = await evalJs(`(()=>{const root={a:{total_ns:"9"},b:{total_ns:"11"}},n={a:{total_ns:"1"},b:{total_ns:"7"}};return cpuCmpValues(n,[2,2],[true,true],root).slice(3,5);})()`);
  assert.deepEqual(counterbalance,[300,300]);
  await click('#cpuSwapCompare');
  await check("swap keeps ranges with their captures",'document.querySelector("#cpuCompareSideA [data-frame-field=count]").value==="8" && document.querySelector("#cpuCompareSideB [data-frame-field=count]").value==="4" && !!document.querySelector(".cpu-compare-tree tr[data-row]")');
  const swapped=await evalJs('[...document.querySelectorAll(".cpu-compare-tree tr[data-row] td")].slice(1,4).map(c=>c.innerText)');
  if(original.slice(0,3).every(x=>x!=="—")) original.slice(0,3).forEach((x,i)=>assert.equal(+x+ +swapped[i],0));
  await click('.cpu-compare-tree [data-sort="1"]');
  await check("tree numeric column sortable",`document.querySelector('.cpu-compare-tree [data-sort="1"]').parentElement.getAttribute("aria-sort")==="ascending"`);
  await traceMarkers(evalJs);
  await click('#cpuCompareTabs [data-view=flame]');
  await check("one aligned A/B flame canvas with both rollups", 'document.querySelectorAll("#cpuCompareCallView canvas").length===1 && document.querySelector("#cvCompareFlame")?.dataset.compareGraph==="unified" && Number(document.querySelector("#cvCompareFlame")?.dataset.pathSlots)>1');
  await evalJs(`(()=>{const c=document.querySelector("#cvCompareFlame"),r=c.getBoundingClientRect();c.dispatchEvent(new MouseEvent("click",{clientX:r.left+7,clientY:r.top+42,bubbles:true}));})()`);
  await check("a unified flame node opens the two-series marker chart", '!!document.querySelector("#cvCompareMarker")');
  const markerUrls=requests.filter(r=>r.url.includes("marker_name=")).slice(-2);
  const samples=await Promise.all(markerUrls.map(r=>fetchJson(r.url)));
  const series=samples.map(s=>s.points).sort((a,b)=>b.length-a.length);
  assert.deepEqual(series.map(s=>s.length),[8,4]);
  await checkMarkerPlot(evalJs,series);
  const costs=await Promise.all(markerUrls.map(async r=>{
    const url=new URL(r.url);
    url.searchParams.delete("marker_name");url.searchParams.delete("category_name");
    const {tree,frames}=await fetchJson(url);
    return {total:Number(tree.total_ns),frames};
  }));
  costs.sort((a,b)=>b.frames-a.frames);
  for(const mode of ["total","mean"]){
    const fraction=await evalJs(`(()=>{
      const s=document.querySelector("#cpuCompareScale");
      s.value=${js(mode)};s.dispatchEvent(new Event("change"));
      const c=document.querySelector("#cvCompareFlame");
      const g=c.getContext("2d"),px=g.getImageData(0,9,c.width,1).data;
      let a=0,b=0;
      for(let j=0;j<px.length;j+=4){
        if(px[j]===96&&px[j+2]===250)a++;
        if(px[j]===251&&px[j+2]===60)b++;
      }
      return a/(a+b);
    })()`);
    const [a,b]=costs.map(c=>mode==="total"?c.total:c.total/c.frames);
    assert.ok(Math.abs(fraction-a/(a+b))<.003);
    console.log("PASS painted root A fraction",mode,fraction,"expected",a/(a+b));
  }
  await evalJs('document.querySelector("#cpuCompareCallView").closest(".panel").scrollIntoView({block:"start"})');
  await shot("cpu-compare-unified-flame.png");
  // Explicitly synthetic edge cases, independent of the two real RAWs.
  const edge=await evalJs(`(()=>{
    const c=document.createElement("canvas");
    c.id="cvCompareMarker";c.height=248;
    const render=(a,b)=>{
      mountCpuCompareMarker(c,[a,b].map(s=>s.map(self_ms=>({self_ms}))),["#60a5fa","#fb923c"],()=>{});
      return structuredClone(markerLog);
    };
    return [render([0,null,2],[null]),render([1,1,1],[1])];
  })()`);
  assert.ok(edge[0].labels.some(([text])=>text.includes("1.000 ms")));
  assert.equal(edge[0].lines.some(l=>l.color==="#fb923c"),false);
  const meanLines=edge[1].lines.filter(l=>l.path[0][1]>46&&l.color!=="#090e1a");
  assert.equal(meanLines.length,2);
  assert.equal(meanLines[0].path[0][1],meanLines[1].path[0][1]);
  assert.ok(meanLines[1].path[1][0]-meanLines[1].path[0][0]<24);
  console.log("PASS synthetic missing, zero, equal and one-frame means");

  await evalJs(`(()=>{let s=document.querySelector("#cpuCompareDirection");s.value="1";s.dispatchEvent(new Event("change"));})()`);
  await check("inverted state can be selected",'STATE.raw.compareUi.inverted===true');
  await click('#cpuCompareTabs [data-view=tree]');
  await check("tree switches back without resetting direction",'!!document.querySelector(".cpu-compare-tree tr[data-row]") && document.querySelector("#cpuCompareDirection").value==="1"');
  await click('.cpu-compare-tree tr[data-row="1"] td');
  await check("paired marker axes have labeled ticks and both means", 'Number(document.querySelector("#cvCompareMarker")?.dataset.xTicks)>=3 && Number(document.querySelector("#cvCompareMarker")?.dataset.yTicks)===5 && document.querySelector("#cvCompareMarker")?.dataset.meanSeries==="2"');
  await evalJs('document.querySelector("#cpuCompareMarker").scrollIntoView({block:"center"})');
  await shot("cpu-compare-marker-ticks-means.png");
  await evalJs(`(()=>{let c=document.querySelector("#cvCompareMarker"), b=c.getBoundingClientRect();c.dispatchEvent(new MouseEvent("contextmenu",{ bubbles:true,cancelable:true,clientX:b.left+45 }));})()`);
  await check("right click offers both real frame targets",'document.querySelectorAll("#cpuCompareMarkerMenu button").length===2');
  const targetFrame=await evalJs('+document.querySelector("#cpuCompareMarkerMenu button").innerText.split("#")[1]');
  await shot("cpu-compare-tree.png");
  await click('#cpuCompareMarkerMenu button');
  await check("marker menu opens exact swapped capture and frame",`STATE.raw.view==="analyze" && STATE.raw.activeId===${js(b.artifact_id)} && STATE.raw.focusFrame===${targetFrame} && !!document.querySelector("#cvFrameTimeline")`);
  await evalJs('returnCpu()');
  await check("return restores comparison state",'STATE.raw.view==="compare" && !!document.querySelector("#cvCompareMarker") && document.querySelector("#cpuCompareDirection").value==="1" && document.querySelector("#cpuCompareSideA [data-frame-field=count]").value==="8"');
  await click('#cpuCompareTabs [data-view=flame]');
  await shot("cpu-compare-flame.png");
  assert.deepEqual(errors,[]);
  console.log('PASS no browser exceptions');
} finally {
  try { await fetch(new URL('/json/close/'+target.id,cdp)); } catch (_) {}
  ws.close();
}
