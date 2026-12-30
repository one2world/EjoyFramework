import sys
from pathlib import Path
import unittest
from unittest.mock import patch
from subprocess import CompletedProcess

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools/memgraph'))
import ios_details

class MemoryDetails(unittest.TestCase):
    def test_regions_and_zones_stay_separate(self):
        data=ios_details.vmmap("""REGION TYPE SIZE
Performance tool data   8K 8K 8K 0K 0K 0K 0K 1  not counted in TOTAL below
TOTAL   3M 1M 2K 0K 0K 0K 0K 42
TOTAL, minus reserved VM space   2M 1M 2K 0K 0K 0K 0K 39

MALLOC ZONE SIZE
my zone 3M 1M 1M 0K 4 8K 2K 20% 2
TOTAL   3M 1M 1M 0K 4 8K 2K 20% 2""")
        self.assertEqual(len(data["regions"]),3)
        self.assertEqual(data["regions"][0][-1],"not counted in TOTAL below")
        self.assertEqual(data["zones"][0][0],"my zone")
        self.assertEqual(data["zones"][0][-2],"20%")

    @patch('ios_details.subprocess.run')
    def test_independent_failure_and_exact_header(self, run):
        run.side_effect=[CompletedProcess([],1,"","error"),CompletedProcess([],0,"""App Footprint: 1025 B (16384 bytes per page)
Dirty Clean Reclaimable Regions Category
1024 B 5 B 0 B 9 mapped file
1024 B 5 B 0 B 9 TOTAL
""","warning")]
        data=ios_details.read(Path("test.memgraph"), Path("bin"))
        self.assertEqual([c.args[0][0].stem for c in run.call_args_list], ["xvmmap","xfootprint"])
        self.assertTrue(all(c.args[0][-1] == Path("test.memgraph") for c in run.call_args_list))
        self.assertIn("error", data["vmmap"])
        self.assertEqual(data["footprint"]["bytes"],1025)
        self.assertEqual(data["footprint"]["rows"][0],["mapped file",1024,5,0,9])
        self.assertEqual(data["footprint"]["warning"],"warning")

    def test_truncation_does_not_become_a_zero(self):
        for parser in (ios_details.vmmap,ios_details.footprint):
            with self.assertRaises(ValueError):
                parser("Footprint: 0 B")
