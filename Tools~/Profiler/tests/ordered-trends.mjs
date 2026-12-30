import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import assert from 'node:assert/strict';
import test from 'node:test';
function extract(file,start,end){
  const source=readFileSync(new URL('../crates/server/assets/'+file+'.js',import.meta.url),'utf8');
  return source.slice(source.indexOf(start),source.indexOf(end,source.indexOf(start)));
}
const ctx={t:(z,en)=>en,esc:String,fmtBytes:String,fmtSignedBytes:String,androidName:String,
  nativeTime:r=>Date.parse(r.captured),omDelta:String,omFinite:Number.isFinite,omMetricValue:(_,v)=>String(v),omTotal:a=>a.metrics[0],
  cpuMetricNumber:Number.isFinite,cpuMetricLabel:m=>m.label,cpuSeriesKey:m=>m.id,cpuFmt:String,
  mountTrendOrder(){},document:{createElement(){return {querySelectorAll:()=>[],dataset:{},appendChild(child){this.innerHTML+=child.innerHTML;}}}},
  cpuNavigation:{trendExcluded:[]},visibleCpuRecords:a=>a,omNav:{}};
const api=runInNewContext([
  extract('app','function matchesCapture','function captureScope'),
  extract('app','function snapMetricLabel','function mountSnapTrends'),
  extract('app','function renderCpuTrend(','async function renderRawWorkspace'),
  extract('app','function omRenderTrend','function omHealthValue'),
  extract('memgraph','function stackTrendSeries','function stackTrend('),
  '({archiveTrendPlot,stackTrendSeries,renderCpuTrend,omRenderTrend})'
].join('\n'),ctx);
const rows=[3,1,2].map((x,i)=>({artifact_id:String(x),blob_available:true,scene:'s'+i,platform:i?'Android':'iOS',captured_at_utc:'2026-01-0'+x,metrics:[{id:'fps',label:'FPS',stat:'mean',unit:'FPS',value:x,budget:5,op:'gte'}]}));
for(const name of ['renderCpuTrend','omRenderTrend'])test(name+' one chart across scenes and missing device metadata',()=>{
  ctx.getCpuRecords=ctx.omRecords=()=>rows;
  const body={querySelector:()=>({appendChild(el){body.innerHTML+=el.innerHTML;}}),querySelectorAll:()=>[]};
  api[name](body);
  const html=body.innerHTML;
  assert.equal(html.match(/<svg /g)?.length,1);
  assert.match(html,/<header class="trend-heading"><h3 [^>]+>.*?<\/h3><div class="trend-legend">/);
  assert.doesNotMatch(html,/Mixed capture conditions|Record order/);
  assert.equal(html.match(/class="(measured|om-plot-line)"/g)?.length,2);
  assert.doesNotMatch(html,/class="(budget|om-plot-guide)"/);
  assert.deepEqual([...html.matchAll(/data-(?:artifact|om-point)="(\d)"/g)].map(m=>m[1]),['1','2','3']);
});
for(const android of [false,true])test((android?'Android':'iOS')+' builds and PIDs share one ordered axis per basis',()=>{
  const input=rows.map((r,i)=>({id:i,captured:r.captured_at_utc,build:i,model:i,run:i,pid:i,bytes:200,basis:'system_pss_map',observation:'cold_vm',system_vm:{linked:i+1}}));
  const series=api.stackTrendSeries([...input,{...input[0],basis:'other'}],android);
  assert.equal(series.length,2);
  const records=series[0];
  assert.deepEqual(Array.from(records,r=>r.id),[1,2,0]);
  assert.equal(records[0].metrics[0].value,android?2:200);
  const html=api.archiveTrendPlot(records,records[0].metrics[0].source);
  assert.equal(html.match(/om-plot-line/g).length,2);
  assert.deepEqual([...html.matchAll(/cx="(\d+)"/g)].map(m=>m[1]),['90','470','850']);
});
test('one reading remains accessible without a single-point graph',()=>{
  const html=api.archiveTrendPlot([{id:'x',metrics:[{source:'a',value:0}]}],'a');
  assert.match(html,/data-artifact="x"/);assert.doesNotMatch(html,/<svg/);
});
test('unbudgeted snapshots keep native readings without inheriting a limit',()=>{
  const html=api.archiveTrendPlot([{id:'a',metrics:[{source:'resident:Native',value:3,limit:4}]},
    {id:'b',metrics:[],measurements:{'resident:Native':9}}],'resident:Native');
  assert.match(html,/om-plot-line/);
  assert.doesNotMatch(html,/om-plot-guide|om-plot-over/);
});
test('ALT session identity and scene changes do not split the peak chart',async()=>{
  let html='';
  const plots={insertAdjacentHTML(_,s){html+=s},querySelectorAll:()=>[]};
  const host={isConnected:true,querySelector:()=>plots,querySelectorAll:()=>[]};
  const alt=runInNewContext(extract('lifetime','async function altTrend','function altLoads')+';altTrend',
    {...ctx,cpuDateLabel:()=>"Unknown capture time",archiveTrendPlot:api.archiveTrendPlot,trendByTime:(a,b)=>a.time-b.time,
      apiGet:async()=>({}),altReplay:()=>({}),altPeaks:()=>({fp:1,live:2})});
  await alt(host,rows.map(r=>({session_id:r.artifact_id,created_at_utc:r.captured_at_utc,scene_label:r.scene})));
  assert.equal(html.match(/<svg /g).length,2);
  assert.equal(html.match(/om-plot-line/g).length,4);
  assert.match(html,/<th>文件名<\/th><th>采集时间<\/th>/);
  assert.doesNotMatch(html,/创建时间 UTC/);
});
test('trend headers show the included count inline with the original return action',()=>{
  const header=runInNewContext(extract('app','function trendHeader(','function trendByTime')+';trendHeader',
    {t:zh=>zh,archiveBack:()=>'<button onclick="returnCapture()">← 返回</button>'});
  for(const [module,action,n] of [['raw','returnCpu',3],['omem','omReturn',1],['snap','returnCapture',6],['alt','returnCapture',1],['android','returnCapture',4],['native','returnCapture',0]]){
    const html=header(n,module);
    assert.match(html,/^<div class="ws-bar cpu-route-header">/);
    assert.ok(html.includes(action+'()'));
    assert.match(html,new RegExp('返回</button><strong>趋势</strong><span[^>]*>'+n+' 份采集</span></div>$'));
  }
});

