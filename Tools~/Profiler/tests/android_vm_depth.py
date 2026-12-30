import sys
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'/'memgraph'))
from vm_depth import depth


class Depth(unittest.TestCase):
    def test_evidence(self):
        frames = [[name,'libc.so','0x1','build',True] for name in
                  ['__pthread_start(void*)','__start_thread']]
        e=dict(tid=11,frames=frames)
        self.assertEqual(depth(e,1,[1,2]),'thread_entry')
        self.assertEqual(depth(e,11,[1,2]),'partial')
        self.assertEqual(depth(e,1,[1,2,3]),'partial')
        self.assertEqual(depth(dict(e,frames=frames[-1:]),1,[1]),'one_site')
        self.assertEqual(depth(dict(e,frames=[]),1,[1]),'no_frame')
        frames[-1][3]='other'
        self.assertEqual(depth(e,1,[1,2]),'partial')


if __name__=='__main__':
    unittest.main()
