import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import test from 'node:test';
import assert from 'node:assert/strict';

const read=name=>readFileSync(new URL('../crates/server/assets/'+name+'.js',import.meta.url),'utf8');
const js=read('app');
const routeCode=js.slice(js.indexOf('function captureListState'),js.indexOf('async function refreshFormatArtifacts'))+
  js.slice(js.indexOf('const cpuUnknown'),js.indexOf('function cpuFilterLabel'))+
  js.slice(js.indexOf('function applyHashToState'),js.indexOf('let routeEventToken'));
function fixture(mod){
  const location={hash:''},save=(_,__,hash)=>location.hash=hash;
  const STATE={module:mod,[mod]:{}};
  const api=runInNewContext(routeCode+';({captureListState,captureScope,includeCaptures,compareCapture,applyHashToState,syncHash})',{
    STATE,URLSearchParams,location,history:{pushState:save,replaceState:save}
  });
  return {...api,location,state:STATE[mod],nav:api.captureListState(STATE[mod])};
}
const rows=Array.from({length:34},(_,i)=>({artifact_id:['a&b','c/d','三'][i]||String(i),platform:i%2?'iOS':'Android',blob_available:true}));
test('trend defaults to the entire filter across pages and keeps explicit empty selection',()=>{
  const {captureScope,includeCaptures,nav}=fixture('android');
  assert.equal(captureScope(rows,nav).included.length,34);
  nav.page=1;
  assert.equal(captureScope(rows,nav).page.length,4);
  nav.filters.platform=['iOS'];
  includeCaptures(nav,captureScope(rows,nav).filtered,false);
  assert.equal(captureScope(rows,nav).included.length,0);
  assert.equal(nav.page,0);
  nav.filters.platform=[];
  assert.equal(captureScope(rows,nav).included.length,17);
  includeCaptures(nav,rows,true);
  assert.equal(captureScope(rows,nav).included.length,34);
});
for(const mod of ['snap','alt','native','android']){
  test(mod+' baseline and trend scopes are independent and round trip in order',()=>{
    const {location,state,nav,captureScope,includeCaptures,compareCapture,applyHashToState,syncHash}=fixture(mod);
    includeCaptures(nav,[rows[1]],false);
    compareCapture(nav,null,'c/d',()=>assert.fail());
    nav.filters.platform=['Android'];
    const {baseline,included}=captureScope(rows,nav);
    assert.equal(baseline.artifact_id,'c/d');
    compareCapture(nav,baseline,'c/d',()=>assert.fail());
    compareCapture(nav,baseline,'a&b',(compLeft,compRight)=>Object.assign(state,{compLeft,compRight,view:'compare'}));
    syncHash(true);state.compLeft=state.compRight='';applyHashToState();
    assert.deepEqual([state.view,state.compLeft,state.compRight],['compare','c/d','a&b']);
    state.trendIds=included.slice(0,2).map(a=>a.artifact_id);state.view='trend';
    syncHash(true);state.trendIds=[];applyHashToState();
    assert.deepEqual([...state.trendIds],['a&b','三']);
    location.hash='#/'+mod+'/compare?left=a&right=a';applyHashToState();assert.equal(state.view,'archive');
    location.hash='#/'+mod;applyHashToState();assert.equal(state.view,'archive');
  });
}
test('ALT keeps missing and zero peaks distinct',()=>{
  const {altPeaks}=runInNewContext(read('lifetime')+';({altPeaks})');
  const m={samples:[],points:[{total:0},{total:13},{total:0}],range:()=>({all:[0,0]})};
  assert.equal(altPeaks(m).fp,null);assert.equal(altPeaks(m).live,13);
  m.samples=[{value:0}];m.gap=true;
  assert.equal(altPeaks(m).fp,0);assert.equal(altPeaks(m).live,null);
});

test('shared comparison keeps ranges with the capture and rejects self comparison',()=>{
  const source=readFileSync(new URL('../crates/server/assets/app.js',import.meta.url),'utf8');
  const {comparisonRows,changeComparison}=runInNewContext(
    source.slice(source.indexOf('function comparisonRows'),source.indexOf('function comparisonControls'))+
    '\n({comparisonRows,changeComparison})',{nativeLabel:()=> 'same time'});
  const state={compLeft:'a',compRight:'b',compFramesA:'1..3',compFramesB:'4..6'};
  assert.equal(changeComparison('raw',state,'a','a'),false);
  assert.equal(changeComparison('raw',state,'b','a'),true);
  assert.equal(state.compFramesA,'4..6');
  assert.equal(state.compFramesB,'1..3');
  changeComparison('raw',state,'c','a');
  assert.equal(state.compFramesA,'');
  assert.equal(state.compFramesB,'1..3');
  const rows=comparisonRows('android',{items:[{id:'a',basis:'map'},{id:'b',basis:'state'}]});
  assert.notEqual(rows[0][1],rows[1][1]);
  const sessions=['a','b'].map(session_id=>({session_id,original_filename:'same file'}));
  const alt=comparisonRows('alt',{sessions});
  assert.notEqual(alt[0][1],alt[1][1]);
});

test('capture labels preserve punctuation across HTML and JSON encoding',()=>{
  const eventValue=runInNewContext(js.slice(js.indexOf('function eventValue'),js.indexOf('function fmtBytes'))+'\neventValue');
  const label="组 'A' & \"B\" <测试>\\\n";
  const encoded=eventValue(label);
  assert.doesNotMatch(encoded, /["'<>]/);
  const entities={'&amp;':'&','&quot;':'"','&#39;':"'",'&lt;':'<','&gt;':'>'};
  assert.equal(JSON.parse(encoded.replace(/&(?:amp|quot|#39|lt|gt);/g,key=>entities[key])),label);
});
