"""Self-contained synthetic importer checks, no device measurements."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest

repo = Path(__file__).resolve().parents[1]
sys.path.insert(0,str(repo / "tools/memgraph"))
adapter = runpy.run_path(str(repo / "tools/memgraph/import_android.py"))


def sample(tool=False, shared=False):
    def vma(start,amount,payload,removed):
        return dict(start=start,end=start+amount,rss_bytes=amount,malloc_payload_rss_bytes=payload,
                    remaining_rss_bytes=removed,verified_collector_excluded_rss_bytes=removed,
                    verified_collector_excluded_malloc_bytes=0,verified_collector_excluded_mapping_bytes=0,
                    app_retained_rss_bytes=amount-removed,app_unattributed_rss_bytes=0)
    total=12288 if tool else 8192
    rows=[vma(4096,8192,320,0)]
    roots=dict(rss=0,requested=1,usable=2)
    nodes=[[0,0,total,0,2+int(tool),[3] if shared else [3,4]],[0,0,300,300,1,[]],[0,0,320,320,1,[]],
           [1,0,320,320,1,[]]]
    if shared:
        nodes[3]=[1,0,8192,8192,2,[]]
    else:
        nodes.append([2,0,7872,7872,1,[]])
    raw=dict(format="android_app_memory_calltree_compact_v1",roots=roots,labels=["Root","site","map","tool"],
             kinds=["frame"],nodes=nodes,process_rss_bytes=total,malloc_requested_bytes=300,malloc_usable_bytes=320,
             malloc_resident_payload_bytes=320,mapping_residual_rss_bytes=7872,unattributed_rss_bytes=total-8192,
             remaining_vmas=rows)
    if tool:
        rows.append(vma(0x5000,4096,0,4096))
        raw["collector_ownership"]=dict(verified_excluded_rss_bytes=4096,ownership_complete=False)
        nodes[0][5].append(len(nodes))
        roots.update(collector_rss=len(nodes),app_rss=len(nodes)+1)
        nodes.extend([[3,0,4096,4096,1,[]],[0,0,8192,8192,2,[]]])
    return raw


class Contract(unittest.TestCase):
    def test_cycle_and_shared_callsites(self):
        raw=sample()
        raw["nodes"][0][5].append(0)
        with self.assertRaises(ValueError):
            list(adapter["convert"](raw))
        tree=adapter["sampled_top"]([dict(frames=[name,"parent"],bytes=4,count=1) for name in ("one","two")])
        nodes=adapter["expand"](tree,"live",{})
        self.assertEqual([(r["symbol"],r["bytes"]) for r in nodes],[("Observed top callsites",8),("parent",8),("one",4),("two",4)])

    def test_independent_domains_and_tool_exclusions(self):
        rows = {r["basis"]: r for r in adapter["convert"](sample(tool=True))}
        self.assertEqual({k: v["nodes"][0]["bytes"] for k,v in rows.items()},
                         dict(rss=12288, app_rss=8192, collector_rss=4096, requested=300, usable=320))
        self.assertFalse(rows["rss"]["ledger"]["complete"])
        self.assertEqual(rows["rss"]["ledger"]["difference"], 0)
        self.assertEqual(sum(r["after_rss"] for r in rows["rss"]["corrections"]), 8192)

    def test_shared_function_coalesces_without_duplicate_payload(self):
        rss = next(adapter["convert"](sample(shared=True)))
        self.assertEqual(sum(n["self_bytes"] for n in rss["nodes"]), 8192)
        self.assertEqual(rss["ledger"]["mapping"], 7872)
        self.assertIsNone(rss["ledger"]["collector"])

    def test_reject_conflicting_or_overlapping_evidence(self):
        for key in ("malloc_requested_bytes", "mapping_residual_rss_bytes", "unattributed_rss_bytes"):
            raw = sample()
            raw[key] += 100
            with self.assertRaises(ValueError):
                list(adapter["convert"](raw))
        raw = sample()
        raw["remaining_vmas"] *= 2
        with self.assertRaises(ValueError):
            list(adapter["convert"](raw))

    def test_checkpoint_links_are_identity_only(self):
        report = dict(package="test.app", pid=42, process_start_ticks=123, serial="demo", checkpoint_id="one")
        events = dict(report, events=[{"seq": 1}])
        smaps = dict(report, raw_smaps="synthetic")
        inputs = {"events": ("e", events), "smaps": ("s", smaps)}
        links = adapter["link_evidence"](report, inputs)
        self.assertEqual([link["status"] for link in links.values()], ["identity_only"] * 2)
        events["events"] = []
        smaps["process_start_ticks"] += 1
        links = adapter["link_evidence"](report, inputs)
        self.assertEqual(links["events"]["missing_or_different"], ["events"])
        self.assertEqual(links["smaps"]["missing_or_different"], ["process_start_ticks"])

    def test_reject_noninteger_tree(self):
        raw = sample()
        row = raw["nodes"][raw["roots"]["rss"]]
        row[2] = float(row[2])
        with self.assertRaises(ValueError):
            list(adapter["convert"](raw))

    def test_original_preserved_and_unknown_checkpoint_not_linked(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "test.json"
            source.write_text(json.dumps(sample()))
            target = Path(tmp) / "index"
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            adapter["archive"](source, target, {"events": ("example", {"pid": 42, "events": []})})
            self.assertEqual((target / (digest + ".evidence")).read_bytes(), source.read_bytes())
            metadata = json.loads(next(target.glob("*.summary")).read_text())
            self.assertEqual(metadata["sources"]["events"]["status"], "unmatched")


if __name__ == "__main__":
    unittest.main()
