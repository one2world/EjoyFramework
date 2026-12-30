"""Synthetic schema tests independent of Xcode and connected devices."""
import runpy
import tempfile
import unittest
from pathlib import Path

adapter = runpy.run_path(str(Path(__file__).parents[1] / "tools/platform_cpu/offline.py"))
execute = adapter["execute"]
XML = """<trace-query-result><node><schema name="time-profile"/>
<row><sample-time>100</sample-time><thread id="1" fmt="Main"><tid>5</tid>
<process id="2"><pid>10</pid></process></thread><process ref="2"/>
<weight id="3">250000</weight><tagged-backtrace id="4"><backtrace>
<frame name="leaf" addr="0x10"><binary id="5" name="game"/></frame>
<frame name="parent" addr="0x20"><binary ref="5"/></frame>
</backtrace></tagged-backtrace></row>
<row><sample-time>200</sample-time><thread ref="1"/><process ref="2"/>
<weight ref="3"/><tagged-backtrace ref="4"/></row></node></trace-query-result>"""


class TimeProfiler(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.xml = self.root / "export.xml"
        self.xml.write_text(XML)
        self.request = dict(data_dir=folder.name, source="time-profiler", file=str(self.xml))

    def test_paths_window_and_integrity(self):
        key = execute(dict(self.request, action="import"))["id"]
        q = dict(self.request, action="report", id=key, paths=True)
        group, = execute(q)["groups"]
        self.assertEqual((group["samples"], group["weight"], group["path_count"]), (2, 500000, 1))
        frames = group["paths"][0]["leaf_first"]
        self.assertEqual([f["symbol"] for f in frames], ["leaf", "parent"])
        self.assertEqual(frames[1]["image"], "game")
        selected, = execute(dict(q, tid=5, start_ns=100, end_ns=200))["groups"]
        self.assertEqual(selected["weight"], 250000)
        self.assertEqual(execute(dict(q, tid=6))["groups"], [])
        (self.root / "apple-cpu" / "time-profiler" / key / "original").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "integrity"):
            execute(q)

    def test_bad_reference_and_multi_table_are_not_published(self):
        for xml in (XML.replace('ref="4"', 'ref="9"'), XML.replace("</node>", '<schema name="time-profile"/></node>')):
            self.xml.write_text(xml)
            with self.assertRaises(ValueError):
                execute(dict(self.request, action="import"))
            self.assertFalse(list((self.root / "apple-cpu" / "time-profiler").iterdir()))


if __name__ == "__main__":
    unittest.main()
