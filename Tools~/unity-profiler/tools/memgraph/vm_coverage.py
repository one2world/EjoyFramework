"""Offline audit for the Android VM syscall + smaps archive. No device I/O.
All watermarks are KiB. Requested bytes and mapped length are never added to PSS.
"""
import argparse
import hashlib
import json
import re
import shutil
from collections import Counter
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_smaps(text):
    maps = {}
    current = None
    for line in text.splitlines():
        if re.match(r'^[0-9a-f]+-[0-9a-f]+ ', line):
            fields = line.split(None, 5)
            lo, hi = (int(x, 16) for x in fields[0].split('-'))
            require(lo < hi and (lo, hi) not in maps, "bad VMA")
            current = dict(name=fields[5] if len(fields) == 6 else '', perm=fields[1],
                           dev=tuple(int(v,16) for v in fields[3].split(':')),
                           inode=int(fields[4]), offset=int(fields[2],16))
            maps[lo, hi] = current
            if not current['name']:
                require(fields[3:5] == ['00:00','0'], "unexpected unnamed mapping")
        elif line.startswith(('Pss:', 'Rss:', 'SwapPss:')):
            key, value, unit = line.split()
            require(current is not None and unit == 'kB' and key[:-1] not in current, "invalid smaps")
            current[key[:-1]] = int(value)
    require(maps and all('Pss' in v and 'Rss' in v for v in maps.values()), "missing watermarks")
    return maps


def memory_info(text, pid, package):
    require(f'MEMINFO in pid {pid} [{package}]' in text, "wrong process")
    rows = {}
    for line in text.split('App Summary')[0].splitlines():
        match = re.fullmatch(r'\s*(.+?)\s+((?:\d+\s+){4}\d+(?:\s+\d+)*)\s*', line)
        if match:
            name, values = match.groups()
            require(name not in rows, "duplicate category")
            rows[name] = list(map(int, values.split()))
    total = rows.pop('TOTAL')
    require(sum(v[0] for v in rows.values()) + total[3] == total[0], "PSS accounting differs")
    require(sum(v[4] for v in rows.values()) == total[4], "RSS accounting differs")
    graphics = int(re.search(r'Graphics:\s+(\d+)', text)[1])
    gfx, egl, gl = [rows[k][0] for k in ('Gfx dev','EGL mtrack','GL mtrack')]
    require(graphics == gfx + egl + gl, "graphics composition differs")
    return dict(pss=total[0], rss=total[4], swap=total[3], graphics=graphics,
                gfx=gfx, egl=egl, gl=gl, categories={k:v[0] for k,v in rows.items()})


def syscalls(text, pid):
    pending, done = {}, {}
    ops = {'222':'mmap','215':'munmap','226':'mprotect','216':'mremap','233':'madvise','214':'brk'}
    lines = text.splitlines()
    tag, start, process = lines[0].split()
    require(tag == 'start' and int(process) == pid, "trace identity")
    tick = 0
    for i, line in enumerate(lines, 1):
        v = line.split()
        if v[0] == 'tick':
            tick = int(v[1])
        elif v[0] == 'E':
            tid = v[2]
            require(tid not in pending, "missing syscall exit")
            pending[tid] = (i, dict(op=ops[v[3]], enter=int(v[1]), tid=int(tid),
                                    args=[int(x,16) for x in v[4:10]], lr=v[11] if len(v)>11 else None))
        elif v[0] == 'X':
            require(v[2] in pending, "missing syscall entry")
            idx, e = pending.pop(v[2])
            e.update(exit=int(v[1]), ret=int(v[3],16))
            require(e['exit'] >= e['enter'] >= int(start), "clock order")
            done[idx] = e
        elif v[0] == 'skip' or (v[0]=='thread' and v[-1]!='0'):
            raise ValueError("incomplete thread observation")
    require(done and not pending, "incomplete syscall stream")
    return done, int(start), tick


