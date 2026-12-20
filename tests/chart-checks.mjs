import assert from "node:assert/strict";

// Observe the actual canvas commands, outside the app's own dataset counters.
export async function traceMarkers(evaluate) {
  await evaluate(`(()=>{
    const proto=CanvasRenderingContext2D.prototype;
    const log=window.markerLog={};
    for(const method of ["clearRect","fillText","moveTo","lineTo","stroke"]){
      const original=proto[method];
      proto[method]=function(...args){
        if(["cvMarkerSeries","cvCompareMarker"].includes(this.canvas.id)){
          if(method==="clearRect")Object.assign(log,{labels:[],lines:[],path:[]});
          if(method==="fillText")log.labels.push(args);
          if(method==="moveTo")log.path=[args];
          if(method==="lineTo")log.path.push(args);
          if(method==="stroke"&&this.getLineDash().length&&log.path.length===2)
            log.lines.push({path:log.path,color:this.strokeStyle});
        }
        return original.apply(this,args);
      };
    }
  })()`);
}

export async function checkMarkerPlot(evaluate, series, single=false) {
  const {labels,lines}=await evaluate("window.markerLog");
  const ticks=labels.filter(([text,,y])=>y>labels.find(([v])=>v==="0")[2]&&/^#?\d+$/.test(text)&&text!=="0");
  const first=labels.find(([text])=>text==="0");
  const top=labels.filter(([text,x])=>x===first[1]&&Number(text)>0).at(-1);
  assert.ok(top&&labels.some(([text])=>text==="ms"));
  const count=Math.max(...series.map(s=>s.length));
  const frame=i=>single?"#"+series[0][i].frame_index:String(i+1);
  const left=ticks.find(([text])=>text===frame(0))[1];
  const right=ticks.find(([text])=>text===frame(count-1))[1];
  assert.ok(right>left);
  series.forEach((points,i)=>{
    const values=points.map(p=>p.self_ms).filter(Number.isFinite);
    const mean=values.reduce((a,b)=>a+b,0)/values.length;
    const y=first[2]+mean/Number(top[0])*(top[2]-first[2]);
    const x=left+(right-left)*(points.length-1)/(count-1);
    const color=single?"#fbbf24":["#60a5fa","#fb923c"][i];
    assert.ok(lines.some(({path:[[x0,y0],[x1,y1]],color:c})=>c===color&&
      Math.abs(x0-left)<.1&&Math.abs(x1-x)<.1&&Math.abs(y0-y)<.1&&y0===y1));
    console.log("PASS plotted mean",color,mean,"ms over",values.length,"samples at",y,"px");
  });
}
