"""Replay a single Android 4 KiB system VM observation. Inputs remain immutable.
The tree denominator is always measured smaps PSS. No size-based spreading.
"""
import argparse
import csv
import hashlib
import json
import re
from collections import Counter
from pathlib import Path

from vm_sources import summarize
from vm_lifetime import write_events
from vm_depth import audit as depth_audit
from vm_coverage import read_smaps, memory_info, require, syscalls


def intervals(events, end):
    for idx, e in events.items():
        if e['enter']>end or e['op']=='brk' or e['ret']>=2**64-4095:
            continue
        x,n,p=e['args'][:3]
        if e['op']=='mmap':
            x=e['ret']
        yield x,x+((n+4095)&~4095),idx
        if e['op']=='mremap':
            yield e['ret'],e['ret']+((p+4095)&~4095),idx


def status(v, near, events, begin):
    if not near:
        return None,None,'未观察到创建'
    if any(events[i]['exit']>=begin for i in near):
        return None,None,'读取期间变动'
    seq=[i for i in near if events[i]['op'] not in ('mprotect','madvise')]
    if not seq:
        return None,None,'已有映射'
    mid=seq[-1]
    m=events[mid]
    if m['op']!='mmap':
        return None,None,'重映射或解除后不明'
    if any(i!=mid and events[i]['op']!='madvise' and events[i]['exit']>=m['enter']
           and events[i]['enter']<=m['exit'] for i in near):
        return None,None,'并发区间不明'
    changes=[i for i in near if events[i]['op']=='mprotect' and events[i]['enter']>m['exit']]
    state=changes[-1] if changes else mid
    if any(events[i]['exit']>=events[state]['enter'] for i in changes[:-1]):
        return None,None,'并发设权'
    perm=sum(b for b,c in zip((1,2,4),v['perm']) if c!='-')
    if events[state]['args'][2]&7!=perm or bool(m['args'][3]&1)!=(v['perm'][3]=='s'):
        return None,None,'属性不一致'
    if v['name']=='' and not (m['args'][3]&32):
        return None,None,'匿名来源不符'
    if v['name']=='/dev/kgsl-3d0':
        if m['args'][3]&32 or not v.get('gpu_match') or not v.get('file_match'):
            return None,None,'设备文件待核'
    elif v['name'] and not (m['args'][3]&32) and not (v.get('file_match') and v.get('offset_match')):
        return None,None,'文件描述符代次未核'
    return mid,state,'映射事件'


