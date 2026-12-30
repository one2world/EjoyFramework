"""Import existing android-tools JSON evidence locally. Does not contact any device."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys

def validate_calltree(tree):
    nodes=tree["nodes"]
    if not isinstance(nodes,list) or not 0<len(nodes)<=2_000_000:
        raise ValueError("invalid node table")
    def index(i,table):
        if type(i) is not int or not 0<=i<len(table):
            raise ValueError("invalid index")
    for root in tree["roots"].values():
        seen=set()
        todo=[root]
        while todo:
            i=todo.pop()
            index(i,nodes)
            if i in seen:
                raise ValueError("duplicate or cyclic credits")
            seen.add(i)
            label,kind,size,own,count,children=nodes[i][:6]
            index(label,tree["labels"])
            index(kind,tree["kinds"])
            if not isinstance(children,list) or any(type(x) is not int or not 0<=x<2**64 for x in (size,own,count)):
                raise ValueError("invalid node")
            todo.extend(children)


def sampled_top(groups):
    labels=["Observed top callsites"]
    rows=[[0,0,0,0,0,[]]]
    children={}
    for group in groups:
        size,count=group["bytes"],group["count"]
        if any(type(x) is not int or x<0 for x in (size,count)):
            raise ValueError("invalid sample")
        node=0
        rows[0][2]+=size
        rows[0][4]+=count
        for frame in reversed(group["frames"]):
            key=(node,frame)
            if key not in children:
                children[key]=len(rows)
                rows[node][5].append(len(rows))
                rows.append([len(labels),1,0,0,0,[]])
                labels.append(frame)
            node=children[key]
            rows[node][2]+=size
            rows[node][4]+=count
        rows[node][3]+=size
    return dict(nodes=rows,labels=labels,kinds=["root","frame"],roots={"live":0})


def expand(tree, view, identities):
    validate_calltree(tree)
    output = []
    pending = [(tree["roots"][view], None)]
    while pending:
        index, parent = pending.pop()
        label, kind, size, own, count, children = tree["nodes"][index][:6]
        if any(type(v) is not int or not 0 <= v < 2**64 for v in (size, own, count)):
            raise ValueError("expected unsigned integer byte sizes and count")
        name = tree["labels"][label]
        own_count = count - sum(tree["nodes"][c][4] for c in children)
        if own_count < 0 or size != own + sum(tree["nodes"][c][2] for c in children):
            raise ValueError("tree does not reconcile")
        if len(output) >= 2_000_000:
            raise ValueError("tree exceeds adapter limit")
        item = dict(parent=parent, kind=tree["kinds"][kind], symbol=name, module=None, named=False, uuid=None,
                    offset=None, bytes=size, self_bytes=own, count=count, self_count=own_count)
        item.update(identities.get(name, {}))
        pending.extend((child, len(output)) for child in reversed(children))
        output.append(item)
    return output


def reconcile(raw):
    """Verify each independent upstream ledger before publishing any derived views."""
    def amount(row, key):
        value = row.get(key)
        if type(value) is not int or value < 0:
            raise ValueError(f"missing or invalid {key}")
        return value

    def check(value, expected, name):
        if value != expected:
            raise ValueError(f"{name} does not reconcile: {value} vs {expected}")

    roots = raw["roots"]
    sizes = {k: raw["nodes"][i][2] for k, i in roots.items()}
    for kind, key in (("rss", "process_rss_bytes"), ("requested", "malloc_requested_bytes"),
                      ("usable", "malloc_usable_bytes")):
        check(sizes.get(kind), amount(raw, key), kind)
    expected = [amount(raw, k) for k in ("malloc_resident_payload_bytes",
                "mapping_residual_rss_bytes", "unattributed_rss_bytes")]
    check(sum(expected), sizes["rss"], "RSS sources")
    ownership = raw.get("collector_ownership")
    if ownership is not None:
        check(sizes.get("collector_rss"), amount(ownership, "verified_excluded_rss_bytes"), "collector RSS")
        check(sizes.get("app_rss"), sizes["rss"] - sizes["collector_rss"], "application RSS")
    elif "app_rss" in sizes or "collector_rss" in sizes:
        raise ValueError("tool attribution without ownership evidence")
    corrections = []
    totals = [0, 0, 0]
    last = -1
    for v in sorted(raw["remaining_vmas"], key=lambda item: item["start"]):
        start, end = amount(v, "start"), amount(v, "end")
        if start < last or start >= end:
            raise ValueError("overlapping or invalid VMA")
        last = end
        rss = amount(v, "rss_bytes")
        payload, unknown = amount(v, "malloc_payload_rss_bytes"), amount(v, "remaining_rss_bytes")
        mapped = rss - payload - unknown
        if mapped < 0 or rss > end - start:
            raise ValueError("overlapping or impossible resident credits")
        for i, value in enumerate((payload, mapped, unknown)):
            totals[i] += value
        removed = amount(v, "verified_collector_excluded_rss_bytes")
        removed_payload = amount(v, "verified_collector_excluded_malloc_bytes")
        removed_mapping = amount(v, "verified_collector_excluded_mapping_bytes")
        removed_unknown = removed - removed_payload - removed_mapping
        if (removed_payload > payload or removed_mapping > mapped
                or not 0 <= removed_unknown <= unknown):
            raise ValueError("collector credits exceed backing evidence")
        check(amount(v, "app_retained_rss_bytes"), rss - removed, "retained VMA")
        check(amount(v, "app_unattributed_rss_bytes"), unknown - removed_unknown, "unknown VMA")
        corrections.append(dict(start=start, end=end, backing=v.get("backing"),
                                before_rss=rss, payload_rss=payload, mapping_rss=mapped,
                                unknown_rss=unknown, verified_tool_rss=removed,
                                tool_payload=removed_payload, tool_mapping=removed_mapping,
                                tool_unknown=removed_unknown, after_rss=rss-removed,
                                after_unknown=unknown-removed_unknown, difference=0))
    check(totals, expected, "VMA source totals")
    check(sum(c["verified_tool_rss"] for c in corrections), sizes.get("collector_rss", 0),
          "VMA collector sum")
    return dict(process_rss=sizes["rss"], payload=expected[0], mapping=expected[1],
                unknown=expected[2], requested=sizes["requested"], usable=sizes["usable"],
                collector=sizes.get("collector_rss"), retained=sizes.get("app_rss"),
                complete=ownership.get("ownership_complete") if ownership else None,
                difference=sizes["rss"] - sum(totals), corrections=corrections)


def save_original(source, target):
    original = source.read_bytes()
    digest = hashlib.sha256(original).hexdigest()
    target.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = target / (digest + ".evidence")
    if not path.exists():
        with path.open("xb") as f:
            f.write(original)
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError("stored evidence does not match digest")
    return digest, original


def link_evidence(report, inputs):
    """Never infer a matched checkpoint from package name or a nearby timestamp."""
    links = {}
    for role, (digest, doc) in inputs.items():
        keys = ("package", "pid", "process_start_ticks", "serial", "checkpoint_id")
        mismatches = [k for k in keys if report.get(k) in (None, "") or report[k] != doc.get(k)]
        if role == "smaps" and not doc.get("raw_smaps"):
            mismatches.append("raw_smaps")
        if role == "events" and (not isinstance(doc.get("events"), list) or not doc["events"]):
            mismatches.append("events")
        links[role] = dict(evidence_id=digest, missing_or_different=mismatches,
                           status="unmatched" if mismatches else "identity_only")
    return links


def convert(raw):
    meta = dict(platform="Android", captured=raw.get("captured_at"), project=raw.get("package"),
                pid=raw.get("pid"), start_ticks=raw.get("process_start_ticks"),
                schema=1, root=0, model=None, build=None, footprint=None)
    if raw.get("source") == "android.heapprofd / heap_profile_allocation":
        from checkpoints import sampled_tree
        yield sampled_tree(raw)
        return
    if raw.get("format") == "android_app_memory_calltree_compact_v1":
        validate_calltree(raw)
        ledger = reconcile(raw)
        for field in ("invert","source_direction","direction","capture_parameters","export_options"):
            if field in raw:
                value=raw[field]
                if isinstance(value,dict):
                    value={k:value[k] for k in ("invert","source_direction","direction") if k in value}
                meta[field]=value
        for view in ("rss", "requested", "usable", "app_rss", "collector_rss"):
            if view not in raw["roots"]:
                continue
            nodes = expand(raw, view, {})

            yield dict(meta, basis=view, observation="checkpoint", domain="android-tools",
                       source=raw["format"], sampling="offline_export", nodes=nodes,
                       unattributed=raw.get("unattributed_rss_bytes"),
                       ledger={k: v for k, v in ledger.items() if k != "corrections"},
                       corrections=ledger["corrections"] if view == "rss" else [],
                       omitted_credits=len(raw.get("mapping_credits_withheld") or []),
                       missing_stack_groups=sum(not g.get("frame_ids") for g in raw.get("groups", [])),
                       confidence="上游导出 · 未验证独立镜像身份，禁用函数预算")
        return
    if raw.get("units") == "KiB (1024 bytes)" and raw.get("raw_smaps") and raw.get("mappings"):
        from startup import mapping_summary
        fields = ("start", "end", "device", "inode", "offset", "permissions", "path", "size_kb", "rss_kb", "pss_kb")
        rows = [{k: m.get(k) for k in fields} for m in raw["mappings"]]
        def total(key):
            if all(isinstance(m[key], int) for m in rows):
                return sum(m[key] for m in rows) * 1024
        identity = [raw.get(k) for k in ("serial", "package", "pid", "process_start_ticks")]
        run = hashlib.sha256(json.dumps(identity).encode()).hexdigest() if all(identity) else None
        yield dict(meta, mapping_summary=mapping_summary(rows),stage=raw.get("stage"),run=run, basis="smaps", observation="checkpoint", domain="VMA", source="android-tools.smaps",
                   sampling="snapshot", rss=total("rss_kb"), pss=total("pss_kb"), vmas=rows,
                   confidence="独立水位 · 未关联事件，不能归因到调用者")
        return
    data = raw.get("data", raw)
    if not data.get("profiles") or not data.get("top_callsites"):
        raise ValueError("expected compact v1, smaps snapshot or sampled native report")
    for profile in data["profiles"]:
        if not profile.get("tracks_frees") or profile.get("heap_name") != "libc.malloc":
            continue
        groups, identities = [], {}
        for row in data["top_callsites"]:
            if any(row[k] != profile[k] for k in ("upid", "pid", "heap_name")):
                continue
            frames = []
            for f in row["frames_leaf_to_root"]:
                lib = Path(f.get("library") or "").name
                offset, build, name = f.get("rel_pc_hex"), f.get("build_id"), f.get("name")
                label = json.dumps([lib, build, offset, name])
                identities[label] = dict(symbol=name or "[缺符号]", module=lib, offset=offset,
                                         uuid=build, named=bool(name and not name.startswith("0x")))
                frames.append(label)
            groups.append(dict(frames=frames or ["[未采集栈]"], bytes=row["live_bytes"], count=row["live_count"]))
        if not groups:
            continue
        tree = sampled_top(groups)
        nodes = expand(tree, "live", identities)
        yield dict(meta, pid=profile["pid"], upid=profile["upid"], project=profile.get("name"),
                   source="android-tools.native_allocations", invert=False, basis="sampled_live_top",
                   domain="libc.malloc", sampling="heapprofd_sampled", observation="profile",
                   profile_live=profile["live_bytes"], callsites=len(groups), nodes=nodes,
                   confidence="仅报告列出的采样调用点 · 进程名来自原报告，未核实包名和机型")


def archive(source, target, evidence=None, *, filename=None, captured=None):
    digest, original = save_original(source, target)
    raw = json.loads(original)
    if raw.get("source")=="android.heapprofd / heap_profile_allocation" and raw.get("observation_context",{}).get("startup"):
        from startup import check_archive
        check_archive(raw,target)
    dev = raw.get("format") == "up.dev.checkpoints.v1"
    if dev:
        from checkpoints import replay
        records = list(replay(raw))
        def preserve(data):
            content = data.encode()
            digest = hashlib.sha256(content).hexdigest()
            dest = target / (digest + ".evidence")
            if not dest.exists():
                with dest.open("xb") as f:
                    f.write(content)
            if dest.read_bytes() != content:
                raise ValueError("evidence mismatch")
            return dict(evidence_id=digest, status="session")
        stream = preserve(json.dumps(raw["events"], separators=(",", ":")))
        points = {p["id"]:preserve(p["smaps"]) for p in raw["points"]}
    else:
        records = list(convert(raw))
    if not records:
        raise ValueError("no supported observations")
    evidence = evidence or {}
    refs = link_evidence(raw, evidence)
    ids = []
    for report in records:
        if dev:
            refs = {"events":stream, "smaps":points[report["checkpoint"]]}
        identity = [2, digest, report["basis"], report.get("upid")]
        if dev:
            identity.append(report["checkpoint"])
        if refs:
            identity.append(sorted((k, v["evidence_id"]) for k, v in refs.items()))
        report.update(adapter_version=2, checkpoint=report.get("checkpoint",raw.get("checkpoint_id")), sources=refs)
        if report["basis"] == "rss":
            report["corrections_count"] = len(report["corrections"])
        key = hashlib.sha256(json.dumps(identity).encode()).hexdigest()
        report.update(id=key, evidence_id=digest)
        report["filename"]=filename or (source.name if source.name!="record.json" else digest+".evidence")
        if not report.get("captured") and captured:
            report["captured"]=captured
        if "nodes" in report:
            rows = report["nodes"]
            report.update(bytes=rows[0]["bytes"], count=rows[0]["count"], nodes_count=len(rows),
                          unresolved=sum(not n["named"] for n in rows[1:]))
            if report.get("frame_counts") is False:
                report["count"]=None
        else:
            report["vma_count"] = len(report["vmas"])
        for suffix in (".json", ".summary"):
            dest = target / (key + suffix)
            output = report if suffix == ".json" else {k: v for k, v in report.items() if k not in ("vmas", "nodes", "corrections")}
            if dest.exists() and suffix==".summary":
                prior=json.loads(dest.read_text())
                if prior.get("id")==key and prior.get("evidence_id")==digest:
                    if not prior.get("captured") and report.get("captured"):
                        prior["captured"]=report["captured"]
                    if filename or not prior.get("filename"):
                        prior["filename"]=report["filename"]
                    import tempfile
                    with tempfile.NamedTemporaryFile(mode="w",dir=target,delete=False) as tmp:
                        json.dump(prior,tmp,allow_nan=False)
                    Path(tmp.name).replace(dest)
            elif not dest.exists():
                with dest.open("x") as f:
                    json.dump(output, f, allow_nan=False)
        ids.append(key)
        print(report["basis"], report.get("bytes"), report.get("vma_count"), key[:12])
    return ids


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-dir", type=Path, required=True)
    parser.add_argument("sources", type=Path, nargs="+")
    parser.add_argument("--events", type=Path, help="Optional separate raw events JSON")
    parser.add_argument("--smaps", type=Path, help="Optional separate raw smaps checkpoint JSON")
    args = parser.parse_args()
    evidence = {}
    for role in ("events", "smaps"):
        path = getattr(args, role)
        if path:
            digest, content = save_original(path, args.data_dir / "memgraphs")
            evidence[role] = (digest, json.loads(content))
    for path in args.sources:
        archive(path, args.data_dir / "memgraphs", evidence)