def segments(maps, rows, events, begin, end):
    """Check each attributed interval against every later overlapping syscall."""
    live = {k:v for k,v in maps.items() if not v['name']}
    ranges = []
    for idx,e in events.items():
        if e['op'] in ('madvise','brk') or e['enter'] > end or e['ret'] >= 2**64-4095:
            continue
        x,n,p,*_ = e['args']
        if e['op']=='mmap':
            x = e['ret']
        ranges.append((x,x+((n+4095)&~4095),idx))
        if e['op']=='mremap':
            ranges.append((e['ret'],e['ret']+((p+4095)&~4095),idx))
    result = Counter()
    for row in rows:
        lo,hi = row['lo'],row['hi']
        v = live.pop((lo,hi))
        require(all(row[k]==v[k] for k in ('perm','Pss','Rss')), "smaps mismatch")
        if not v['Pss']:
            continue
        result['resident'] += 1
        cursor, creators, setters = lo,set(),set()
        near = [(x,y,i) for x,y,i in ranges if x<hi and y>lo]
        for a,b,_,creator,setter in row['segments']:
            a,b = int(a,16),int(b,16)
            require(cursor==a<b<=hi, "interval gap or overlap")
            cursor = b
            creators.add(creator)
            setters.add(setter)
            if creator is None:
                require(setter is None, "orphan setter")
                continue
            m = events[creator]
            require(m['op']=='mmap' and m['args'][3]&32, "not anonymous mmap")
            require(m['ret']<=a<b<=m['ret']+((m['args'][1]+4095)&~4095), "outside creation")
            last = events[setter]
            require(last['exit']<begin and last['enter']>=m['enter'], "snapshot race")
            expected = sum(i for i,c in zip((1,2,4),v['perm']) if c!='-')
            require(last['args'][2]&7==expected, "permission mismatch")
            if setter!=creator:
                x,n = last['args'][:2]
                require(last['op']=='mprotect' and x<=a<b<=x+((n+4095)&~4095), "invalid setter")
            for x,y,i in near:
                e = events[i]
                if x>=b or y<=a or e['exit']<m['enter'] or i==creator:
                    continue
                require(e['op']=='mprotect' and e['enter']>m['exit'] and
                        (i==setter or e['exit']<last['enter']), "reuse, overlap or race")
            require(m['ret']<2**64-4095 and (creator==setter or last['ret']==0), "failed syscall")
        require(cursor==hi, "incomplete VMA")
        for label,ids in [('create',creators),('state',setters)]:
            status = 'unknown' if None in ids else 'single' if len(ids)==1 else 'merged'
            result[label+'_'+status] += v['Pss']
    require(not live, "missing VMA")
    return result


def audit(folder, g):
    def evidence(k):
        expected = g['sources'][k]['evidence_id'] if k!='events' else g['evidence_id']
        data = (folder/k).read_bytes()
        require(hashlib.sha256(data).hexdigest()==expected, 'hash mismatch '+k)
        return data.decode()
    pid = g['pid']
    require(g['run']==g['evidence_id'], "different run")
    log = evidence('log').splitlines()
    launch = next(i for i,l in enumerate(log) if ' launch ' in l)
    require(' absent ' in log[launch-1], "no prior absence record")
    def us(line):
        return round(float(line.split("b'")[1].split()[0])*1e6)
    i = next(i for i,l in enumerate(log) if l.startswith(g['captured']+' '))
    stage, target = log[i].split()[1:3]
    require(int(target)==pid and ' end ' in log[i+1] and
            log[i+1].endswith("b'%d'"%g['start_ticks']), "process identity mismatch")
    begin,end = us(log[i])-10000,us(log[i+1])+20000
    events, start, tick = syscalls(evidence('events'),pid)
    require(us(log[launch])<=start<begin<end<tick,'checkpoint outside trace')
    maps = read_smaps(evidence(stage+'.smaps'))
    info = memory_info(evidence(stage+'.meminfo'),pid,g['project'])
    verified = segments(maps,json.loads(evidence('segments.json')),events,begin,end)
    anon = sum(v['Pss'] for v in maps.values() if not v['name'])
    require(g['bytes']==anon*1024==g['nodes'][0]['bytes'] and
            g['count']==verified['resident'], "tree mismatch")
    smaps = sum(v['Pss'] for v in maps.values())
    kgsl = sum(v['Pss'] for v in maps.values() if v['name']=='/dev/kgsl-3d0')
    return dict(info, smaps=smaps, anon=anon, kgsl=kgsl, pid=pid,
                gap_ms=round((start-us(log[launch]))/1000),
                residual=info['pss']-smaps-info['egl']-info['gl']-info['swap'],
                links=verified, operations=Counter(e['op'] for e in events.values()))


def publish(folder, output):
    source=folder/'ui'/'memgraphs'
    files=[]
    for path in source.glob('*.json'):
        g=json.loads(path.read_text())
        if g.get('basis') not in ('anon_pss_map','anon_pss_prot'):
            continue
        g['vm_audit']=audit(folder,g)
        files.append((path,g))
    require(files,'missing VM trees')
    dest=output/'memgraphs'
    dest.mkdir(parents=True,exist_ok=False)
    for path,g in files:
        for key in [g['evidence_id']]+[s['evidence_id'] for s in g['sources'].values()]:
            require(re.fullmatch('[a-f0-9]{64}',key), 'bad evidence key')
            filename=key+'.evidence'
            require(hashlib.sha256((source/filename).read_bytes()).hexdigest()==key,'archive digest')
            shutil.copyfile(source/filename,dest/filename)
        (dest/path.name).write_text(json.dumps(g))
        shutil.copyfile(path.with_suffix('.summary'),dest/path.with_suffix('.summary').name)
        print(g['basis'],json.dumps(g['vm_audit']))


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('output',type=Path)
    args=parser.parse_args()
    publish(args.folder,args.output)
