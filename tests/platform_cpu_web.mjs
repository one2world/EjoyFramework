import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {runInNewContext} from "node:vm";
const asset=name=>readFileSync(new URL("../crates/server/assets/"+name+".js",import.meta.url),"utf8");
const app=asset("app");
const code=asset("platform_cpu")+"\n"+app.slice(app.indexOf("function esc("),app.indexOf("function fmtBytes("))+
  app.slice(app.indexOf("function syncHash("),app.indexOf("async function refreshFormatArtifacts"))+
  app.slice(app.indexOf("function applyHashToState"),app.indexOf("let routeEventToken"));
const location={hash:""},STATE={},save=(_,__,hash)=>location.hash=hash;
const api=runInNewContext(code+";({platformCpu,platformGroup,syncHash,applyHashToState})",
  {STATE,location,history:{pushState:save,replaceState:save},URLSearchParams,t:x=>x});
for(const [key,config] of Object.entries(api.platformCpu)){
  test(key+" report selection survives hash restore",()=>{
    STATE.module=key;
    const filters={[config.thread]:"42",start_ns:"123456789012345678",end_ns:"123456789012345679"};
    STATE[key]={cpuSource:key,view:"report",activeId:"a".repeat(32),filters};
    api.syncHash();
    STATE[key]={cpuSource:key};
    assert.ok(api.applyHashToState());
    assert.equal(STATE[key].view,"report");
    assert.deepEqual({...STATE[key].filters},filters);
    assert.equal(STATE[key].activeId,"a".repeat(32));
  });
}
test("sample symbol and schedule labels are escaped and unknown times stay unknown",()=>{
  const sample=api.platformGroup({paths:[{leaf_first:[{symbol:"<script>"}]}]},false);
  assert.match(sample,/&lt;script&gt;/);
  const sched=api.platformGroup({states_ns:{"<unknown>":0},running_ns:null},true);
  assert.match(sched,/&lt;unknown&gt;/);
  assert.match(sched,/<td>—<\/td>/);
});
