import sys
from pathlib import Path
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools/memgraph'))
from vm_coverage import segments,syscalls,memory_info
from live_blocks import replay


class Synthetic(unittest.TestCase):
    def setUp(self):
        self.maps={(4096,8192):dict(name='',perm='rw-p',Pss=3,Rss=4)}
        self.row=dict(lo=4096,hi=8192,perm='rw-p',Pss=3,Rss=4,
                      segments=[['1000','2000','',1,2]])
        self.events={1:dict(op='mmap',args=[0,8192,0,34],ret=4096,enter=1,exit=2),
                     2:dict(op='mprotect',args=[4096,4096,3],ret=0,enter=3,exit=4)}
    def link(self):
        return segments(self.maps,[self.row],self.events,10,20)
    def test_partial_unmap(self):
        self.events[3]=dict(op='munmap',args=[8192,4096,0],ret=0,enter=5,exit=6)
        self.assertEqual(self.link()['create_single'],3)
        self.events[3]['args'][0]=4096
        with self.assertRaises(ValueError):self.link()
    def test_reuse_and_race(self):
        self.events[3]=dict(self.events[1],enter=5,exit=6)
        with self.assertRaises(ValueError):self.link()
        self.events[3].update(enter=11,exit=12)
        with self.assertRaises(ValueError):self.link()
    def test_missing_and_failure(self):
        self.events[2]['ret']=2**64-1
        with self.assertRaises(ValueError):self.link()
        self.row['segments'][0][3:]=[None,None]
        self.assertEqual(self.link()['create_unknown'],3)
    def test_event_gap(self):
        with self.assertRaises(ValueError):syscalls('start 10 1\nE 11 1 222 0 1000 3 22 0 0',1)
    def test_graphics(self):
        text="""MEMINFO in pid 3 [app]
Gfx dev 9 9 0 0 9
EGL mtrack 6 6 0 0 6
GL mtrack 1 1 0 0 1
Other 20 20 0 2 30
TOTAL 38 36 0 2 46
App Summary
Graphics: 16"""
        self.assertEqual(memory_info(text,3,'app')['pss'],38)
        with self.assertRaises(ValueError):memory_info(text.replace('Graphics: 16','Graphics: 17'),3,'app')
        with self.assertRaises(ValueError):memory_info(text,4,'app')
    def block(self,seq,op,key,**kw):
        return dict(dict(process='pid-start',seq=seq,op=op,id=key,ok=True,
                         handle=64,domain='block',requested=12,stack=['frame']),**kw)
    def test_realloc(self):
        events=[self.block(1,'allocate','pool',domain='pool',requested=512),
                self.block(2,'allocate','a'),self.block(3,'resize','b',previous='a',ok=False)]
        self.assertEqual(replay('pid-start',events)['block',('frame',)],12)
        events.append(self.block(4,'resize','c',previous='a',requested=16))
        self.assertEqual(replay('pid-start',events)['block',('frame',)],16)
        events.extend([self.block(5,'release','c'),self.block(6,'allocate','d',stack=[])])
        self.assertEqual(replay('pid-start',events)['block',('缺栈待查',)],12)
        with self.assertRaises(ValueError):replay('pid-start',events+[self.block(7,'release','c')])
    def test_gpu_alias(self):
        events=[self.block(1,'allocate','gpu',domain='gpu'),self.block(2,'alias','tex',owner='gpu')]
        self.assertEqual(replay('pid-start',events)['gpu',('frame',)],12)
        with self.assertRaises(ValueError):replay('pid-start',events+[self.block(3,'release','gpu')])
        events.extend([self.block(3,'unbind','tex'),self.block(4,'release','gpu')])
        self.assertFalse(replay('pid-start',events))
        with self.assertRaises(ValueError):replay('other',events)
        with self.assertRaises(ValueError):replay('pid-start',events[1:])


if __name__=='__main__':
    unittest.main()
