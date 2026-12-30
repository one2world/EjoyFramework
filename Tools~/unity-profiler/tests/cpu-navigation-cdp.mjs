// Node 22+, running local Unity Profiler and a disposable Chrome with CDP enabled.
// UPROF_WEB=http://127.0.0.1:PORT UPROF_CDP=http://127.0.0.1:PORT node tests/cpu-navigation-cdp.mjs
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
assert(first, 'Fixture needs two real available captures with a shared platform/tier and FPS budgets');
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
    if (url.startsWith(web)) requests.push({ path: new URL(url).pathname, method });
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
  const oldOrder=await evalJs('localStorage.getItem("uprof.trend-chart-order.v1.cpu")');
  await evalJs('localStorage.removeItem("uprof.trend-chart-order.v1.cpu")');
  const wasCollapsed=await evalJs('document.body.classList.contains("module-sidebar-collapsed")');
  await click('#moduleNavToggle');
  await check('sidebar toggles',`document.body.classList.contains("module-sidebar-collapsed")===${!wasCollapsed}`);
  if (!wasCollapsed) await click('#moduleNavToggle');
  await click(inputFor('platform',first.platform));
  await check('platform filter persists',`cpuNavigation.filters.platform.includes(${js(first.platform)})`);
  await click(inputFor('tier',first.tier));
  await check('tier filter persists',`cpuNavigation.filters.tier.includes(${js(first.tier)})`);
  const pair = matchable.filter(a=>a.platform===first.platform&&a.tier===first.tier);
  // Focus local list on a pair without editing stored device metadata.
  const ids = await evalJs('[...document.querySelectorAll("[data-cpu-row]")].map(e=>e.dataset.cpuRow)');
  const a = pair.find(r=>ids.includes(r.artifact_id));
  const b = pair.find(r=>r.artifact_id!==a?.artifact_id&&ids.includes(r.artifact_id));
  assert(a && b, 'Fixture pair is not visible on the first filtered page');
  await click(`[data-cpu-include=${js(a.artifact_id)}]`);
  await check('manual trend exclusion',`cpuNavigation.excluded.includes(${js(a.artifact_id)})`);
  await shot('cpu-captures.png');
  await click('#cpuViewTrend');
  const point = `[data-artifact=${js(b.artifact_id)}]`;
  await check('trend respects exclusion and draws budget',`STATE.raw.view==="trend" && !!document.querySelector(${js(point)}) && !document.querySelector(${js(`[data-artifact=${js(a.artifact_id)}]`)}) && !!document.querySelector(".budget")`);
  assert(!requests.some(({path,method})=>path==='/api/cpu/deep'||path==='/api/cpu/threads'||
    path==='/api/cpu/budget'||path==='/api/compare/cpu'||method==='POST'),
    'Capture-list or trend entered raw analysis/mutation before an explicit action');
  await check('configured trend cards are visible together without a selector',`!document.querySelector("#cpuTrendMetric") && document.querySelectorAll("[data-cpu-trend-metric]").length>2 && document.querySelector("[data-cpu-trend-metric]").dataset.cpuTrendMetric==="fps"`);
  const expectedFps=b.metrics.find(m=>m.id==="fps" && m.stat==="mean");
  await check('FPS point uses budget direction and meaningful shape',`document.querySelector(${js('[data-cpu-trend-metric=fps] '+point)}).classList.contains("budget-fail")===${expectedFps.value<expectedFps.budget}`);
  await shot('cpu-trends.png');
  await evalJs(`document.querySelector(${js(point)}).dispatchEvent(new MouseEvent("click",{bubbles:true}))`);
  await check('trend point leads to original capture and metric',`STATE.raw.view==="analyze" && STATE.raw.activeId===${js(b.artifact_id)} && !!STATE.raw.navigationMetric && !!document.querySelector("#rawBody .kpis")`);
  await evalJs('returnCpu()');
  await check('detail returns to original trend',`STATE.raw.view==="trend" && !!document.querySelector(${js(point)})`);
  await evalJs(`(() => {
    for (const module of document.querySelectorAll('[data-cpu-trend-metric]')) {
      if (['fps','frame_time','health'].includes(module.dataset.cpuTrendMetric)) continue;
      const rowOnly = [...module.querySelectorAll(${js(point)})].find(el => JSON.parse(el.dataset.cpuStat)[1] === 'mean' && !!module.querySelector("line.budget"));
      if (rowOnly) {
        rowOnly.scrollIntoView({block:"center"});
        rowOnly.dispatchEvent(new MouseEvent('click', {bubbles:true}));
        return;
      }
    }
    throw Error("Fixture needs a measured module budget");
  })()`);
  await check('trend deep-dive expands and highlights its budget row',
    "document.querySelector('#cpuBudgetDetails[open] tr.cpu-metric-focus')?.getClientRects().length > 0");
  await evalJs('returnCpu()');
  await check('detail returns to the selected module trend',
    'STATE.raw.view==="trend" && !!document.querySelector("[data-cpu-trend-metric=frame_time]")');
  await evalJs('returnCpu()');
  await check('trend returns to filters and exclusions',`STATE.raw.view==="archive" && cpuNavigation.filters.platform.includes(${js(first.platform)}) && cpuNavigation.excluded.includes(${js(a.artifact_id)}) && !!document.querySelector("[data-cpu-compare]")`);
  await click(`[data-cpu-compare=${js(a.artifact_id)}]`);
  await check('first compare click selects baseline',`cpuNavigation.baseline===${js(a.artifact_id)}`);
  await click(`[data-cpu-compare=${js(b.artifact_id)}]`);
  await check('second compare click opens independent comparison','STATE.raw.view==="compare" && document.querySelector("#rawCompBox .kpi")');
  await click('#cpuSwapCompare');
  await check('swap recomputes the comparison and URL',`STATE.raw.compRight===${js(a.artifact_id)} && location.hash.includes("right="+${js(a.artifact_id)}) && document.querySelector("#rawCompBox .kpi")`);
  await shot('cpu-compare.png');
  await click('#cpuOpenB');
  await check('candidate detail links to swapped artifact',`STATE.raw.view==="analyze" && STATE.raw.activeId===${js(a.artifact_id)} && document.querySelector("#rawBody .kpis")`);
  await evalJs('returnCpu()');
  await check('candidate detail returns to swapped comparison',`STATE.raw.view==="compare" && STATE.raw.compRight===${js(a.artifact_id)} && document.querySelector("#rawCompBox .kpi")`);
  await evalJs('returnCpu()');
  await check('comparison returns to original list',`STATE.raw.view==="archive" && !!document.querySelector("#cpuViewTrend") && cpuNavigation.excluded.includes(${js(a.artifact_id)})`);
  {
    await click(`[data-cpu-include=${js(a.artifact_id)}]`);
    await click("#cpuViewTrend");
    await check("both real captures appear after re-inclusion",`STATE.raw.view==="trend" && !!document.querySelector(${js(`[data-artifact=${js(a.artifact_id)}]`)}) && !!document.querySelector(${js(`[data-artifact=${js(b.artifact_id)}]`)})`);
    if (a.health || a.metrics.some(m=>m.id==="health")) {
      const scored=a.metrics.find(m=>m.id==="health");
      if (scored?.value!=null) await check("health history has a real stored score",
        `!!document.querySelector(${js('[data-cpu-trend-metric=health] [data-artifact='+js(a.artifact_id)+']')})`);
    }
    await shot("cpu-trend-full.png");
    const beforeOrder=await evalJs('[...document.querySelectorAll("#cpuTrendPlots [data-trend-item]")].map(e=>[e.dataset.trendItem,e.querySelectorAll(".measured-point").length])');
    assert.ok(beforeOrder.length>2);
    const start=await evalJs(`(()=>{const el=document.querySelector('#cpuTrendPlots > section:last-child svg');el.scrollIntoView({block:"center",behavior:"instant"});const r=el.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2};})()`);
    await rpc('Input.dispatchMouseEvent',{type:'mouseMoved',...start});
    await rpc('Input.dispatchMouseEvent',{type:'mousePressed',...start,button:'left',buttons:1,clickCount:1});
    await rpc('Input.dispatchMouseEvent',{type:'mouseMoved',x:start.x,y:start.y-18,button:'left',buttons:1});
    await rpc('Input.dispatchMouseEvent',{type:'mouseMoved',x:start.x,y:55,button:'left',buttons:1});
    await check("drag from chart body scrolls to first card","window.scrollY===0 && !!document.querySelector('.trend-preview')");
    await shot("cpu-trend-drag.png");
    const end=await evalJs(`(()=>{const r=document.querySelector('#cpuTrendPlots > section:first-child .trend-order-handle').getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2};})()`);
    await rpc('Input.dispatchMouseEvent',{type:'mouseMoved',...end,button:'left',buttons:1});
    await rpc('Input.dispatchMouseEvent',{type:'mouseReleased',...end,button:'left',clickCount:1});
    const orderJs='[...document.querySelectorAll("#cpuTrendPlots [data-trend-item]")].map(e=>[e.dataset.trendItem,e.querySelectorAll(".measured-point").length])';
    const expected=[beforeOrder.at(-1),...beforeOrder.slice(0,-1)];
    await check("drag from last chart to top preserves every series",`JSON.stringify(${orderJs})===${js(JSON.stringify(expected))}`);
    await rpc("Page.reload");
    await check("reordered trend cards persist after reload",`JSON.stringify(${orderJs})===${js(JSON.stringify(expected))}`);
    await evalJs('window.scrollTo({top:0,behavior:"instant"})');
    await shot("cpu-trend-reordered.png");
    await evalJs(oldOrder==null?'localStorage.removeItem("uprof.trend-chart-order.v1.cpu")':`localStorage.setItem("uprof.trend-chart-order.v1.cpu",${js(oldOrder)})`);
  }
  assert.deepEqual(errors,[]);
  console.log('PASS no browser exceptions');
} finally {
  try { await fetch(new URL('/json/close/'+target.id,cdp)); } catch (_) {}
  ws.close();
}
