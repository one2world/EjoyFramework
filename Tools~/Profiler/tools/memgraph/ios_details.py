"""Read XTools summaries from one archived memgraph. Never inspect live PIDs."""
import json
import os
import re
import subprocess
import sys
from pathlib import Path

SIZE = r"(?:[0-9]+(?:\.[0-9]+)?[BKMGT]?|-)"
REGION = re.compile(r"^(.+?)\s+" + (r"("+SIZE+r")\s+")*7 + r"(\d+)(?:\s+(.*))?$")
ZONE = re.compile(r"^(.+?)\s+" + (r"("+SIZE+r")\s+")*4 + r"(\d+)\s+("+SIZE+r")\s+("+SIZE+r")\s+(\S+)\s+(\d+)$")
FOOT = re.compile(r"^(\d+) B\s+(\d+) B\s+(\d+) B\s+(\d+)\s+(.+)$")


def vmmap(text):
    result = dict(regions=[], zones=[], notes=[])
    section = None
    for line in map(str.strip, text.splitlines()):
        if line.startswith(("ReadOnly portion of Libraries:", "Writable regions:")):
            result["notes"].append(line)
        elif line.startswith("REGION TYPE"):
            section = "regions"
        elif line.startswith("MALLOC ZONE"):
            section = "zones"
        elif not section or not line or line.startswith("==="):
            if not line:
                section = None
        else:
            match = (ZONE if section == "zones" else REGION).fullmatch(line)
            if not match:
                raise ValueError("vmmap 列格式无法识别，未显示不完整的汇总")
            result[section].append(match.groups(""))
    if not any(row[0] == "TOTAL" for row in result["regions"]):
        raise ValueError("vmmap 缺少区域总计")
    return result


def footprint(text):
    header = re.search(r"Footprint:\s*(\d+) B\b", text)
    if not header:
        raise ValueError("footprint 未提供字节总量")
    rows = []
    active = False
    for line in map(str.strip, text.splitlines()):
        if line.split() == ["Dirty","Clean","Reclaimable","Regions","Category"]:
            active = True
        elif active and line and not line.startswith("---"):
            match = FOOT.fullmatch(line)
            if not match:
                raise ValueError("footprint 列格式无法识别")
            rows.append([match[5], *map(int, match.groups()[:4])])
            if match[5] == "TOTAL":
                return dict(bytes=int(header[1]), rows=rows)
    raise ValueError("footprint 缺少分类总计")


def read(path, bindir):
    reports = {}
    for parser, flags in [(vmmap, ["-summary"]), (footprint, ["-f","bytes"])]:
        name = parser.__name__
        tool = bindir / ("x" + name + (".exe" if os.name == "nt" else ""))
        try:
            proc = subprocess.run([tool, *flags, path], capture_output=True,
                                  encoding="utf-8", timeout=20, env={**os.environ, "LC_ALL":"C"})
            if proc.returncode:
                raise ValueError(f"x{name} 读取失败（退出码 {proc.returncode}）")
            reports[name] = parser(proc.stdout)
            if proc.stderr.strip():
                reports[name]["warning"] = proc.stderr.strip()[:600]
        except (OSError, subprocess.TimeoutExpired):
            reports[name] = {"error":"x"+name+" 不可用或读取超时，请检查 XTools 部署"}
        except ValueError as exc:
            reports[name] = {"error":str(exc)}
    return reports


if __name__ == "__main__":
    print(json.dumps(read(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]))))
