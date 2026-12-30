"""Offline SysFirst reconciliation. No device or network access. Sizes in KiB."""
import argparse
import csv
import json
import re
from collections import Counter, defaultdict
from pathlib import Path

from system_vm import intervals, read_run
from vm_coverage import read_smaps, memory_info, require
from vm_sources import label


def descriptor(maps, a, b, v, base):
    for (lo, hi), w in maps.items():
        if not (lo <= a and b <= hi):
            continue
        if any(v[k] != w[k] for k in ('name','dev','inode','perm')):
            return False
        if v['inode']:
            return v['offset'] + a-base == w['offset'] + a-lo
        return v["offset"] == w["offset"]
    return False



def bridge(folder, out):
    config, _, events, rows, audit = read_run(folder)
    text = lambda f: (folder/f).read_text()
    maps = {k:read_smaps(text(k+'.smaps')) for k in ('early','1','8','18','28','42','after')}
    current = maps['42']
    # read_run parses smaps separately, so index by the containing interval.
    log = text('log').splitlines()
    pos = next(i for i,l in enumerate(log) if l.split()[1:3]==['42',str(config['pid'])])
    window = [round(float(l.split("b'")[1].split()[0])*1000) for l in log[pos:pos+2]]
    changes = [(x,y,i) for x,y,i in intervals(events,(window[1]+20)*1000)
               if events[i]['op'] in ('mmap','munmap','mremap')]
    attributes = [(x,y,i) for x,y,i in intervals(events,(window[1]+20)*1000)
                  if events[i]['op'] in ('mprotect','madvise')]
    regions = {}
    for key, mm in maps.items():
        gpu = [v for v in mm.values() if v['name']=='/dev/kgsl-3d0']
        regions[key] = {k:sum(v[k] for v in mm.values()) for k in ('Pss','Rss','SwapPss')}
        regions[key].update({'kgsl_'+k:sum(v[k] for v in gpu) for k in ('Pss','Rss','SwapPss')})
        regions[key]['gpu_ids'] = sorted(set((v['dev'],v['inode']) for v in gpu))
    comparisons = {}
    for f in ('before.meminfo','42.meminfo'):
        if not (folder/f).exists():
            continue
        raw = text(f)
        info = memory_info(raw,config['pid'],config['package'])
        stamp = int(re.search(r'Realtime:\s*(\d+)',raw)[1])
        track = info['egl']+info['gl']
        comparisons[f] = dict(info, realtime_ms=stamp, mtrack=track, versus={})
        for name in ('42','after'):
            v = regions[name]
            diff = info['pss']-v['Pss']
            rest = diff-track-info['swap']
            gpu_delta = info['gfx']-v['kgsl_Pss']
            comparisons[f]['versus'][name] = dict(gross=diff, after_track=diff-track,
                after_swap=rest, gfx_minus_kgsl=gpu_delta, conditional_other=rest-gpu_delta)
    result = Counter()
    detail = defaultdict(Counter)
    with (out/'gaps.csv').open('w') as fp:
        w=csv.writer(fp)
        w.writerow(['lo','hi','pss_kib','bucket','label','reason','name','descriptor_early_1_8_18_28_42_after',
                    'overlapping_lifetime_events','mmap_line','lr','pc_mapping_at_42_hint_only','stable_exec_hint','compatible_containment','first_permission_or_advice'])
        for a,b,v,n,m,_,reason,_ in rows:
            if m and events[m]['frames']:
                continue
            lo,hi = next((l,h) for l,h in current if l<=a and b<=h)
            mask=''.join('1' if descriptor(mm,a,b,v,lo) and
                         (v['inode'] or (lo,hi) in mm) else '0' for mm in maps.values())
            history=[i for x,y,i in changes if x<b and y>a]
            lr=events[m]['lr'] if m else None
            compatible=all(any(l<=a and h>=b and all(v[k]==r[k] for k in ('name','dev','inode','perm'))
                           and (not v['inode'] or v['offset']+a-lo == r['offset']+a-l)
                           for (l,h),r in snap.items()) for snap in maps.values())
            first=next((i for x,y,i in attributes if x<b and a<y),None)
            hint=''
            stable=False
            if lr:
                pc=(int(lr,16)&0x7fffffffff)-4
                hint=next((r['name'] for (l,h),r in current.items() if l<=pc<h and 'x' in r['perm']),'')
                def exe(snap):
                    return next(((l,h,r['dev'],r['inode'],r['offset'],r['name'],r['perm'])
                                 for (l,h),r in snap.items() if l<=pc<h and 'x' in r['perm']),None)
                stable=bool(hint and len({exe(s) for s in maps.values()})==1 and
                            not any(x<=pc<y for x,y,i in changes))
            if m or history:
                group='C'
            elif mask=='1111111':
                group='B'
            else:
                group='D'
            source=label(v)
            result[group]+=n//1024
            detail[source][group]+=n//1024
            w.writerow([hex(a),hex(b),n//1024,group,source,'缺栈' if m else reason,v['name'],mask,
                        ' '.join(map(str,history)),m,lr,hint,int(stable),int(compatible),first])
    require(sum(result.values())==sum(n for _,_,_,n,m,*_ in rows if not m or not events[m]['frames'])//1024,'unbalanced')
    summary=dict(pid=config['pid'],start_ticks=config['start_ticks'],window_ms=window,regions=regions,
                 memory_info=comparisons,buckets={k:result[k] for k in 'ABCD'},by_label=detail)
    (out/'bridge.json').write_text(json.dumps(summary,ensure_ascii=False,indent=2))
    print(config['pid'],summary['buckets'],dict(detail))


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive',type=Path)
    parser.add_argument('output',type=Path)
    args=parser.parse_args()
    args.output.mkdir(parents=True,exist_ok=True)
    bridge(args.archive,args.output)
