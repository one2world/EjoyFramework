"""Conservative recovery for SysFirst AArch64 Bionic leaf mmap observations.
Only one return site is available. Never infer a parent or a function name.
"""
import hashlib
from pathlib import Path

from vm_coverage import read_smaps

# Both archived libc copies were inspected with llvm-objdump. In this exact
# build mmap begins with BTI, MOV X8,#222 and SVC without touching X30.
LIBC_SHA = 'fbec6160da8345e628b90851afd36043397e57520559c55d5aec5d06642db450'
STUB = bytes.fromhex('5f2403d5 c81b80d2 010000d4')


def recover(folder, config, events, rows, spans):
    libc = folder/'libc.so'
    if not libc.is_file():
        return {}
    image = libc.read_bytes()
    if hashlib.sha256(image).hexdigest()!=LIBC_SHA or image[0xc4720:0xc472c]!=STUB:
        return {}
    pid = str(config['pid'])
    stages = ['1','8','18','28','42']
    log = (folder/'log').read_text().splitlines()
    bounds = {}
    for stage in stages:
        pair = [i for i,l in enumerate(log) if l.split()[1:3]==[stage,pid]]
        if len(pair)!=1 or not (folder/(stage+'.smaps')).exists():
            return {}
        j = pair[0]
        if not log[j+1].endswith("b'%d'"%config['start_ticks']):
            return {}
        # Uptime samples are printed at 10ms resolution. Use a guard on both ends.
        bounds[stage] = (int(float(log[j].split("b'")[1].split()[0])*1e6)-20000,
                         int(float(log[j+1].split("b'")[1].split()[0])*1e6)+20000)
    snapshots = [read_smaps((folder/(s+'.smaps')).read_text()) for s in stages]
    raw = (folder/'events').read_text().splitlines()
    relevant = [(x,y) for x,y,i in spans if events[i]['op']!='madvise'
                and events[i]['exit']>=bounds['1'][0]]
    def executable(pc):
        if any(x<=pc<y for x,y in relevant):
            return None
        descriptors = set()
        for mm in snapshots:
            for (lo,hi),v in mm.items():
                if lo<=pc and pc+4<=hi and v['perm']=='r-xp' and v['inode'] and v['name'].endswith('.so'):
                    descriptors.add((lo,hi,v['dev'],v['inode'],v['name'],v['offset']))
                    break
            else:
                return None
        return descriptors.pop() if len(descriptors)==1 else None

    recovered = {}
    for idx in {r[4] for r in rows if r[4]}:
        e = events[idx]
        if e['frames'] or e['op']!='mmap' or not e['lr']:
            continue
        if not (bounds['1'][1]<e['enter']<=e['exit']<bounds['42'][0]):
            continue
        at = int(raw[idx-1].split()[10],16)-4
        pc = int(e['lr'],16)-4
        if pc<=0 or pc%4:
            continue
        stub, caller = executable(at), executable(pc)
        if not stub or not caller or stub[4]!='/apex/com.android.runtime/lib64/bionic/libc.so':
            continue
        if at-stub[0]+stub[5]!=0xc4728:
            continue
        module = caller[4]
        offset = hex(pc-caller[0]+caller[5])
        # No build ID for the caller: do not create a cross-capture identity.
        e['frames'] = [(f'单帧 LR · {Path(module).name} + {offset}',module,offset,None,False)]
        recovered[idx] = (hex(pc),caller[4],offset,caller[2],caller[3])
    return recovered
