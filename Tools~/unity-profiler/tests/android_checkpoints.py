"""Synthetic Dev App replay checks. Never label these as physical measurements."""
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"tools/memgraph"))
from checkpoints import replay, sampled_tree
from tempfile import TemporaryDirectory
from import_android import archive, convert

def fixture():
    events=[]
    for op in ["add","remove"]:
        for i,k in enumerate(["anon","file","requested","gpu"]):
            events.append(dict(op=op,kind=k,addr=[4096,8192,12300,7][i],bytes=[4096,4096,300,4096][i],
                               inode=42 if i==1 else 0,ts=10+len(events)*10,
                               frames=[dict(symbol=k,line=7),dict(symbol="onStart",line=2)]))
    points=[]
    for i,(name,t,seq) in enumerate([("baseline",1,0),("mapped",41,4),("touched",45,4),("released",81,8)]):
        smaps=""
        if seq==4:
            for row in ["1000-2000 rw-p 00000000 00:00 0","2000-3000 rw-s 00000000 08:02 42 pages.bin"]:
                rss=4 if i==2 else 0
                smaps+=f"{row}\nSize: 4 kB\nRss: {rss} kB\nPss: {rss} kB\n"
        smaps+="3000-4000 rw-p 00000000 00:00 0 [heap]\nSize: 4 kB\nRss: 4 kB\nPss: 4 kB\n"
        points.append(dict(id=name,seq=seq,begin=t,end=t+1,smaps=smaps,captured=f"2026-01-01T12:00:0{i}Z"))
    return dict(format="up.dev.checkpoints.v1",package="synthetic.test",pid=1,serial="fixture",
                model="Fixture",build="a"*64,session="controlled",process_start_ticks=5,points=points,events=events)


class Replay(unittest.TestCase):
    def test_sizes_and_residency(self):
        rows={(r["checkpoint"],r["basis"]):r for r in replay(fixture())}
        self.assertEqual(rows["mapped","anon"]["nodes"][0]["bytes"],4096)
        self.assertEqual(rows["mapped","anon"]["balance"]["matched"],0)
        g=rows["touched","requested"]
        self.assertEqual((g["rss"],g["balance"]["matched"],g["balance"]["residual"]),(12288,8192,4096))
        self.assertEqual(g["nodes"][0]["bytes"],300)
        self.assertEqual(rows["touched","gpu"]["nodes"][0]["bytes"],4096)
        self.assertTrue(rows["touched","smaps"]["vmas"][-1]["baseline_match"])
        for k in ("requested","anon","file","gpu"):
            self.assertEqual(rows["released",k]["nodes"][0]["bytes"],0)

    def test_archive_has_distinct_raw_evidence(self):
        with TemporaryDirectory() as tmp:
            path=Path(tmp)/"data.json"
            data=fixture()
            path.write_text(json.dumps(data))
            folder=Path(tmp)/"memgraphs"
            ids=archive(path,folder)
            self.assertEqual(archive(path,folder),ids)
            self.assertEqual(set(ids),{p.stem for p in folder.glob("*.summary")})
            rows=[json.loads(p.read_text()) for p in folder.glob("*.summary")]
            self.assertEqual(len(rows),20)
            r=next(r for r in rows if r["checkpoint"]=="touched")
            refs=r["sources"]
            self.assertEqual(json.loads((folder/(refs["events"]["evidence_id"]+".evidence")).read_text()),data["events"])
            self.assertEqual((folder/(refs["smaps"]["evidence_id"]+".evidence")).read_text(),data["points"][2]["smaps"])

    def test_sampled_tree_reconciliation(self):
        raw=dict(metric="sampled_estimated_unreleased_malloc_bytes",pid=9,source="test",trace_sha256="a"*64,
                 total_live_estimate_count=4,total_live_estimate_bytes=32,resolved_stack_estimate_bytes=30,
                 unresolved_stack_estimate_bytes=2,tree=dict(frame=None,inclusive_live_estimate_bytes=30,
                 exclusive_live_estimate_bytes=30,children=[]))
        self.assertFalse(sampled_tree(raw)["frame_counts"])
        self.assertNotIn("invert",sampled_tree(raw))
        self.assertTrue(sampled_tree(dict(raw,export_options={"invert":True}))["export_options"]["invert"])
        self.assertIsNone(sampled_tree(raw)["snapshot_run"])
        context=dict(serial="device",package="app",process_start_ticks=77,before="a",after="b")
        graph=sampled_tree(dict(raw,observation_context=context))
        snapshot=dict(context,pid=9,units="KiB (1024 bytes)",raw_smaps="fixture",mappings=[{}])
        self.assertEqual(graph["snapshot_run"],next(convert(snapshot))["run"])
        self.assertNotEqual(graph["snapshot_run"],next(convert(dict(snapshot,process_start_ticks=78)))["run"])
        self.assertEqual((graph["timing"]["before"],graph["timing"]["after"]),("a","b"))
        raw["total_live_estimate_bytes"]=31
        with self.assertRaises(ValueError):
            sampled_tree(raw)

    def test_cold_identity_and_coverage(self):
        from startup import verify_packets, require_absent, stack_coverage, mapping_summary
        with self.assertRaises(ValueError):
            require_absent([dict(pid=77)])
        for packets in ([],[dict(from_startup=False,error=False)],[dict(from_startup=True,error=True)]):
            with self.assertRaises(ValueError):
                verify_packets(packets)
        verify_packets([dict(from_startup=True,error=False)])
        nodes=[dict(parent=None,symbol="root",bytes=17,self_bytes=0),
               dict(parent=0,symbol="thread",named=True,self_bytes=4),
               dict(parent=1,symbol="?",named=False,self_bytes=2),
               dict(parent=2,symbol="malloc",named=True,self_bytes=8),
               dict(parent=1,symbol="ERROR UNWIND_INFO",named=False,self_bytes=3)]
        self.assertEqual(stack_coverage(nodes),dict(symbolized=4,partial=10,unwind=3))
        groups=mapping_summary([dict(path=p,rss_kb=8,pss_kb=3) for p in ("","/dev/kgsl-3d0","/data/app/x.so")])
        self.assertEqual(len(groups),3)
        self.assertEqual(sum(g["pss_kb"] for g in groups.values()),9)

    def test_missing_stack(self):
        doc=fixture()
        doc["events"][2]["frames"]=[]
        g=next(g for g in replay(doc) if g["basis"]=="requested" and g["checkpoint"]=="touched")
        self.assertEqual(g["balance"]["missing"][0]["bytes"],300)
        self.assertEqual(g["no_stack_malloc_count"],1)

    def test_bad_event_order_or_identity(self):
        for change in [dict(ts=100),dict(op="remove"),dict(bytes=-1),dict(inode=6)]:
            doc=fixture()
            doc["events"][0].update(change)
            with self.assertRaises(ValueError):
                list(replay(doc))

if __name__=="__main__":
    unittest.main()
