"""Pre-arm a bounded Perfetto session. Never stop an existing process."""
import json
import re
import shlex
import subprocess
import time
import uuid
from datetime import datetime, timezone

def now():
    return datetime.now(timezone.utc).isoformat()

def heap_packets(trace, pid):
    from perfetto.protos.perfetto.trace.perfetto_trace_pb2 import Trace
    data = Trace.FromString(trace.read_bytes())
    return [dict(pid=h.pid, from_startup=h.from_startup if h.HasField("from_startup") else None,
                 timestamp=h.timestamp, interval=h.sampling_interval_bytes,
                 buffer_overran=h.buffer_overran,disconnected=h.disconnected,
                 unwinding_errors=h.stats.unwinding_errors,heap_samples=h.stats.heap_samples,
                 error=bool(h.rejected_concurrent or h.buffer_overran or h.buffer_corrupted or
                            h.hit_guardrail or h.client_error or h.disconnected))
            for packet in data.packet if packet.HasField("profile_packet")
            for h in packet.profile_packet.process_dumps
            if h.pid == pid and h.heap_name == "libc.malloc"]

def verify_packets(packets):
    if any(p.get("buffer_overran") for p in packets):
        raise ValueError("heapprofd 缓冲溢出，已保留原始数据，不能作为完整窗口")
    if not packets or any(p["from_startup"] is not True or p["error"] for p in packets):
        raise ValueError("原始堆转储未确认 from_startup 或报告异常，不能认定为冷启动")

def require_absent(active):
    if active:
        raise ValueError("目标进程仍在运行，已取消冷启动，不会结束现有进程")

def cold_capture(serial, package, folder, store, save, seconds, interval, revalidate):
    from android_tools.device.adb import command, execute, shell, processes
    from android_tools.memory.snapshot import snapshot
    from android_tools.profiling.perfetto import capture_config
    from import_android import save_original
    require_absent(processes(serial, package))
    component = shell(serial, "cmd","package","resolve-activity","--brief",package).splitlines()[-1]
    if not re.fullmatch(re.escape(package)+r"/[a-zA-Z0-9_.$]+", component):
        raise ValueError("无可验证启动 Activity")
    config = capture_config(package,"native",seconds,interval,3000,64)
    remote = "/data/misc/perfetto-traces/up-"+uuid.uuid4().hex+".pftrace"
    trace = folder/"app.pftrace"
    log = dict(package=package,serial=serial,config=config,requested=now(),initial_processes=[])
    begin = time.monotonic()
    def point(stage, pid):
        start = now()
        doc = snapshot(serial,package,pid)
        doc.update(stage=stage,read_begin=start,read_end=now())
        if not doc.get("process_start_ticks") or not doc.get("raw_smaps"):
            raise ValueError("缺少同进程 smaps 或启动标识")
        save(stage+".json",doc)
        log[stage]={k:doc[k] for k in ("pid","process_start_ticks","read_begin","captured_at","read_end")}
        return doc
    def pull():
        time.sleep(max(0,deadline-time.monotonic()))
        execute(serial,"pull",remote,str(trace),timeout=90)
        if not trace.stat().st_size:
            raise ValueError("冷启动 trace 为空")
        log["trace_sha256"]=save_original(trace,store)[0]
    args=["perfetto","--background-wait","--txt","-c","-","-o",remote]
    result=subprocess.run([*command(serial),"shell",shlex.join(args)],input=config,
                          text=True,capture_output=True,timeout=40,check=True)
    deadline=time.monotonic()+seconds+1
    log.update(armed=now(),recorder=result.stdout.strip(),diagnostics=result.stderr)
    try:
        require_absent(processes(serial,package))
        log.update(prelaunch_processes=[],launch_request=now())
        if time.monotonic()-begin>5:
            raise ValueError("采集器准备超时，取消启动")
        revalidate()
        if shell(serial,"cmd","package","resolve-activity","--brief",package).splitlines()[-1]!=component:
            raise ValueError("启动入口发生变化")
        require_absent(processes(serial,package))
        log["launch_output"]=shell(serial,"am","start","-n",shlex.quote(component))
        while time.monotonic()-begin<10:
            main=[p["pid"] for p in processes(serial,package) if p["name"]==package]
            if len(main)==1:
                break
            time.sleep(.1)
        else:
            raise ValueError("未观察到新进程")
        before=point("early",main[0])
        time.sleep(max(0,begin+10-time.monotonic()))
        display=point("startup_10s",main[0])
        eligible = 0
        while time.monotonic()<begin+seconds-3:
            lines=shell(serial,"logcat","-d","--pid="+str(main[0]),"-v","epoch","-s","Unity:I")
            states=[l.strip() for l in lines.splitlines() if "SetGameState: isLoading:" in l]
            log["unity_loading"]=states[-20:]
            eligible=eligible+1 if states and "isLoading: false" in states[-1] and "label: 0," in states[-1] else 0
            if eligible>=2:
                ready=point("loaded",main[0])
                if before["process_start_ticks"]!=ready["process_start_ticks"]:
                    raise ValueError("加载完成时进程发生变化")
                break
            time.sleep(.35)
        if before["process_start_ticks"]!=display["process_start_ticks"]:
            raise ValueError("启动期间进程发生变化")
        pull()
        after=point("after",main[0])
        if before["process_start_ticks"]!=after["process_start_ticks"]:
            raise ValueError("采集结束时进程发生变化")
        log["packets"]=heap_packets(trace,main[0])
        verify_packets(log["packets"])
        return before,after,log
    finally:
        # Never wait for the entire trace window after a failed launch.
        # Only remove the unique output created by this capture.
        try:
            subprocess.run([*command(serial), "shell", "rm", "-f", remote],
                           timeout=5, check=True, capture_output=True)
        except (OSError, subprocess.SubprocessError) as exc:
            log["cleanup_error"] = str(exc)
        manifest=folder/"startup.json"
        manifest.write_text(json.dumps(log,indent=2))
        log["manifest"]=save_original(manifest,store)[0]

