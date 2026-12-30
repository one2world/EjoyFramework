import runpy
from pathlib import Path
import unittest

adapter = runpy.run_path(str(Path(__file__).parents[1] / "tools/platform_cpu/offline.py"))


def row(src="sched", ts=0, dur=10, cpu=1, utid=5):
    return dict(src=src,ts=ts,dur=dur,cpu=cpu,utid=utid,upid=1,pid=1,tid=utid,comm="test",state="Running")


class Timing(unittest.TestCase):
    def test_incomplete(self):
        g, = adapter["schedule"]([row(),row("state"),row("state",ts=10,dur=-1)],dict(start_ns=0,end_ns=20))
        self.assertEqual((g["running_match"],g["unobserved_state_ns"],g["coverage"]),(None,10,"incomplete"))

    def test_equal_duration_different_interval_or_cpu(self):
        for r in [row("state",ts=1),row("state",cpu=2)]:
            g, = adapter["schedule"]([row(),r],{})
            self.assertTrue(g["running_duration_match"])
            self.assertFalse(g["running_match"])

    def test_no_cpu_label(self):
        g, = adapter["schedule"]([row(cpu=None,utid=0),row(cpu=None,utid=0)],{})
        self.assertIsNone(g["running_ns"])
        g, = adapter["schedule"]([row(cpu=None),row("state")],{})
        self.assertIsNone(g["running_match"])
        self.assertEqual(g["running_ns"],10)

    def test_units(self):
        for e,unit in [("cpu-cycles:u","cycles"),("instructions","instructions"),("task-clock","ns"),("raw","event period")]:
            g, = adapter["samples"]([dict(event=e,pid=1,tid=2,period=190,leaf_first=[])],{})
            self.assertEqual((g["unit"],g["weight"],g["samples"]),(unit,190,1))


if __name__ == "__main__":
    unittest.main()
