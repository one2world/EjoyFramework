import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {runInNewContext} from 'node:vm';

const js=readFileSync(new URL('../crates/server/assets/memgraph.js',import.meta.url),'utf8');
const build=runInNewContext(js.slice(js.indexOf('function vmSortedRows('),js.indexOf('function androidVmDetails('))+'vmSortedRows');
const sum=rows=>rows.reduce((n,r)=>n+r.pss,0);
function model(data,intervals){
  const perVma=new Map();
  data.links.forEach(([id],i)=>{
    if(!perVma.has(id))perVma.set(id,[]);
    perVma.get(id).push(i);
  });
  return (ids,asc=false)=>build(ids??intervals.map((_,i)=>i),0,data,intervals,{key:'pss',asc},perVma,!!ids,()=>!ids);
}
test('one file, multiple VMAs, split charges, single charge and uncharged mapping',()=>{
  const data={vmas:[['0','10','/a','rw','01:02','3','0',7],['10','20','/a','rw','01:02','3','10',2],['20','30','','rw','00:00','0','0',0]],links:[[0],[0],[1]]};
  const view=model(data,[[[],0,4,3],[[],4,10,4],[[],10,20,2]]);
  const roots=view(),[first,second]=roots[0].children;
  assert.equal(sum(roots),9);
  assert.equal(sum(first.children),7);
  assert.equal(first.children[0].pss,4);
  assert.equal(second.x,2);
  assert.equal(second.children,undefined);
  assert.equal(roots[1].count,0);
  assert.equal(view(null,true)[1].children[1].children[0].pss,3);
  const scoped=view([0]);
  assert.equal(sum(scoped),3);
  assert.equal(scoped[0].children[0].v[7],7);
  assert.equal(scoped[0].children[0].children.length,1);
  assert.equal(sum(view([])),0);
  data.vmas[0][7]=8;
  assert.equal(sum(view()),10);
});
if(process.argv[2])test('archive conserves raw PSS and retains every interval once',()=>{
  const read=ext=>JSON.parse(readFileSync(process.argv[2]+ext));
  const d=read('.vm-detail'),r=read('.json').vm_intervals,view=model(d,r);
  const roots=view(),rows=roots.flatMap(x=>x.file?x.children:[x]);
  assert.equal(rows.length,d.vmas.length);
  assert.equal(sum(roots),d.vmas.reduce((n,v)=>n+v[7],0));
  const ids=rows.flatMap(x=>x.children?x.children.map(c=>c.x):x.count?[x.x]:[]);
  assert.equal(new Set(ids).size,r.length);
  assert.equal(ids.length,r.length);
  for(const x of rows)assert.equal(x.pss,x.subtotal);
  const big=rows.find(x=>x.count>1);
  assert.equal(sum(view([big.children[0].x])),big.children[0].pss);
  console.log(rows.length,ids.length,sum(roots),big.count,big.pss,big.children[0].pss);
});
