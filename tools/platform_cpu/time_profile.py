"""Time Profiler adapter. Only trusted host configuration supplies capture targets."""
import datetime
import subprocess
import xml.etree.ElementTree as ET


def record_time(stage, target, seconds, timeout):
    trace = stage / "capture.trace"
    args = ["xcrun", "xctrace", "record", "--template", "Time Profiler",
            "--time-limit", f"{seconds}s", "--output", str(trace)]
    if target["udid"] != "macos":
        args.extend(["--device", target["udid"]])
    args.extend(["--attach", target["process"]])
    started = datetime.datetime.now(datetime.timezone.utc).isoformat()
    for cmd in (args, ["xcrun", "xctrace", "export", "--input", str(trace),
                       "--xpath", '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]',
                       "--output", str(stage / "original")]):
        result = subprocess.run(cmd, capture_output=True, timeout=timeout + seconds)
        if result.returncode:
            raise ValueError("xctrace " + cmd[2] + ": " +
                             (result.stdout + result.stderr).decode("utf8", "replace")[-1200:])
    return started


def time_profile(raw, emit):
    refs = {}
    count = 0

    def resolve(e):
        if e is None:
            raise ValueError("Missing Time Profiler column")
        if "ref" in e.attrib:
            obj = refs.get(e.get("ref"))
            if obj is None or obj.tag != e.tag:
                raise ValueError("Unresolved xctrace reference")
            return obj
        return e

    def number(e):
        value = int(resolve(e).text)
        if value < 0:
            raise ValueError("Negative Time Profiler value")
        return value

    # Export one table per import. IDs are scoped to the exported table.
    schema = None
    for _, element in ET.iterparse(raw):
        if element.tag == "schema":
            if schema is not None or element.get("name") != "time-profile":
                raise ValueError("Export one time-profile table from a single run")
            schema = element
        if "id" in element.attrib:
            key = element.get("id")
            if key in refs:
                raise ValueError("Duplicate xctrace id")
            refs[key] = element
        if element.tag != "row":
            continue
        thread = resolve(element.find("thread"))
        process = resolve(element.find("process"))
        stack = element.find("tagged-backtrace")
        if stack is not None:
            stack = resolve(stack).find("backtrace")
        else:
            stack = element.find("backtrace")
        frames = []
        if stack is not None:
            for entry in resolve(stack).findall("frame"):
                frame = resolve(entry)
                image = frame.find("binary")
                binary = resolve(image).attrib if image is not None else {}
                frames.append(dict(symbol=frame.get("name") or frame.get("addr") or "?",
                                   image=binary.get("name"), build_id=binary.get("UUID"),
                                   vaddr=frame.get("addr")))
        emit(dict(event="time-profile", ts=number(element.find("sample-time")),
                  tid=number(thread.find("tid")), pid=number(process.find("pid")),
                  comm=thread.get("fmt"), period=number(element.find("weight")), leaf_first=frames))
        count += 1
        element.clear()
    if not count or schema is None:
        raise ValueError("No time-profile samples in xctrace XML")
    return dict(parser="xctrace time-profile", clock="sample-time", sample_count=count)
