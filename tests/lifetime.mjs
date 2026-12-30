import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import assert from 'node:assert/strict';
import test from 'node:test';
const {altReplay,altCancel,altLoads,altGroup,altRepresentative}=runInNewContext(
  readFileSync(new URL('../crates/server/assets/lifetime.js',import.meta.url),'utf8')+
  '\n;({altReplay,altCancel,altLoads,altGroup,altRepresentative})');
const object=(id,stack)=>({kind:'object_born',runtime_id:id,asset_type:'Mesh',load_stack:stack});
const attach=(id,aid)=>({kind:'allocation_attached',runtime_id:id,allocation_id:aid,bytes:12});
const free=aid=>({kind:'allocation_freed',allocation_id:aid});
const destroy=id=>({kind:'object_destroyed',runtime_id:id});
const trace=ps=>altReplay({events:ps.map((payload,i)=>({seq:i+1,monotonic_ms:payload.time??i+1,payload}))});
test('deduplicate bindings, detach never frees, equal timestamps ordered by seq',()=>{
  const m=trace([object('X'),object('Y'),attach('X',1),attach('Y',1),{kind:'allocation_detached'},
    destroy('X'),{...free(1),time:6}]);
  assert.deepEqual([...m.range(3,5).all],[0,12]);
  assert.deepEqual([...m.range(6,6).all],[12,0]);
  assert.deepEqual([...m.range(1,6).other],[null,null]);
  assert.equal(m.records.at(-1).o,null);
});
test('cancel only complete lifetimes and preserve nonzero changes and reused IDs',()=>{
  const m=trace([object(1),attach(1,1),destroy(1),free(1),object(1),attach(1,2),destroy(1)]);
  assert.equal(altCancel(m.records).length,1);
  assert.equal(altCancel(m.records)[0].bytes,12);
  assert.equal(altCancel(m.range(2,4).selected).length,3);
  assert.equal(altCancel(m.range(1,2).selected).length,2);
});
test('stack prefixes use one load per instance and never synthesize missing frames',()=>{
  const m=trace([object(1,['A','B']),attach(1,1),object(2,['A','C']),object(3)]);
  const groups=altGroup(altLoads(m.records),'stack').children;
  assert.equal(groups.get('A').count,2);
  assert.equal(groups.get('A').bytes,12);
  assert.equal(groups.get('A').children.size,2);
  assert.equal(groups.get('未采集完整加载栈').count,1);
});
test('longest path and cycle compression are deterministic',()=>{
  const edges=[['x','t'],['a','b'],['b','c'],['c','b'],['c','t']].map(([from,to])=>({from,to}));
  const first=altRepresentative('t',edges,new Map());
  assert.equal(first.length,2);
  assert.equal(first[0],'a');
  assert.match(first[1],/环/);
  assert.deepEqual(first,altRepresentative('t',edges.reverse(),new Map()));
});
test('footprint requires exact samples, missing allocation history is not zero',()=>{
  const m=trace([{kind:'footprint_sample',process_footprint_bytes:20},{kind:'marker'}]);
  assert.deepEqual([...m.range(1,2).fp],[20,null]);
  assert.deepEqual([...m.range(1,2).all],[null,null]);
});
if(process.env.ALT_REAL) test('ChentangGuard real trace',()=>{
  const raw=JSON.parse(readFileSync(process.env.ALT_REAL)),m=altReplay(raw);
  assert.equal(raw.events.length,730);
  assert.equal(altLoads(m.records).length,64);
  assert.deepEqual([...m.range(0,m.end).all],[0,3225126]);
  const slice=m.range(1299.246,1319.992);
  assert.equal(slice.all[1]-slice.all[0],-3268);
  assert.equal(altCancel(m.records).length,116);
});
