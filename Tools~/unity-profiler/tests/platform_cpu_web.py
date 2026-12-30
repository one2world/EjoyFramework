"""Integration test against an isolated loopback instance. Writes three records."""
import json
from pathlib import Path
import sys
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen


def call(source, action, data=None, reject=False, **params):
    url = base + "/api/platform-cpu/" + action + "?" + urlencode(dict(source=source, **params))
    try:
        with urlopen(Request(url, data=data, headers={"Origin": base}), timeout=180) as response:
            result = json.load(response)
    except HTTPError as e:
        assert reject and json.load(e)["error"]
        return
    assert not reject
    return result


def check(source, path, **selection):
    record = call(source, "import", path.read_bytes(), name=path.name)
    assert record in call(source, "list")["items"]
    key = record["id"]
    report = call(source, "report", id=key, **selection)
    assert report["record"] == record
    call(source, "report", id=key, start_ns=1, reject=True)
    call(source, "report", id="../other", reject=True)
    return report["groups"]


if __name__ == "__main__":
    base = "http://127.0.0.1:" + str(int(sys.argv[1]))
    perf, trace, xml = map(Path, sys.argv[2:])
    assert urlopen(base).read().count(b"data-mod=") == 9
    sp, = check("simpleperf", perf, tid=11237)
    assert (sp["weight"], sp["samples"]) == (3300345, 21)
    assert sum(p["weight"] for p in sp["paths"]) == sp["weight"]
    sched, = check("system-trace", trace, utid=495, start_ns=1736200000000, end_ns=1740200000000)
    assert sched["running_match"] and sched["running_ns"] == 75491906
    assert sum(sched["states_ns"].values()) == 4000000000
    groups = check("time-profiler", xml)
    assert groups and all(g["unit"] == "ns" and g["paths"] for g in groups)
    call("time-profiler", "capture", b'{"target":{"udid":"macos","process":"-bad"},"seconds":1}', reject=True)
    call("time-profiler", "import", b"bad", name="../test.xml", reject=True)
    call("time-profiler", "import", b"<bad/>", name="bad.xml", reject=True)
    call("other", "list", reject=True)
    print("PASS platform CPU API", sum(g["samples"] for g in groups), "Apple samples")
