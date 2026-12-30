"""Disjoint labels for smaps PSS without a witnessed call stack."""
import csv
from collections import Counter
from vm_coverage import read_smaps


def label(v):
    name = v['name']
    if name.startswith('[anon:dalvik-'):
        return 'ART 标记'
    if name.startswith('/memfd:jit-cache'):
        return 'JIT 缓存'
    if name.startswith('[anon:scudo:'):
        return 'Scudo 标记'
    if name.startswith(('[anon:stack_and_tls:', '[anon:thread signal stack]')):
        return '线程栈与 TLS 标记'
    if name.startswith('[anon:bionic_alloc_'):
        return 'Bionic 标记'
    if name.startswith('[anon:linker'):
        return '动态链接器标记'
    if name.startswith('/dev/'):
        return '设备路径'
    if name.startswith('/') and v['inode'] and not name.startswith('/memfd:'):
        return '文件路径'
    if name.startswith(('[stack', '[vdso]', '[vvar]')):
        return '内核标记'
    return '未知'


def summarize(folder, rows, events, column, output):
    early = read_smaps((folder/'early.smaps').read_text()) if (folder/'early.smaps').exists() else {}
    totals = Counter()
    with output.open('w') as stream:
        writer = csv.writer(stream)
        writer.writerow(['start','end','pss_bytes','source','mapping','event','reason','same_early_descriptor'])
        for row in rows:
            a,b,v,n,m,p,reason,method = row
            idx = row[column]
            if idx and events[idx]['frames']:
                totals['已关联栈'] += n
                continue
            kind = label(v)
            totals[kind] += n
            # Same descriptor is a snapshot comparison, never proof of uninterrupted life.
            match = any(lo <= a and b <= hi and all(old[k] == v[k] for k in
                        ('dev','inode','name','perm','offset')) for (lo,hi),old in early.items())
            writer.writerow([hex(a),hex(b),n,kind,v['name'],idx,
                             '缺栈' if idx else ('多次设权' if m else reason),
                             int(match) if early else ''])
    linked = totals.pop('已关联栈', 0)
    unknown = totals.pop('未知', 0)
    return dict(stacked=linked, system_only=sum(totals.values()), missing=unknown, labels=dict(totals))
