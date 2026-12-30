"""Native ReportLib is used only in a bounded import subprocess."""
import hashlib
import json
import os
from pathlib import Path
import sys


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def write_row(out, obj):
    out.write(json.dumps(obj, ensure_ascii=False, separators=(",", ":")) + "\n")


def simpleperf(raw, out):
    root = os.environ.get("UPROF_SIMPLEPERF_DIR")
    if not root and os.environ.get("ANDROID_NDK_HOME"):
        root = Path(os.environ["ANDROID_NDK_HOME"]) / "simpleperf"
    if not root or not (Path(root) / "simpleperf_report_lib.py").is_file():
        raise ValueError("Set UPROF_SIMPLEPERF_DIR to the trusted NDK simpleperf directory")
    sys.path.insert(0, str(Path(root).resolve()))
    from simpleperf_report_lib import ReportLib
    lib = ReportLib()
    try:
        lib.SetRecordFile(str(raw))
        meta = lib.MetaInfo()
        if meta.get("trace_offcpu", "false").lower() not in ("false", "0"):
            raise ValueError("off-CPU mode requires separate accounting")
        builds = {}
        count = 0
        while (sample := lib.GetNextSample()):
            chain = lib.GetCallChainOfCurrentSample()
            frames = []
            for sym in ([lib.GetSymbolOfCurrentSample()] +
                        [chain.entries[i].symbol for i in range(chain.nr)]):
                image = sym.dso_name
                if image not in builds:
                    builds[image] = lib.GetBuildIdForPath(image) or None
                frames.append(dict(image=image, build_id=builds[image], symbol=sym.symbol_name,
                                   vaddr=hex(sym.vaddr_in_file), symbol_addr=hex(sym.symbol_addr)))
            write_row(out, dict(ts=sample.time, pid=sample.pid, tid=sample.tid, cpu=sample.cpu,
                                comm=sample.thread_comm, ip=hex(sample.ip), kernel=sample.in_kernel,
                                event=lib.GetEventOfCurrentSample().name,
                                period=sample.period, leaf_first=frames))
            count += 1
        if not count:
            raise ValueError("No Simpleperf samples")
        return dict(parser="NDK ReportLib", adapter_sha256=digest(Path(root)/"simpleperf_report_lib.py"),
                    arch=lib.GetArch(), record_cmd=lib.GetRecordCmd(), clock=meta.get("clockid"),
                    sample_count=count, loss_count=None)
    finally:
        lib.Close()


if __name__ == "__main__":
    with Path(sys.argv[2]).open("w", encoding="utf8") as out:
        print(json.dumps(simpleperf(Path(sys.argv[1]), out)))
