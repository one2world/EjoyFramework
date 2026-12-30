"""Run with the built CLI, AOSP perf_with_callchain_record.data and sched_wakeup_trace.atr."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def invoke(source, *args, success=True):
    result = subprocess.run([cli, source, "--data-dir", root, *args],
                            text=True, capture_output=True)
    assert (result.returncode == 0) == success, (result.stderr, result.stdout[:100])
    return json.loads(result.stdout) if result.stdout else None


def check(source, file, sha, *filters):
    assert hashlib.sha256(file.read_bytes()).hexdigest() == sha
    record = invoke(source, "import", file)
    assert record["original_filename"] == file.name and record["sha256"] == sha
    assert record["captured_at_utc"] is None
    key = record["id"]
    folder = root / "android-cpu" / source / key
    assert (folder / "original").read_bytes() == file.read_bytes()
    report = invoke(source, "report", key, *filters)
    dest = root / (source + ".json")
    invoke(source, "export", key, *filters, "--output", dest)
    invoke(source, "export", key, *filters, "--output", dest, success=False)
    assert report == json.loads(dest.read_text())
    invoke(source, "report", key, "--start-ns", "9", "--end-ns", "2", success=False)
    return key, folder, report["groups"][0]


if __name__ == "__main__":
    cli, perf, trace = map(Path, sys.argv[1:])
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        sp, directory, s = check("simpleperf", perf,
            "52c7977133a076c45764fdd977ca0c049c430dfa2a5b5c37d35842bcd17afb85")
        assert (s["event"], s["tid"], s["samples"], s["weight"], s["with_callers"]) == (
            "cpu-cycles", 11237, 21, 3300345, 21)
        rows = directory / "rows.jsonl"
        depths = [len(json.loads(row)["leaf_first"]) for row in rows.read_text().splitlines()]
        assert (min(depths), max(depths)) == (7, 24)
        invoke("system-trace", "report", sp, success=False)
        rows.write_text("")
        invoke("simpleperf", "report", sp, success=False)
        tp, _, t = check("system-trace", trace,
            "ae61181ded60bf214859c2072b90dca49226338901d368e6aea329681bff30db",
            "--utid", "495", "--start-ns", "1736200000000", "--end-ns", "1740200000000")
        assert t["running_match"] and t["running_ns"] == 75491906
        assert (t["runnable_ns"], t["uninterruptible_ns"], t["sleep_ns"]) == (
            145848565, 710371, 3777949158)
        assert t["unobserved_state_ns"] == 0 and sum(t["states_ns"].values()) == 4000000000
        full = invoke("system-trace", "report", tp)["groups"]
        assert {g["idle_cpu"] for g in full if g["utid"] == 0} == {0, 1}
        assert all(g["running_match"] is not False for g in full)
        assert invoke("system-trace", "report", tp, "--utid", "999999")["groups"] == []
        print("PASS: offline import, analysis, export, selection, idle CPUs and negative cases")