def stack_coverage(rows):
    # Classify each exclusive value exactly once, including internal allocations.
    counts={"symbolized":0,"partial":0,"unwind":0}
    kinds=[]
    for i,row in enumerate(rows):
        parent=kinds[row["parent"]] if i else "symbolized"
        if row["symbol"].startswith("ERROR "):
            parent="unwind"
        elif i and not row["named"] and parent!="unwind":
            parent="partial"
        kinds.append(parent)
        counts[parent]+=row["self_bytes"]
    if sum(counts.values())!=rows[0]["bytes"]:
        raise ValueError("分配栈覆盖与 Root 不符")
    return counts

def mapping_class(path):
    if not path or path=="[anonymous]":
        return "未命名匿名"
    if path.startswith("[anon:scudo"):
        return "Scudo 匿名"
    if path.startswith("[anon:dalvik"):
        return "Dalvik 匿名"
    if path.startswith(("/dev/kgsl","/dev/mali","/dev/dri/")):
        return "GPU 设备映射"
    if path.startswith(("/memfd:","/dev/ashmem","[anon_shmem:")):
        return "共享或 memfd"
    if path.startswith("/dev/"):
        return "其他设备"
    if path.startswith("/"):
        return "文件路径"
    return "其他命名区间"

def mapping_summary(maps):
    groups={}
    for row in maps:
        key=mapping_class(row.get("path"))
        g=groups.setdefault(key,dict(count=0,rss_kb=0,pss_kb=0))
        g["count"]+=1
        for field in ("pss_kb","rss_kb"):
            if g[field] is None or not isinstance(row.get(field),int):
                g[field]=None
            else:
                g[field]+=row[field]
    return groups

def check_archive(raw, store):
    """A JSON claim alone cannot establish startup sampling."""
    import hashlib
    ctx=raw["observation_context"]
    s=ctx["startup"]
    def original(key):
        if not isinstance(key,str) or not re.fullmatch("[0-9a-f]{64}",key):
            raise ValueError("无效冷启动证据摘要")
        path=store/(key+".evidence")
        if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest()!=key:
            raise ValueError("缺少匹配的冷启动原始证据")
        return path
    manifest=json.loads(original(s["manifest"]).read_bytes())
    if (manifest!={k:v for k,v in s.items() if k!="manifest"} or
        s["initial_processes"]!=[] or s["prelaunch_processes"]!=[] or
        not s["armed"]<=s["launch_request"]<=s["early"]["read_begin"] or
        s["package"]!=ctx["package"] or s["serial"]!=ctx["serial"] or
        s["trace_sha256"]!=raw["trace_sha256"]):
        raise ValueError("冷启动时序或设备不符")
    for k in ("early","startup_10s","loaded","after"):
        if k=="loaded" and k not in s:
            continue
        if (s[k]["pid"],s[k]["process_start_ticks"])!=(raw["pid"],ctx["process_start_ticks"]):
            raise ValueError("冷启动进程不一致")
    actual=heap_packets(original(raw["trace_sha256"]),raw["pid"])
    verify_packets(actual)
    if actual!=s["packets"] or any(p["interval"]!=ctx.get("interval",65536) for p in actual):
        raise ValueError("原始堆包与声明不一致")
