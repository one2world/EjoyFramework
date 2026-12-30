"""System mapping replay with a synthetic two-page, one-resident-page VMA."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools' / 'memgraph'))
from system_vm import reconcile, tree


def event(op, start, ret, *args):
    return dict(op=op, enter=start, exit=start + 1, ret=ret, args=args, frames=[])


class SystemVM(unittest.TestCase):
    def setUp(self):
        self.key = (4096, 12288)
        self.v = dict(name='', perm='rw-p', Pss=4, Rss=4, dev=(0, 0), inode=0, offset=0)
        self.events = {1: event('mmap', 1, 4096, 0, 8192, 0, 34, -1, 0),
                       2: event('mprotect', 3, 0, 4096, 4096, 3),
                       3: event('mprotect', 5, 0, 8192, 4096, 3)}

    def replay(self, bits='01', **after):
        rows = list(reconcile({self.key: self.v}, {self.key: dict(self.v, **after)},
                              {self.key: bits}, self.events, 20, 30, set()))
        self.assertEqual(sum(r[3] for r in rows), self.v['Pss'] * 1024)
        return [r[4:6] for r in rows]

    def test_present_page_and_ambiguous_state(self):
        self.assertEqual(self.replay(), [(1, 3)])
        self.assertEqual(self.replay('10'), [(1, 2)])
        self.assertEqual(self.replay(''), [(1, None)])
        self.assertEqual(self.replay(Rss=8), [(1, None)])
        self.v['Pss'] = 2
        self.assertEqual(self.replay(), [(1, None)])

    def test_unmap_reuse_and_failed_call(self):
        self.events[4] = event('munmap', 7, 0, 8192, 4096, 0)
        self.assertEqual(self.replay(), [(None, None)])
        self.events[5] = event('mmap', 9, 8192, 0, 4096, 3, 34, -1, 0)
        self.events[6] = event('mprotect', 11, 2**64 - 1, 8192, 4096, 0)
        self.assertEqual(self.replay(), [(5, 5)])
        self.events[7] = event('munmap', 21, 0, 4096, 8192, 0)
        self.assertEqual(self.replay(), [(None, None)])

    def test_file_identity_and_offset(self):
        self.v.update(name='/lib.so', dev=(1, 2), inode=12)
        self.events[1].update(args=(0, 8192, 0, 2, 7, 0), file=((1, 2), 11))
        self.assertEqual(self.replay(), [(None, None)])
        self.events[1]['file'] = ((1, 2), 12)
        self.assertEqual(self.replay(), [(1, 3)])
        self.v['offset'] = 4096
        self.assertEqual(self.replay(), [(None, None)])

    def test_missing_frames_conserved(self):
        self.events[1]['frames'] = [('f', 'unity', 8, None, True)]
        nodes, totals, paths = tree([('a', i, 4096, '', 'test') for i in (1, 2)], self.events)
        self.assertEqual((nodes[0]['bytes'], totals['linked'], totals['unknown']), (8192, 4096, 4096))
        self.assertEqual(sum(nodes[p[-1]]['self_bytes'] for p in paths), 8192)


if __name__ == '__main__':
    unittest.main()
