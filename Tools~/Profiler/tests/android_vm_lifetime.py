import sys
import unittest
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools' / 'memgraph'))
from vm_lifetime import replay
from vm_sources import label


class VMTest(unittest.TestCase):
    def test_replacement_move_and_release(self):
        calls = [('mmap',4096,0,16384,0,34), ('mprotect',2**64-22,4097,4096,3,0),
                 ('mmap',8192,8192,4096,3,17), ('mremap',16384,8192,4096,4096,3),
                 ('munmap',0,16384,4096,0,0), ('munmap',0,4096,16384,0,0)]
        data = {i:dict(op=op,ret=ret,args=args,enter=i*2,exit=i*2+1)
                for i,(op,ret,*args) in enumerate(calls,1)}
        rows = list(replay(data))
        self.assertEqual(rows[1][1:], ('failed', []))
        self.assertEqual([x[3] for x in rows[3][2]], [3,1,3])
        self.assertEqual(rows[4][2], [('unmap',16384,20480,3,4,False)])
        self.assertEqual([(x[1],x[2]) for x in rows[5][2]], [(4096,8192),(12288,16384)])

    def test_labels_are_not_caller_evidence(self):
        self.assertEqual(label(dict(name='[anon:dalvik-zygote space]')), 'ART 标记')
        self.assertEqual(label(dict(name='[anon:.bss]')), '未知')
        self.assertEqual(label(dict(name='')), '未知')


if __name__=='__main__':
    unittest.main()