def reconcile(first, second, pages, events, begin, end, gpu_fds):
    regions=list(intervals(events,end))
    for (lo,hi),v in first.items():
        if v['Pss']==0:
            continue
        candidates=[(a,b,i) for a,b,i in regions if a<hi and b>lo]
        boundaries=sorted({lo,hi}|{c for a,b,i in candidates for c in (a,b) if lo<c<hi})
        parts=[]
        for a,b in zip(boundaries,boundaries[1:]):
            near=[i for x,y,i in candidates if x<=a and y>=b]
            ids=[i for i in near if events[i]['op']=='mmap']
            gpu_match=bool(ids and events[ids[-1]]['args'][4] in gpu_fds and
                           'libgsl.so' in events[ids[-1]].get('modules',[]))
            e=events[ids[-1]] if ids else {}
            fid=e.get('file')
            file_match=fid is not None and fid==(v['dev'],v['inode'])
            offset_match=file_match and e['args'][5]+a-e['ret']==v['offset']+a-lo
            m,p,reason=status(dict(v,gpu_match=gpu_match,file_match=file_match,
                                   offset_match=offset_match),near,events,begin)
            parts.append((a,b,m,p,reason))
        bits=pages.get((lo,hi),'')
        stable=(v==second.get((lo,hi)) and v['Pss']==v['Rss'] and
                len(bits)*4096==hi-lo and bits.count('1')*4==v['Rss'] and
                all(events[i]['exit']<begin for _,_,i in candidates))
        if stable:
            for a,b,m,p,reason in parts:
                n=bits[(a-lo)//4096:(b-lo)//4096].count('1')*4096
                if n:
                    yield a,b,v,n,m,p,reason,'驻留位核对'
        else:
            creators={x[2] for x in parts}
            setters={x[3] for x in parts}
            m=next(iter(creators)) if len(creators)==1 else None
            p=next(iter(setters)) if len(setters)==1 else None
            note=parts[0][4] if len(creators)==1 else '多个来源'
            yield lo,hi,v,v['Pss']*1024,m,p,note,'整段 PSS'


def tree(entries, events):
    nodes=[]
    edges={}
    def add(parent, name, module='', offset=None, uuid=None, named=False):
        nodes.append(dict(parent=parent,symbol=name,module=module,offset=offset,uuid=uuid,
                          named=named,bytes=0,count=0,self_bytes=0,self_count=0))
        return len(nodes)-1
    add(None,'Root')
    totals=Counter()
    paths=[]
    for group,idx,size,reason,method in entries:
        j=0
        frames=events[idx]['frames'] if idx else []
        totals['linked' if frames else 'unknown']+=size
        totals[method]+=size
        path=[(group,'',None,None,False)]
        if frames:
            path.extend(reversed(frames))
            path.append((events[idx]['op'],'系统调用',None,None,True))
        else:
            path.append(('未归因 · '+('调用栈缺失' if idx else reason),'',None,None,False))
        positions=[]
        for frame in path:
            k=(j,*frame)
            if k not in edges:
                edges[k]=add(j,*frame)
            j=edges[k]
            positions.append(j)
        paths.append(positions)
        nodes[j]['self_bytes']+=size
        nodes[j]['self_count']+=1
    for n in reversed(nodes):
        for key in ('bytes','count'):
            n[key]+=n['self_'+key]
            if n['parent'] is not None:
                nodes[n['parent']][key]+=n[key]
    return nodes,totals,paths


def read_run(d):
    config=json.loads((d/'checkpoint.json').read_text())
    pid=config['pid']
    t=config['stage']
    def read(k):
        return (d/k).read_text()
    events,start,tick=syscalls(read('events'),pid)
    lines=read('events').splitlines()
    frames=json.loads(read('symbols.json'))
    for idx,e in events.items():
        prev=lines[idx-2].split()
        if prev[0]=='fd' and e['op']=='mmap':
            require(int(prev[1])==e['tid'] and int(prev[2])==e['args'][4],'bad FD witness')
            e['file']=(tuple(int(x,16) for x in prev[3].split(':')),int(prev[4]))
        e['frames']=[]
        for pc in lines[idx-1].split()[11:]:
            if pc not in frames:
                break
            e['frames'].append(frames[pc])
        e['modules']=[f[1] for f in e['frames']]
    log=read('log').splitlines()
    i=next(i for i,l in enumerate(log) if l.split()[1:3]==[t,str(pid)])
    def timestamp(line):
        return round(float(line.split("b'")[1].split()[0])*1e6)
    require(log[i+1].endswith("b'%d'"%config['start_ticks']),"wrong process lifetime")
    begin,end=timestamp(log[i])-10000,timestamp(log[i+1])+20000
    launch=timestamp(next(l for l in log if ' launch ' in l))
    pages={}
    for l in read('pages').splitlines():
        a,b,c=l.split()
        if a=='time':
            p0,p1=int(b),int(c)
        else:
            require(set(c)<={'0','1'},'invalid presence bitmap')
            pages[int(a,16),int(b,16)]=c
    require(launch<=start<begin<=p0<=p1<=end<tick,'incomplete window')
    maps=read_smaps(read(t+'.smaps'))
    after=read_smaps(read('after.smaps'))
    info=memory_info(read(t+'.meminfo'),pid,config['package'])
    require(all(int(k)==4 for k in re.findall(r'KernelPageSize:\s+(\d+)',read(t+'.smaps'))),'expected 4 KiB pages')
    gpu_fds=set.intersection(*[set(int(x.split()[-3]) for x in read(f).splitlines()
                                   if x.endswith('/dev/kgsl-3d0')) for f in ('gpu2.fd','gpu3.fd')])
    rows=list(reconcile(maps,after,pages,events,begin,end,gpu_fds))
    total=sum(v['Pss']*1024 for v in maps.values())
    require(sum(r[3] for r in rows)==total,'smaps conservation failed')
    gpu=list(csv.DictReader(read(t+'.gpu').splitlines()))
    require(len(gpu)==1 and int(gpu[0]['pid'])==pid and end<int(gpu[0]['ts'])/1000<tick,'GPU window')
    audit=dict(pss=info['pss'],rss=info['rss'],swap=info['swap'],graphics=info['graphics'],
               gfx=info['gfx'],egl=info['egl'],gl=info['gl'],smaps=total//1024,
               driver=int(float(gpu[0]['value'])),gap=round((start-launch)/1000),
               gpu_delay=round(int(gpu[0]['ts'])/1e6-begin/1000),
               operations=Counter(e['op'] for e in events.values()),
               categories=info['categories'],kgsl=sum(r[3] for r in rows if r[2]['name']=='/dev/kgsl-3d0'),
               anonymous=sum(r[3] for r in rows if not r[2]['name']))
    return config,log[i].split()[0],events,rows,audit


def group(name):
    if not name:
        return '无路径匿名映射'
    if name=='/dev/kgsl-3d0':
        return 'GPU · kgsl 映射'
    if name.startswith('[anon:'):
        return '具名匿名映射'
    if name.startswith('/dev/'):
        return '其他设备映射'
    if name.startswith('/'):
        return '文件映射'
    return '其他映射'


def publish(d,dest,*,recover_leaf=False):
    config,time,events,rows,audit=read_run(d)
    derived = dest.parent if recover_leaf else d
    derived.mkdir(parents=True,exist_ok=True)
    recovered = {}
    if recover_leaf:
        from vm_leaf import recover
        recovered = recover(d,config,events,rows,list(intervals(events,10**18)))
        with (derived/'leaf.csv').open('w') as stream:
            w=csv.writer(stream)
            w.writerow(['line','call_pc','module','file_offset','device','inode','pss_bytes'])
            for idx,data in sorted(recovered.items()):
                w.writerow([idx,*data,sum(r[3] for r in rows if r[4]==idx)])
    write_events(derived/"lifecycle.csv",events)
    t=config['stage']
    dest.mkdir(parents=True,exist_ok=True)
    def save(k):
        data=(d/k).read_bytes()
        h=hashlib.sha256(data).hexdigest()
        file=dest/(h+'.evidence')
        if not file.exists():
            file.write_bytes(data)
        require(hashlib.sha256(file.read_bytes()).hexdigest()==h,'evidence mismatch')
        return h
    run=save('events')
    sources={k:dict(evidence_id=save(k),status='session') for k in
             ('log','pages','symbols.json','checkpoint.json','gpu2.fd','gpu3.fd','after.smaps',
              t+'.smaps',t+'.meminfo',t+'.gpu',t+'.pftrace')}
    for k in ('request.json','early.smaps','anchors','uid.processes','before.meminfo',t+'.processes'):
        if (d/k).exists():
            sources[k]=dict(evidence_id=save(k),status='session')
    if recovered:
        for k in ('libc.so','1.smaps','8.smaps','18.smaps','28.smaps'):
            sources[k]=dict(evidence_id=save(k),status='session')
    with (derived/'system.csv').open('w') as f:
        w=csv.writer(f)
        w.writerow(['start','end','mapping','PSS bytes','mmap line','state line','source','method',
                    'mmap length','last length','creation leaf first','state leaf first'])
        for a,b,v,n,m,p,note,method in sorted(rows,key=lambda r:-r[3]):
            w.writerow([hex(a),hex(b),v['name'],n,m,p,note,method]+
                       [events[i]['args'][1] if i else None for i in (m,p)]+
                       [' ← '.join(x[0] for x in events[i]['frames']) if i else '' for i in (m,p)])
    for basis in ['system_pss_map','system_pss_state']:
        entries=[]
        for a,b,v,n,m,p,note,method in rows:
            idx=m if basis.endswith('map') else p
            entries.append((group(v['name']),idx,n,'多次设权' if not idx and m else note,method))
        nodes,counts,paths=tree(entries,events)
        split=summarize(d,rows,events,4 if basis.endswith('map') else 5,derived/(basis+'.csv'))
        require(split['stacked']==counts['linked'] and
                split['system_only']+split['missing']==counts['unknown'],'source split mismatch')
        if recovered:
            split['leaf_bytes']=sum(n for _,idx,n,_,_ in entries if idx in recovered)
        if recover_leaf:
            depth=depth_audit(d,derived/(basis+'.depth.csv'),config,events,rows,
                              4 if basis.endswith('map') else 5)
            require(depth['no_frame']==counts['unknown'],'missing frames differ')
            split['depth']={k:depth[k] for k in ('thread_entry','thread_entry_named','partial','one_site')}
        records=[]
        for (a,b,v,n,m,p,note,method),positions,(_,idx,_,reason,_) in zip(rows,paths,entries):
            event=events.get(idx)
            records.append([positions,hex(a),hex(b),n,idx,event['op'] if event else None,
                            event['args'][1] if event else None,method,reason,
                            event['tid'] if event else None,event['enter'] if event else None])
        records.sort(key=lambda r:-r[3])
        require(nodes[0]['bytes']==audit['smaps']*1024,'tree mismatch')
        gpu_linked=sum(n for group_name,idx,n,_,_ in entries if group_name=='GPU · kgsl 映射' and idx and events[idx]['frames'])
        key=hashlib.sha256(json.dumps([run,basis,sources]+(['depth-v1'] if recover_leaf else []),sort_keys=True).encode()).hexdigest()
        meta=dict(schema=1,root=0,id=key,filename=key+'.json',platform='Android',project=config['package'],model=config['model'],
                  build=config['build'],pid=config['pid'],start_ticks=config['start_ticks'],run=run,captured=time,
                  source='Android VM + smaps + pagemap',sampling='系统 PSS · 逐段对账',basis=basis,
                  domain='process.smaps.pss',observation='cold_vm',checkpoint='冷启动 +'+t+'s',
                  invert=False,evidence_id=run,sources=sources,bytes=nodes[0]['bytes'],count=nodes[0]['count'],
                  system_vm=dict(audit,gpu_linked=gpu_linked,split=split,**counts),nodes_count=len(nodes),unresolved=sum(not r['named'] for r in nodes[1:]),
                  confidence='只统计主进程 smaps PSS。无事件区间保留在树中，创建和最后设权共用同一账本。')
        (dest/(key+'.summary')).write_text(json.dumps(meta,ensure_ascii=False))
        (dest/(key+'.json')).write_text(json.dumps(dict(meta,nodes=nodes,vm_intervals=records),ensure_ascii=False))
        from vm_detail import build as build_detail
        build_detail(dest,key)
        print(key,basis,counts)
        for r in nodes:
            if r['parent']==0:
                print(r['symbol'],r['bytes']//1024)
    print(audit)


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('output',type=Path)
    parser.add_argument('--recover-leaf',action='store_true',help='Use validated SysFirst mmap LR evidence and keep derived files in output')
    args=parser.parse_args()
    publish(args.folder,args.output/'memgraphs',recover_leaf=args.recover_leaf)
