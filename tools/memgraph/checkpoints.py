"""Controlled Dev App checkpoints. No shell expressions or user-selectable commands."""
import hashlib
import json
import os
import re
import subprocess
import sys
import uuid
from datetime import datetime, timezone
from pathlib import Path

from vm_coverage import read_smaps

def parse_smaps(text):
    rows=[]
    for (lo,hi),v in read_smaps(text).items():
        rows.append(dict(start=hex(lo),end=hex(hi),offset=hex(v["offset"]),inode=v["inode"],
                         path=v["name"],permissions=v["perm"],device="%02x:%02x"%v["dev"],
                         rss_kb=v["Rss"],pss_kb=v["Pss"],size_kb=(hi-lo)//1024))
    if [r["size_kb"] for r in rows]!=[int(x) for x in re.findall(r"^Size:\s+(\d+) kB",text,re.M)]:
        raise ValueError("invalid VMA sizes")
    return rows

PACKAGE="dev.unityprofiler.probe"
KINDS=("requested","anon","file","gpu")


def verify(ok, message):
    if not ok:
        raise ValueError(message)


def tree(entries, build, project):
    rows, edges = [], {}
    def add(parent, symbol, line):
        i = len(rows)
        rows.append(dict(parent=parent,symbol=symbol,module=project,named=line>0,
                         uuid=build,offset=str(line) if line>0 else None,
                         bytes=0,count=0,self_bytes=0,self_count=0))
        return i
    add(None,"Root",0)
    for e in entries:
        i=0
        for f in reversed(e["frames"] or [dict(symbol="缺栈 · 采集缺陷",line=0)]):
            key=(i,f["symbol"],f["line"])
            if key not in edges:
                edges[key]=add(*key)
            i=edges[key]
        rows[i]["self_bytes"]+=e["bytes"]
        rows[i]["self_count"]+=1
    for r in reversed(rows):
        for k in ("bytes","count"):
            r[k]+=r["self_"+k]
            if r["parent"] is not None:
                rows[r["parent"]][k]+=r[k]
    return rows


def replay(doc):
    verify(all(doc.get(k) for k in ("serial","session","package","build","pid","model","process_start_ticks","points")),"missing run identity")
    verify(re.fullmatch("[a-f0-9]{64}",doc["build"]),"expected APK digest")
    identity=[doc[k] for k in ("serial","session","package","build","pid","model","process_start_ticks")]
    run=hashlib.sha256(json.dumps(identity).encode()).hexdigest()
    events=doc["events"]
    verify(doc["points"][0]["seq"]==0 and doc["points"][-1]["seq"]==len(events),"incomplete checkpoint window")
    live, seen, seq, last, missing, previous={},set(),0,0,[],None
    baseline=None
    for p in doc["points"]:
        at=datetime.fromisoformat(p["captured"].replace("Z","+00:00"))
        verify(at.tzinfo and (previous is None or at>=previous),"clock invalid")
        previous=at
        verify(p["id"] and p["id"] not in seen and seq<=p["seq"]<=len(events) and last<=p["begin"]<=p["end"],"checkpoint order")
        seen.add(p["id"])
        while seq<p["seq"]:
            e=events[seq]
            seq+=1
            verify(last<=e["ts"]<=p["begin"],"event during snapshot or out of sequence")
            last=e["ts"]
            k,a,n=e["kind"],e["addr"],e["bytes"]
            verify(k in KINDS and type(n) is int and n>0 and type(a) is int and a>0,"invalid allocation")
            verify(isinstance(e["frames"],list) and len(e["frames"])<=256,"bad stack")
            for f in e["frames"]:
                verify(isinstance(f["symbol"],str) and f["symbol"] and type(f["line"]) is int,"invalid frame")
            if not e["frames"]:
                missing.append(dict(seq=seq,kind=k,bytes=n,op=e["op"]))
            if e["op"]=="add":
                verify((k,a) not in live,"duplicate allocation")
                if k in ("file","anon"):
                    verify(not any(j in ("file","anon") and b<a+n and a<b+v["bytes"] for (j,b),v in live.items()),"overlapping mappings")
                live[k,a]=e
            else:
                verify(e["op"]=="remove" and (k,a) in live and live[k,a]["bytes"]==n and live[k,a]["inode"]==e["inode"],"unmatched release")
                del live[k,a]
        last=p["end"]
        rows=parse_smaps(p["smaps"])
        end=0
        for m in rows:
            a,b=int(m["start"],16),int(m["end"],16)
            verify(a>=end and b-a==m["size_kb"]*1024 and 0<=m["pss_kb"]<=m["rss_kb"]<=m["size_kb"],"invalid VMA")
            end=b
        if baseline is None:
            baseline={(m["start"],m["end"],m["device"],m["inode"],m["offset"],m["path"]) for m in rows}
        total=sum(m["rss_kb"]*1024 for m in rows)
        pss=sum(m["pss_kb"]*1024 for m in rows)
        matched=0
        sizes={k:0 for k in KINDS}
        links=[]
        for (k,a),e in live.items():
            size=e["bytes"]
            sizes[k]+=size
            if k=="gpu":
                continue
            v=next((m for m in rows if int(m["start"],16)<=a<int(m["end"],16)),None)
            exact=(v and k!="requested" and int(v["start"],16)==a and int(v["end"],16)==a+size and
                   v["inode"]==e["inode"] and int(v["offset"],16)==0 and
                   ((k=="file" and e["inode"]>0) or (k=="anon" and not e["inode"])))
            amount=v["rss_kb"]*1024 if exact else None
            matched+=amount or 0
            links.append(dict(kind=k,addr=hex(a),bytes=size,rss=amount,
                              note="独占区间与映射身份一致" if exact else "子分配不拆分 VMA" if k=="requested" else "区间或文件身份不唯一"))
        for m in rows:
            m["baseline_match"]=(m["start"],m["end"],m["device"],m["inode"],m["offset"],m["path"]) in baseline
        meta=dict(platform="Android",schema=1,root=0,project=doc["package"],model=doc["model"],build=doc["build"],
                  run=run,pid=doc["pid"],start_ticks=doc["process_start_ticks"],captured=p["captured"],checkpoint=p["id"],
                  observation="checkpoint",source=doc["format"],sampling="instrumented",rss=total,pss=pss,
                  timing=dict(mode="instrumentation",requested=doc.get("collector_requested"),
                              baseline_ns=doc["points"][0]["begin"],first_event_ns=events[0]["ts"] if events else None),
                  balance=dict(sizes=sizes,links=links,matched=matched,residual=total-matched,missing=list(missing),
                               begin=p["begin"],end=p["end"],seq=seq),
                  confidence="开发版指定调用点 · 仅记录已埋点操作 · 驱动驻留未知")
        yield dict(meta,basis="smaps",domain="VMA",vmas=rows,memory_info=dict(stats=p.get("stats")))
        for k in KINDS:
            if not any(e["kind"]==k for e in events):
                continue
            subset=[e for (j,_),e in live.items() if j==k]
            nodes=tree(subset,doc["build"],doc["package"])
            yield dict(meta,basis=k,domain="dev."+k,nodes=nodes,invert=False,
                       no_stack_malloc_count=sum(m["kind"]==k for m in missing),no_stack_vm_count=0)


def targets(root, devices=None, warnings=None):
    path=root/"android-devices.json"
    if not path.exists():
        return []
    if devices is None:
        devices=subprocess.check_output(["adb","devices"],timeout=8,text=True).splitlines()
    entries=json.loads(path.read_text())
    verify(isinstance(entries,list),"Android 设备配置应为数组")
    valid=[t for t in entries if isinstance(t,dict) and all(isinstance(v,str) for v in t.values()) and (set(t)=={"serial","build"} or
            (set(t)=={"serial","build","package"} and re.fullmatch(r"[a-zA-Z][a-zA-Z0-9_]*(?:[.][a-zA-Z0-9_]+)+",t["package"]))) and
            re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:-]{0,100}",t["serial"]) and
            re.fullmatch("[a-f0-9]{64}",t["build"])]
    if warnings is not None and len(valid)!=len(entries):
        warnings.append("已忽略无效 Android 设备配置项")
    return [t for t in valid if t["serial"]+"\tdevice" in devices]


def collect(root,target):
    verify(target in targets(root),"设备未授权或未连接")
    def adb(*args):
        return subprocess.check_output(["adb","-s",target["serial"],"exec-out",*args],timeout=60)
    path=adb("pm","path",PACKAGE).decode().strip()
    verify(re.fullmatch(r"package:/data/app/[A-Za-z0-9._=/~+-]+/base.apk",path),"未找到独立测试 APK")
    verify(hashlib.sha256(adb("cat",path[8:])).hexdigest()==target["build"],"测试 APK 与授权摘要不符")
    token=uuid.uuid4().hex
    launched=datetime.now(timezone.utc).isoformat()
    result=adb("am","instrument","-w","-e","token",token,PACKAGE+"/.Probe")
    verify(("ok="+token).encode() in result,"测试未完成，检查测试 App 日志")
    doc=json.loads(adb("run-as",PACKAGE,"cat","files/up-checkpoints.json"))
    verify(doc["session"]==token and doc["package"]==PACKAGE,"stale run")
    return dict(doc,collector_requested=launched,**target)


def sampled_tree(raw):
    """Use the upstream caller tree as-is. Its export has no per-frame counts."""
    verify(raw["metric"]=="sampled_estimated_unreleased_malloc_bytes","unexpected metric")
    rows=[]
    pending=[(None,raw["tree"])]
    while pending:
        parent,t=pending.pop()
        f=t["frame"] or {}
        name=f.get("function")
        offset=f.get("rel_pc")
        size=t["inclusive_live_estimate_bytes"]
        own=t["exclusive_live_estimate_bytes"]
        verify(type(size) is int and type(own) is int and 0<=own<=size<2**63 and
               size==own+sum(k["inclusive_live_estimate_bytes"] for k in t["children"]),"sampled tree mismatch")
        pending.extend((len(rows),k) for k in reversed(t["children"]))
        rows.append(dict(parent=parent,symbol=name or ("Root" if parent is None else "无符号"),
                         named=bool(name and not re.match(r"^(0x|!!!|ERROR |\[unknown)",name)),module=f.get("module"),
                         uuid=f.get("build_id") or None,offset=hex(offset) if isinstance(offset,int) else None,
                         bytes=size,self_bytes=own,count=0,self_count=0))
    lost=raw["unresolved_stack_estimate_bytes"]
    verify(type(lost) is int and lost>=0 and rows[0]["bytes"]==raw["resolved_stack_estimate_bytes"]
           and rows[0]["bytes"]+lost==raw["total_live_estimate_bytes"],"profile mismatch")
    context=raw.get("observation_context",{})
    identity=[context.get(k) for k in ("serial","package","process_start_ticks","build","model")]+[raw["pid"]]
    run=hashlib.sha256(json.dumps(identity).encode()).hexdigest() if all(identity) else None
    # Match independent smaps snapshots only by the complete process identity
    # and the exact timestamps recorded by this collector.
    process=[context.get("serial"),context.get("package"),raw["pid"],context.get("process_start_ticks")]
    snapshots=hashlib.sha256(json.dumps(process).encode()).hexdigest() if all(process) else None
    from startup import stack_coverage
    startup=context.get("startup")
    if startup:
        from startup import verify_packets
        verify_packets(startup["packets"])
        verify(startup["trace_sha256"]==raw["trace_sha256"] and startup["early"]["pid"]==raw["pid"]
               and startup["early"]["process_start_ticks"]==context["process_start_ticks"],"启动证据不匹配")
    return dict(coverage=stack_coverage(rows),snapshot_run=snapshots,start_ticks=context.get("process_start_ticks"),
                platform="Android",schema=1,root=0,project=context.get("package"),model=context.get("model"),
                build=context.get("build"),pid=raw["pid"],run=run,captured=context.get("captured"),
                timing=dict(mode="cold" if startup else "attached",startup=startup,before=context.get("before"),after=context.get("after"),requested=context.get("requested"),
                            first_dump_ns=raw.get("first_dump_ns"),last_dump_ns=raw.get("last_dump_ns")),
                source=raw["source"],
                **{k:raw[k] for k in ("invert","source_direction","direction","capture_parameters","export_options") if k in raw},
                domain="libc.malloc",basis="sampled_live",sampling="heapprofd_sampled",
                observation=(("cold" if startup else "attach")+f"_{context['seconds']}s_{context['interval']}B" if "seconds" in context and "interval" in context else ("cold_25s_64k" if startup else "interval")),nodes=rows,frame_counts=False,trace_digest=raw["trace_sha256"],
                estimate_count=raw["total_live_estimate_count"],unattributed=lost,
                confidence="heapprofd 采样估算 · 仅本次观测窗口内仍存活的 malloc · 不含映射、GPU 和既有分配")


def sample_app(root,target,folder,*,cold,seconds,interval):
    """Existing android-tools capture, verified debug targets only, no force-stop."""
    from android_tools.memory.snapshot import snapshot
    from android_tools.profiling.perfetto import android_perfetto_capture, android_native_allocation_calltree
    from import_android import archive, save_original
    verify(target in targets(root),"未授权的开发版目标")
    serial,package=target["serial"],target["package"]
    local=Path.home()/".local/share/perfetto/prebuilts"
    if not os.environ.get("ANDROID_TOOLS_TRACE_PROCESSOR"):
        binaries=sorted(local.glob("trace_processor_shell-*"),key=lambda f:f.stat().st_mtime)
        verify(binaries,"缺少本机 Trace Processor")
        os.environ["ANDROID_TOOLS_TRACE_PROCESSOR"]=str(binaries[-1])
    def read(*args):
        return subprocess.check_output(["adb","-s",serial,"exec-out",*args],timeout=30)
    paths=read("pm","path",package).decode().splitlines()
    verify(len(paths)==1 and re.fullmatch(r"package:/data/app/[A-Za-z0-9._=/~+-]+/base.apk",paths[0]),"仅支持独立开发 APK")
    result=read("sha256sum",paths[0][8:]).decode().split()
    verify(result and result[0]==target["build"],"APK 构建不匹配")
    verify(read("run-as",package,"id","-u").strip().isdigit(),"需要已授权可调试 App")
    def revalidate():
        verify(target in targets(root) and read("pm","path",package).decode().splitlines()==paths
               and read("sha256sum",paths[0][8:]).decode().split()[0]==target["build"]
               and read("run-as",package,"id","-u").strip().isdigit(), "采集前应用或授权已变化")
    def save(name,doc):
        f=folder/name
        f.write_text(json.dumps(doc))
        return archive(f,root/"memgraphs")
    startup=None
    if cold:
        from startup import cold_capture
        before,after,startup=cold_capture(serial,package,folder,root/"memgraphs",save,seconds,interval,revalidate)
        trace=folder/"app.pftrace"
        start=startup["requested"]
        finished=after["captured_at"]
    else:
        before=snapshot(serial,package)
        verify(before["process_start_ticks"] and before.get("raw_smaps"),"缺少基线 smaps 或启动标识")
        save("before.json",before)
        trace=folder/"app.pftrace"
        start=datetime.now(timezone.utc).isoformat()
        revalidate()
        response=android_perfetto_capture(serial,package,str(trace),mode="native",duration_seconds=seconds,
                                          sampling_interval_bytes=interval,dump_interval_ms=5000,restart_app=False)
        finished=datetime.now(timezone.utc).isoformat()
        if trace.exists():
            save_original(trace,root/"memgraphs")
        verify(response.get("ok"),response.get("error") or "Perfetto 采集失败")
        capture=response["data"]
        verify(capture["process_lifetime_verified"] and capture["pid"]==before["pid"]
               and capture["process_start_ticks"]==before["process_start_ticks"],"采集期间进程身份变化")
        after=snapshot(serial,package,before["pid"])
        verify(after.get("raw_smaps") and after["process_start_ticks"]==before["process_start_ticks"],"结束检查点不匹配")
        save("after.json",after)
    out=folder/"tree.json"
    result=android_native_allocation_calltree(str(trace),str(out),pid=before["pid"])
    verify(result.get("ok"),result.get("error") or "调用树解析失败")
    raw=json.loads(out.read_text())
    if not any(k in raw for k in ("invert","source_direction","direction","capture_parameters","export_options")):
        raw["invert"]=False  # local caller-first Perfetto exporter
    raw["observation_context"]=dict(target,process_start_ticks=before["process_start_ticks"],
        model=read("getprop","ro.product.model").decode().strip(),captured=finished,requested=start,
        before=before["captured_at"],after=after["captured_at"])
    if startup:
        raw["observation_context"]["startup"]=startup
    raw["observation_context"].update(seconds=seconds,interval=interval)
    return save("sampled.json",raw)
