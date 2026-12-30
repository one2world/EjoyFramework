"""Build a disposable event index from one archived Android system report."""
import hashlib
import json
import re
import sys
import tempfile
from bisect import bisect_right
from collections import Counter
from pathlib import Path

from vm_coverage import read_smaps, require
from vm_lifetime import replay


def identity(file):
    (major, minor), inode = file
    return f'{major:02x}:{minor:02x}', str(inode)


def build(directory, key):
    from system_vm import read_run
    require(re.fullmatch('[0-9a-f]{64}', key), 'Invalid report ID')
    graph = json.loads((directory / (key+'.json')).read_text())
    require(graph['id']==key and graph['basis'] in ('system_pss_map','system_pss_state')
            and graph['run']==graph['evidence_id'], 'Invalid system ledger')

    def evidence(name):
        digest = graph['run'] if name=='events' else graph['sources'][name]['evidence_id']
        require(re.fullmatch('[0-9a-f]{64}',digest), 'Invalid evidence ID')
        file = directory / (digest+'.evidence')
        require(hashlib.sha256(file.read_bytes()).hexdigest()==digest, 'Evidence digest mismatch')
        return file.resolve()

    with tempfile.TemporaryDirectory() as tmp:
        root=Path(tmp)
        cfg=json.loads(evidence('checkpoint.json').read_text())
        stage=cfg['stage']
        require(stage.isdigit() and graph['checkpoint']==f'冷启动 +{stage}s' and
                all(cfg[k]==graph[k] for k in ('pid','start_ticks','build')) and
                cfg['package']==graph['project'], 'Checkpoint identity mismatch')
        for name in ['events','checkpoint.json','log','symbols.json','pages','after.smaps',
                     'gpu2.fd','gpu3.fd',stage+'.smaps',stage+'.meminfo',stage+'.gpu']:
            (root/name).symlink_to(evidence(name))
        _,_,events,rows,audit=read_run(root)
        maps=read_smaps((root/(stage+'.smaps')).read_text())
        require(audit['smaps']==graph['system_vm']['smaps'],'Wrong smaps total')

    starts=sorted(maps)
    by_range={}
    sums=Counter()
    for lo,hi,v,size,origin,state,reason,method in rows:
        idx=bisect_right(starts,(lo,2**64))-1
        base,end=starts[idx]
        require(base<=lo<hi<=end and v==maps[base,end] and (lo,hi) not in by_range,'VMA mismatch')
        sums[base,end]+=size
        by_range[lo,hi]=(size,origin,state,method,reason,idx)
    require(all(sums[k]==v['Pss']*1024 for k,v in maps.items()),'VMA PSS mismatch')
    links=[]
    for row in graph['vm_intervals']:
        size,m,p,method,reason,idx=by_range.pop((int(row[1],16),int(row[2],16)))
        event=m if graph['basis']=='system_pss_map' else p
        require((size,event,method)==(row[3],row[4],row[7]),'Interval mismatch')
        if event:
            e=events[event]
            require((e['op'],e['tid'],e['enter'])==(row[5],row[9],row[10]),'Event mismatch')
        links.append([idx,m,p,reason])
    require(not by_range,'Missing ranges')
    vmas=[]
    for lo,hi in starts:
        v=maps[lo,hi]
        vmas.append([hex(lo),hex(hi),v['name'],v['perm'],*identity((v['dev'],v['inode'])),
                     hex(v['offset']),v['Pss']*1024])
    records=[]
    for line,status,changes in replay(events):
        e=events[line]
        witness=identity(e['file']) if 'file' in e else None
        records.append([line,e['op'],e['tid'],e['enter'],e['exit'],[hex(x) for x in e['args']],
                        hex(e['ret']),status,witness,
                        [[action,hex(a),hex(b),origin,last,uncertain]
                         for action,a,b,origin,last,uncertain in changes]])
    result=dict(id=key,run=graph['run'],pid=cfg['pid'],start_ticks=cfg['start_ticks'],
                smaps=graph['sources'][stage+'.smaps']['evidence_id'],links=links,vmas=vmas,events=records)
    with tempfile.NamedTemporaryFile('w',dir=directory,delete=False) as out:
        json.dump(result,out,separators=(',',':'),ensure_ascii=False)
    Path(out.name).replace(directory/(key+'.vm-detail'))
    print(key,len(records),len(links),len(vmas),sum(sums.values()))


if __name__=='__main__':
    for filename in sys.argv[1:]:
        path=Path(filename)
        build(path.parent,path.stem)