test('byte charts place the actual value and applicable budget keys alongside the title',()=>{
  const html=api.archiveTrendPlot([1,2].map(value=>({metrics:[{source:'resident',value,limit:3}]})),'resident');
  const header=html.split('</header>')[0];
  assert.match(header,/Ledger resident total.*trend-legend.*Measured.*Budget 3/);
  assert.doesNotMatch(html,/Record order|Mixed capture conditions|<h4>/);
});
test('local capture ticks, file and value on hover, no import date fallback',()=>{
  const a={id:'a',filename:'test.snap',time:new Date(2026,4,2,11,37,21,345).getTime(),metrics:[{source:'resident',value:123}]};
  const b={...a,id:'b',time:a.time+12000};
  const c={...a,id:'c',time:NaN,imported_at_utc:'2025-01-01'};
  const html=api.archiveTrendPlot([a,b,c],'resident');
  assert.match(html,/>11:37:21<.*>11:37:33<.*>Unknown</s);
  assert.match(html,/File · test.snap\nCaptured · 2026-05-02 11:37:21.345\nMeasured · 123/);
  assert.doesNotMatch(html,/>#\d|2025-01/);
  assert.match(api.archiveTrendPlot([a],'resident'),/Captured · 2026-05-02 11:37:21.345/);
});
test('nearby hover and click use the same time column and nearest series after resize',()=>{
  const events={},points=[],opened=[];
  let scale=1,tip;
  const svg={querySelectorAll:()=>points,getScreenCTM:()=>({a:scale,d:scale,e:10,f:20}),
    addEventListener:(name,fn)=>events[name]=fn,style:{}};
  for(const [x,y,label] of [[40,20,'low'],[40,65,'high'],[80,20,'next']]){
    points.push({getBBox:()=>({x:x-5,y:y-5,width:10,height:10}),
      querySelector:()=>({textContent:label,remove(){}}),addEventListener(){},setAttribute(){},
      classList:{add(){},remove(){}},onclick:()=>opened.push(label)});
  }
  const bind=runInNewContext(extract('app','function bindTrendTips','function trendScope')+';bindTrendTips',
    {showTip:(_,label)=>tip=label,hideTip:()=>tip=null});
  bind({querySelectorAll:s=>s==='svg'?[svg]:[]});
  const ev={clientX:68,clientY:75,target:{closest:()=>null},detail:1};
  let stopped=0;
  events.pointerdown({...ev,stopPropagation:()=>stopped++});
  events.pointerdown({...ev,clientX:200,stopPropagation:()=>stopped++});
  assert.equal(stopped,1);
  events.pointermove(ev);assert.equal(tip,'high');events.click(ev);
  ev.clientX=72;events.pointermove(ev);assert.equal(tip,'next');events.click(ev);
  scale=2;ev.clientX=109;events.pointermove(ev);assert.equal(tip,'low');events.click(ev);
  ev.clientX=120;events.pointermove(ev);assert.equal(tip,null);events.click(ev);
  assert.deepEqual(opened,['high','next','low']);
});

test('archive and trend use identical local capture milliseconds for all six formats',()=>{
  const fields={};
  const {label,date,metadata}=runInNewContext([
    extract('app','function trendDate(','function trendSingle('),
    extract('app','const cpuDateLabel =','\n'),
    extract('app','function importMetadata(','async function submitFormatFileUpload'),
    '({label:cpuDateLabel,date:trendDate,metadata:importMetadata})'
  ].join('\n'),{URLSearchParams,t:ctx.t,document:{getElementById:id=>fields[id]}});
  for(const ext of ['raw','omem','snap','alt.json','memgraph','json']){
    const input=ext==='alt.json'?'upAltFile':['memgraph','json'].includes(ext)?'stack-import':'upFormatFiles';
    const file={name:'场景 + #1.'+ext,lastModified:Date.now()};
    fields[input+'-date-0']={value:'2026-12-22T09:14:08.245'};
    const p=metadata(file,input);
    assert.equal(p.get('filename'),file.name);
    const utc=p.get('captured_at_utc');
    assert.equal(label({captured_at_utc:utc}),'2026-12-22 09:14:08.245');
    assert.equal(label({captured_at_utc:utc}),date({time:Date.parse(utc)}).full);
    assert.equal(metadata(file,input,1).has('captured_at_utc'),false);
    assert.equal(label({created_at_utc:utc}),'Unknown capture time');
  }
});

test('consecutive stack imports consume the optional capture clock only once',()=>{
  const field={value:'2026-12-22T09:14:08.245'};
  const metadata=runInNewContext(extract('app','function importMetadata(','async function submitFormatFileUpload')+'importMetadata',
    {URLSearchParams,document:{getElementById:()=>field}});
  for(const ext of ['json','memgraph']){
    field.value='2026-12-22T09:14:08.245';
    const first=metadata({name:'first.'+ext},'stack-import');
    assert.ok(first.get('captured_at_utc'));
    const second=metadata({name:'second.'+ext},'stack-import');
    assert.equal(second.has('captured_at_utc'),false);
    assert.equal(second.get('filename'),'second.'+ext);
  }
});

test('stack times require timezone evidence and coverage rejects missing denominators',()=>{
  const {time,share}=runInNewContext(extract('memgraph','const nativeTime=','const nativeLabel=')+
    extract('memgraph','function mslShare(','function mslPercent(')+'({time:nativeTime,share:mslShare})');
  assert.ok(Number.isNaN(time({captured:'2026-12-23 01:41:34'})));
  assert.equal(time({captured:'2026-12-23 01:41:34.134 +0800'}),Date.parse('2026-12-22T17:41:34.134Z'));
  assert.equal(share(10,null),null);
  assert.equal(share(10,0),null);
  assert.equal(share(10,20),.5);
});
