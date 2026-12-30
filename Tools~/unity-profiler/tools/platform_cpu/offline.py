"""Platform CPU adapters. Only the host environment selects executable code."""
import csv
import runpy
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import uuid


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def write_row(out, obj):
    out.write(json.dumps(obj, ensure_ascii=False, separators=(",", ":")) + "\n")


def adapter_timeout():
    seconds = int(os.environ.get("UPROF_CPU_TIMEOUT_SECS", "300"))
    if not 1 <= seconds <= 3600:
        raise ValueError("UPROF_CPU_TIMEOUT_SECS must be between 1 and 3600")
    return seconds


def simpleperf(raw, rows):
    # The embedded worker is supplied by the Rust host, never by a record.
    worker = (Path(__file__).with_name("report_worker.py").read_text(encoding="utf8")
              if "__file__" in globals() else sys.argv[1])
    result = subprocess.run([sys.executable, "-I", "-B", "-c", worker, str(raw), str(rows)],
                            capture_output=True, timeout=adapter_timeout())
    if result.returncode:
        raise ValueError("ReportLib failed: " + result.stderr.decode("utf8","replace")[-800:])
    return json.loads(result.stdout)


SQL = """
WITH slices AS (
 SELECT 'sched' AS src, utid, ts, dur, cpu, 'Running' AS state,
        NULL AS waker_utid, NULL AS io_wait, NULL AS blocked_function FROM sched
 UNION ALL
 SELECT 'state', utid, ts, dur, cpu, state, waker_utid, io_wait, blocked_function FROM thread_state
)
SELECT src,s.utid,t.tid,t.upid,p.pid,hex(t.name) AS comm,ts,dur,cpu,state,waker_utid,
       io_wait,hex(blocked_function) AS blocked
FROM slices s JOIN thread t ON s.utid=t.utid LEFT JOIN process p ON t.upid=p.upid
ORDER BY s.utid,src,ts
"""


def trace(raw, out):
    exe = os.environ.get("UPROF_TRACE_PROCESSOR") or shutil.which("trace_processor_shell")
    if not exe:
        raise ValueError("Set UPROF_TRACE_PROCESSOR to trace_processor_shell")
    version = subprocess.check_output([exe, "--version"], text=True, timeout=min(adapter_timeout(), 15)).splitlines()[0]
    counts = dict(sched=0, state=0)
    with tempfile.TemporaryFile(mode="w+", encoding="utf8") as data:
        subprocess.run([exe, "-Q", SQL, str(raw)], stdout=data, check=True, timeout=adapter_timeout())
        data.seek(0)
        for row in csv.DictReader(data):
            counts[row["src"]] += 1
            for key, val in row.items():
                if val == "[NULL]":
                    row[key] = None
                elif key in ("comm", "blocked"):
                    row[key] = bytes.fromhex(val).decode("utf8", "replace") or None
                elif key not in ("src", "state"):
                    row[key] = int(val)
            write_row(out, row)
    if not any(counts.values()):
        raise ValueError("未采集 CPU 调度或线程状态，不能计算运行时长")
    return dict(parser=version, clock="trace timestamp", rows=counts)


