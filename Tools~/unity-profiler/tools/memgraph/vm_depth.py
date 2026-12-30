"""Classify recorded return chains without inventing missing caller frames."""
import csv
from collections import Counter

from vm_coverage import require


def depth(event, pid, raw):
    frames = event['frames']
    if not frames:
        return 'no_frame'
    if len(frames) == 1:
        return 'one_site'
    parent, root = frames[-2:]
    if (event['tid'] != pid and len(raw) == len(frames) < 64
            and root[:2] == ['__start_thread', 'libc.so']
            and parent[:2] == ['__pthread_start(void*)', 'libc.so']
            and root[3] and root[3] == parent[3] and root[4] and parent[4]):
        return 'thread_entry'
    return 'partial'


def audit(folder, output, config, events, rows, column):
    raw = (folder/'events').read_text().splitlines()
    counts = Counter()
    with output.open('w') as f:
        w = csv.writer(f)
        w.writerow(['lo','hi','pss_bytes','event','tid','quality','decoded','raw',
                    'named','last_frame','module','offset','build_id'])
        for row in rows:
            a,b,_,n = row[:4]
            idx = row[column]
            event = events.get(idx)
            chain = event['frames'] if event else []
            pcs = raw[idx-1].split()[11:] if idx else []
            kind = depth(event,config['pid'],pcs) if event else 'no_frame'
            counts[kind] += n
            named = sum(bool(x[4]) for x in chain)
            if kind=='thread_entry' and named==len(chain):
                counts['thread_entry_named'] += n
            w.writerow([hex(a),hex(b),n,idx,event['tid'] if event else None,kind,
                        len(chain),len(pcs),named,*(chain[-1][:4] if chain else ['']*4)])
    require(sum(counts[k] for k in ('thread_entry','partial','one_site','no_frame'))==
            sum(r[3] for r in rows),'stack accounting failed')
    return counts
