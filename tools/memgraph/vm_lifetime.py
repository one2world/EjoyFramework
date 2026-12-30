"""Replay observed 4KiB mapping instances. No PSS is assigned by this ledger.
Event IDs are source line numbers. A moved span keeps its origin; growth,
aliases and overlapping in-flight operations are explicitly uncertain.
"""
import csv


def replay(events):
    live = []  # half-open ranges, original event, latest transition, uncertainty
    for i,e in events.items():
        op = e['op']
        a,n,arg,flags = e['args'][:4]
        result = e['ret']
        if result >= 2**64-4095 or op == 'brk':
            yield i, 'failed' if op!='brk' else 'break-return-only', []
            continue
        if op == 'mmap':
            a = result
        b = a + ((n+4095)&~4095)
        changes = []

        def cut(lo,hi,action):
            keep, touched = [], []
            for x,y,origin,last,uncertain in live:
                if x>=hi or y<=lo:
                    keep.append((x,y,origin,last,uncertain))
                    continue
                l,r = max(x,lo),min(y,hi)
                if x<l:
                    keep.append((x,l,origin,last,uncertain))
                if r<y:
                    keep.append((r,y,origin,last,uncertain))
                uncertain |= events[last]['exit'] >= e['enter']
                touched.append((l,r,origin,last,uncertain))
                changes.append((action,l,r,origin,last,uncertain))
            live[:] = keep
            return touched

        def add(action,x,y,origin,uncertain):
            if x<y:
                live.append((x,y,origin,i,uncertain))
                changes.append((action,x,y,origin,i,uncertain))

        if op=='mmap':
            old = cut(a,b,'replace')
            add('map',a,b,i,any(s[-1] for s in old))
        elif op=='munmap':
            cut(a,b,'unmap')
        elif op=='mremap':
            dest = result + ((arg+4095)&~4095)
            old = cut(a,b,'move-from')
            if flags & 4:
                add('retained-range',a,b,None,True)
            replaced = cut(result,dest,'replace-target')
            uncertain = any(s[-1] for s in replaced)
            cursor = result
            for x,y,origin,last,amb in sorted(old):
                l,r = min(dest,result+x-a),min(dest,result+y-a)
                add('unobserved-origin',cursor,l,None,True)
                add('move-to',l,r,origin,amb or uncertain)
                cursor = r
            add('growth-or-unobserved',cursor,dest,None,True)
        else:
            for x,y,origin,last,amb in cut(a,b,op):
                live.append((x,y,origin,i,amb))
        yield i, 'success', changes


def write_events(path, events):
    with path.open('w') as stream:
        writer = csv.writer(stream)
        writer.writerow(['line','thread','enter_us','exit_us','op','args_hex','return_hex',
                         'status','changes_action_lo_hi_origin_last_uncertain','stack_leaf_first'])
        for i,status,changes in replay(events):
            e=events[i]
            writer.writerow([i,e['tid'],e['enter'],e['exit'],e['op'],
                             ' '.join(map(hex,e['args'])),hex(e['ret']),status,changes,
                             ' ← '.join(f[0] for f in e['frames'])])