def ingest(root, source, file, target=None, seconds=None):
    if source == "time-profiler":
        if "__file__" in globals():
            apple = runpy.run_path(str(Path(__file__).with_name("time_profile.py")))
        else:
            apple = globals()
    root.mkdir(parents=True, exist_ok=True)
    name = uuid.uuid4().hex
    stage = Path(tempfile.mkdtemp(dir=root))
    try:
        raw = stage / "original"
        started = None
        if target:
            started = apple["record_time"](stage, target, seconds, adapter_timeout())
        else:
            shutil.copyfile(file, raw)
        rows = stage / "rows.jsonl"
        if source == "simpleperf":
            evidence = simpleperf(raw, rows)
        else:
            with rows.open("w", encoding="utf8") as out:
                if source == "time-profiler":
                    evidence = apple["time_profile"](raw, lambda row: write_row(out, row))
                else:
                    evidence = trace(raw, out)
        record = dict(schema="android-cpu/v1", id=name, source=source, platform="android",
                      original_filename=file.name, sha256=digest(raw), rows_sha256=digest(rows),
                      captured_at_utc=None, device=None, package=None, time_unit="ns",
                      evidence=evidence)
        record["imported_at_utc"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
        if source == "time-profiler":
            record.update(schema="apple-cpu/v1", platform="apple")
            if target:
                record.update(platform="macos" if target["udid"] == "macos" else "ios",
                              device=target["udid"], process=target["process"], captured_at_utc=started)
        (stage / "record.json").write_text(json.dumps(record, ensure_ascii=False), encoding="utf8")
        stage.rename(root / name)
        return record
    finally:
        if stage.exists():
            shutil.rmtree(stage)


def samples(rows, q):
    groups = {}
    paths = {}
    frames = {}
    for r in rows:
        if q.get("tid") is not None and q["tid"] != r["tid"]:
            continue
        if q.get("start_ns") is not None and not q["start_ns"] <= r["ts"] < q["end_ns"]:
            continue
        key = (r["event"], r["pid"], r["tid"])
        event = r["event"]
        # Keep modifiers in the grouping key. Only strip known privilege modifiers for units.
        base = re.sub(r":[ukh]+$", "", event)
        unit = {"time-profile": "ns", "cpu-clock": "ns", "task-clock": "ns", "cpu-cycles": "cycles",
                "instructions": "instructions"}.get(base, "event period")
        g = groups.setdefault(key, dict(event=event, unit=unit, pid=r["pid"], tid=r["tid"],
                                        samples=0, weight=0, with_callers=0))
        if q.get("paths"):
            g["comm"] = r.get("comm")
            buckets = paths.setdefault(key, {})
            path = []
            for frame in r["leaf_first"]:
                identity = tuple(sorted(frame.items()))
                path.append(frames.setdefault(identity, len(frames)))
            bucket = buckets.setdefault(tuple(path), dict(weight=0, samples=0))
            bucket["weight"] += r["period"]
            bucket["samples"] += 1
        g["samples"] += 1
        g["weight"] += r["period"]
        g["with_callers"] += int(len(r["leaf_first"]) > 1)
    symbols = [dict(identity) for identity in frames]
    for key, buckets in paths.items():
        groups[key]["path_count"] = len(buckets)
        top = sorted(buckets, key=lambda path: -buckets[path]["weight"])[:50]
        groups[key]["paths"] = [dict(**buckets[path], leaf_first=[symbols[i] for i in path])
                                for path in top]
    return list(groups.values())


def schedule(rows, q):
    groups = {}
    previous = {}
    intervals = {}
    for r in rows:
        if q.get("utid") is not None and r["utid"] != q["utid"]:
            continue
        lo, hi = r["ts"], r["ts"] + r["dur"]
        if q.get("start_ns") is not None:
            if lo >= q["end_ns"] or (r["dur"] >= 0 and hi <= q["start_ns"]):
                continue
            lo, hi = max(lo, q["start_ns"]), min(hi, q["end_ns"])
        # Perfetto represents per-CPU idle threads with one shared utid 0.
        idle_cpu = r["cpu"] if r["utid"] == 0 else None
        identity = (r["utid"], idle_cpu)
        g = groups.setdefault(identity, dict(utid=r["utid"], idle_cpu=idle_cpu,
            upid=r["upid"], tid=r["tid"],
            pid=r["pid"], comm=r["comm"], running_ns=None, states_ns={}, unfinished_rows=0))
        if idle_cpu is None and r["utid"] == 0:
            g["missing_idle_cpu_rows"] = g.get("missing_idle_cpu_rows", 0) + 1
            continue
        if r["dur"] < 0:
            g["unfinished_rows"] += 1
            continue
        if hi <= lo:
            continue
        key = (identity, r["src"])
        if lo < previous.get(key, lo):
            raise ValueError(f"overlapping intervals for {key}")
        previous[key] = hi
        if r["src"] == "sched" or r["state"] == "Running":
            runs = intervals.setdefault(key, [])
            if runs and runs[-1][1] == lo and runs[-1][2] == r["cpu"]:
                runs[-1] = (runs[-1][0], hi, r["cpu"])
            else:
                runs.append((lo, hi, r["cpu"]))
        if r["src"] == "sched":
            g["running_ns"] = (g["running_ns"] or 0) + hi - lo
        else:
            states = g["states_ns"]
            state = r["state"] or "unknown"
            states[state] = states.get(state, 0) + hi - lo
    for identity, g in groups.items():
        states = g["states_ns"]
        g["runnable_ns"] = sum(states.get(k, 0) for k in ("R","R+")) if states.keys() & {"R","R+"} else None
        g["uninterruptible_ns"] = states.get("D")
        g["sleep_ns"] = states.get("S")
        sched = intervals.get((identity, "sched"))
        running = intervals.get((identity, "state"))
        g["running_match"] = None
        g["running_duration_match"] = None
        if sched and running and not g["unfinished_rows"]:
            g["running_duration_match"] = g["running_ns"] == states["Running"]
            if all(r[2] is not None for r in sched) and all(r[2] is not None for r in running):
                g["running_match"] = sched == running
        g["coverage"] = ("incomplete" if g["unfinished_rows"] or g.get("missing_idle_cpu_rows")
                         else "observed")
        if q.get("start_ns") is not None:
            g["unobserved_state_ns"] = q["end_ns"] - q["start_ns"] - sum(states.values())
            if g["unobserved_state_ns"]:
                g["coverage"] = "incomplete"
    return list(groups.values())


def execute(q):
    source = q["source"]
    if source not in ("simpleperf", "system-trace", "time-profiler"):
        raise ValueError("invalid source")
    root = Path(q["data_dir"]).resolve() / ("apple-cpu" if source == "time-profiler" else "android-cpu") / source
    if q["action"] == "capture" and source == "time-profiler":
        return ingest(root, source, Path(q["target"]["process"] + ".xml"), q["target"], q["seconds"])
    if q["action"] == "import":
        return ingest(root, source, Path(q["file"]))
    name = q["id"]
    if not re.fullmatch("[0-9a-f]{32}", name):
        raise ValueError("invalid record id")
    folder = root / name
    record = json.loads((folder / "record.json").read_text(encoding="utf8"))
    path = folder / "rows.jsonl"
    if (record["schema"] != ("apple-cpu/v1" if source == "time-profiler" else "android-cpu/v1") or record["source"] != source or record["id"] != name
            or digest(path) != record["rows_sha256"] or digest(folder / "original") != record["sha256"]):
        raise ValueError("record integrity check failed")
    start, end = q.get("start_ns"), q.get("end_ns")
    if (start is None) != (end is None) or (start is not None and start >= end):
        raise ValueError("expected a nonempty [start_ns, end_ns) window")
    if q.get("tid" if source == "system-trace" else "utid") is not None:
        raise ValueError("use --utid for System Trace or --tid for Simpleperf")
    with path.open(encoding="utf8") as f:
        result = (samples if source != "system-trace" else schedule)(map(json.loads, f), q)
    observed = bool(result) if source != "system-trace" else any(
        g["running_ns"] is not None or g["states_ns"] for g in result)
    return dict(record=record, selection={k:q.get(k) for k in ("start_ns","end_ns","tid","utid")},
                groups=result, status="observed" if observed else "no observations")


if __name__ == "__main__":
    try:
        print(json.dumps(execute(json.load(sys.stdin)), ensure_ascii=False))
    except subprocess.TimeoutExpired:
        sys.exit("CPU 解析工具超时，未发布记录")
    except Exception as exc:
        sys.exit(str(exc))
