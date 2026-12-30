// Pure transformations only. No browser, capture files, or server required.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {runInNewContext} from "node:vm";
import test from "node:test";

const js=readFileSync(new URL("../crates/server/assets/app.js",import.meta.url),"utf8");
const block=(a,b)=>js.slice(js.indexOf("function "+a+"("),js.indexOf("function "+b+"("));
const {snapTrendPlot,snapJoinPaths,snapNativeDiff}=runInNewContext(
  block("snapMetricLabel","mountSnapTrends")+block("snapJoinPaths","snapDiffViews")+
  "({snapTrendPlot,snapJoinPaths,snapNativeDiff})",
  {t:(_,en)=>en,esc:String,fmtBytes:String,fmtSignedBytes:String,snapRefLabels:()=>({})});

test("missing trend observations break segments and mismatched limits suppress the guide",()=>{
  const point=(value,limit=10)=>({time:0,metrics:[{source:"resident",value,limit,status:value>limit?"fail":"pass"}]});
  const svg=snapTrendPlot([point(7),point(null),point(11),point(8)],"resident");
  for(const key of ["om-plot-line","om-plot-guide","om-plot-over"])
    assert.equal(svg.split(key).length-1,1);
  assert.doesNotMatch(snapTrendPlot([point(7),point(8,12)],"resident"),/om-plot-guide/);
});

test("path match keeps distinct instances and excludes descendants from Self",()=>{
  const node=(parent,label,total,self_bytes,ids)=>({parent,label,total,self_bytes,kind:"managed",
    count:ids.length,objects:ids.map(id=>({id,name:"same"}))});
  const a=[node(null,"Root",8,0,[]),node(0,"T",8,5,[1,2]),node(1,"T",3,3,[3])];
  const b=[node(null,"Root",9,0,[]),node(0,"T",9,9,[1])];
  const [,t,child]=snapJoinPaths([a,b],true);
  assert.deepEqual([...t.own],[5,9]);
  assert.deepEqual([...t.sub],[3,0]);
  assert.deepEqual(Array.from(t.objects,o=>[o.side,o.id]),[[0,1],[0,2],[1,1]]);
  assert.equal(child.delta_bytes,-3);
  assert.equal(snapJoinPaths([b,a],true)[1].delta_bytes,-t.delta_bytes);
});

test("summary coverage never invents allocation rows or pairs local IDs",()=>{
  const data=(mode,...values)=>({mode,groups:values.map(bytes=>({name:"X",bytes}))});
  const rows=snapNativeDiff([data("allocators",4),data("allocators",7)]);
  assert.deepEqual([...rows[0].total],[4,7]);
  assert.equal(rows[0].objects.length,0);
  assert.equal(rows[0].summary,true);
  for(const groups of [[data("roots",2),data("roots",2)],
    [data("allocators",1,2),data("allocators",4)]]){
    const result=snapNativeDiff(groups);
    assert.equal(result.length,groups.flatMap(d=>d.groups).length);
    assert.ok(result.every(r=>r.total.includes(null)));
  }
});
