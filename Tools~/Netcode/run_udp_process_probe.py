#!/usr/bin/env python3
"""Three real child processes and real UDP, with deterministic loopback-only impairment relays."""
import sys
import argparse,heapq,ipaddress,json,os,selectors,socket,subprocess,time
from pathlib import Path
parser=argparse.ArgumentParser();parser.add_argument('--dotnet');parser.add_argument('--dll');parser.add_argument('--player');parser.add_argument('--output',required=True,type=Path);parser.add_argument('--impaired',action='store_true');parser.add_argument('--authority',action='store_true');parser.add_argument('--tick-rate',type=int,default=60);parser.add_argument('--rounds',type=int,default=1,choices=[1,2]);parser.add_argument('--prediction-faults',action='store_true');parser.add_argument('--drop-disconnects',action='store_true');parser.add_argument('--authority-blackout',action='store_true');parser.add_argument('--timeout',type=float);parser.add_argument('--first-client-role',type=int,choices=[1,2]);parser.add_argument('--player-extra-args',nargs=argparse.REMAINDER,default=[]);
parser.add_argument('--batch-inputs',action='store_true')
parser.add_argument('--mobile-jitter',action='store_true',help='106 ± 17 ms one-way, 23 drops per 1000 packets')
a=parser.parse_args()
if a.batch_inputs and (not a.authority or a.player):parser.error('--batch-inputs requires .NET --authority')
if a.mobile_jitter and a.impaired:parser.error('choose one impairment profile')
a.output.mkdir(parents=True,exist_ok=True)
sel=selectors.DefaultSelector();pending=[];serial=0;stats={'received':0,'dropped':0,'delayed':0,'duplicated':0,'bindings':[]};children=[];logs=[];relays=[];first_client_ready=False
def launch(name,*args):
 log=(a.output/(name+'.log')).open('w');logs.append(log)
 command=[a.dotnet,a.dll,*map(str,args)]
 if a.batch_inputs:command.append('--batch-inputs')
 if a.player:
  server=args[0].endswith('server');command=[a.player,'-batchmode','-nographics','--fps-mode','server' if server else 'client','--fps-port',str(args[1]),'--fps-report',str(args[2]),'--fps-role','0' if server else str(args[3]),'--fps-tick-rate',str(a.tick_rate),'--fps-rounds',str(a.rounds),'--fps-prediction-faults',str(a.prediction_faults).lower(),'-logFile',str(a.output/(name+'-unity.log'))]
 if a.player:command.extend(a.player_extra_args)
 p=subprocess.Popen(command,stdout=log,stderr=subprocess.STDOUT);children.append(p);return p
def udp():
 s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM);s.bind(('127.0.0.1',0));s.setblocking(False);stats['bindings'].append(s.getsockname());return s
def probe_pids():
    return [os.getpid()] + [p.pid for p in children if p.poll() is None]

def mac_socket_rows():
    # Limit inspection to this probe and its live children. lsof returns 1 for no matches.
    pids = probe_pids()
    result = subprocess.run(
        ['/usr/sbin/lsof', '-nP', '-a', '-p', ','.join(map(str, pids)), '-i4', '-FpfPnT'],
        capture_output=True, text=True)
    if result.returncode not in (0, 1) or result.stderr:
        raise RuntimeError('Socket audit failed: ' + result.stderr)
    rows = {}
    pid = fd = protocol = endpoint = None
    for line in result.stdout.splitlines():
        field, value = line[:1], line[1:]
        if field == 'p':
            pid = value
        elif field == 'f':
            fd, protocol, endpoint = value, None, None
        elif field == 'P':
            protocol = value.lower()
        elif field == 'n':
            endpoint = value.split('->')[0]
        if endpoint and ((protocol == 'udp' and field == 'n') or
                         (protocol == 'tcp' and line == 'TST=LISTEN')):
            address, port = endpoint.rsplit(':', 1)
            if port not in ('*', '0'):
                rows[(pid, fd)] = dict(protocol=protocol, address='0.0.0.0' if address == '*' else address, port=int(port))
    return rows

def linux_bindings():
    rows = {}
    for protocol in ('udp', 'tcp'):
        for line in Path('/proc/net', protocol).read_text().splitlines()[1:]:
            fields = line.split()
            if protocol == 'tcp' and fields[3] != '0A':
                continue
            iphex, porthex = fields[1].split(':')
            port = int(porthex, 16)
            if port:
                address = socket.inet_ntop(socket.AF_INET, int(iphex, 16).to_bytes(4, sys.byteorder))
                rows[protocol, fields[9]] = dict(protocol=protocol, address=address, port=port)
    return rows

def probe_socket_inodes():
    inodes = set()
    for pid in probe_pids():
        try:
            descriptors = list(Path('/proc', str(pid), 'fd').iterdir())
        except FileNotFoundError:
            continue  # Child exited between poll and inspection.
        for descriptor in descriptors:
            try:
                target = os.readlink(descriptor)
            except FileNotFoundError:
                continue  # Descriptor closed after enumeration.
            if target.startswith('socket:['):
                inodes.add(target[8:-1])
    return inodes

def socket_rows():
    if sys.platform == 'darwin':
        return mac_socket_rows()
    rows = linux_bindings()
    try:
        owned = probe_socket_inodes()
    except PermissionError:
        # Restricted runners cannot attribute sockets. Retain the stricter namespace check.
        stats['socketAuditScope'] = 'New namespace IPv4 UDP bindings/TCP listeners after launch (fd access denied).'
        return {key: row for key, row in rows.items() if key not in baseline}
    return {key: row for key, row in rows.items() if key[1] in owned}

baseline = set() if sys.platform == 'darwin' else set(linux_bindings())
last_audit = 0
stats['socketAuditScope'] = 'IPv4 UDP bindings/TCP listeners for the probe and its child processes via ' + (
    'lsof.' if sys.platform == 'darwin' else '/proc socket inodes.')
def audit_sockets():
 global last_audit
 if time.monotonic()-last_audit<.1:return
 last_audit=time.monotonic()
 for key,record in socket_rows().items():
  if record not in stats.setdefault('newSocketObservations',[]):stats['newSocketObservations'].append(record)
  if not ipaddress.ip_address(record['address']).is_loopback:raise RuntimeError('New non-loopback binding observed: '+str(record))
try:
 report=a.output/'server.json'
 # The next server binds a fresh ephemeral port. Ignore readiness from previous runs.
 ready=report.with_suffix('.json.ready')
 ready.unlink(missing_ok=True)
 server=launch('server','authority-server' if a.authority else 'server',0,report,*([a.tick_rate] if a.authority else []));deadline=time.monotonic()+10
 while True:
  if server.poll() is not None or time.monotonic()>deadline:raise RuntimeError('Server did not become ready')
  try:
   announcement=json.loads(ready.read_text())
   if a.player or announcement['pid']==server.pid:
    port=announcement['port'];break
  except (FileNotFoundError,json.JSONDecodeError):pass
  audit_sockets();time.sleep(.02)
 for role in [1,2]:
  down,up=udp(),udp();relay={'role':role,'down':down,'up':up,'client':None,'server':('127.0.0.1',port),'count':0,'handshakes':set(),'dataStarted':None};relays.append(relay)
  sel.register(down,selectors.EVENT_READ,(relay,False));sel.register(up,selectors.EVENT_READ,(relay,True))
  launch('client'+str(role),'authority-client' if a.authority else 'client',down.getsockname()[1],a.output/('client'+str(role)+'.json'),role,*([a.tick_rate] if a.authority else []))
 deadline=time.monotonic()+(a.timeout if a.timeout is not None else (55 if a.rounds==2 else 30))
 while any(p.poll() is None for p in children) and time.monotonic()<deadline:
  now=time.monotonic()
  audit_sockets()
  while pending and pending[0][0]<=now:
   _,_,sock,dest,data=heapq.heappop(pending);sock.sendto(data,dest)
  for key,_ in sel.select(.002):
   relay,reverse=key.data
   try:data,source=key.fileobj.recvfrom(65536)
   except BlockingIOError:continue
   if reverse:
    if source!=relay['server'] or relay['client'] is None:continue
    target,dest=relay['down'],relay['client']
   else:
    if relay['client'] is None or (a.rounds==2 and len(data)>=40 and data[5]==1 and ipaddress.ip_address(source[0]).is_loopback):relay['client']=source
    if source!=relay['client']:continue
    target,dest=relay['up'],relay['server']
   stats['received']+=1;relay['count']+=1;n=relay['count'];kind=data[5] if len(data)>=40 else 0
   if a.first_client_role and not first_client_ready:
    if relay['role']==a.first_client_role and reverse and kind==4:first_client_ready=True
    elif relay['role']!=a.first_client_role:
     stats['startupGateDrops']=stats.get('startupGateDrops',0)+1;continue
   if a.drop_disconnects and kind==8:
    stats['dropped']+=1;stats['disconnectDrops']=stats.get('disconnectDrops',0)+1;continue
   if kind==5 and relay['dataStarted'] is None:relay['dataStarted']=time.monotonic()
   age=0 if relay['dataStarted'] is None else time.monotonic()-relay['dataStarted']
   if a.authority_blackout and kind==5 and reverse and 2.5<=age<6.5:
    stats['dropped']+=1;stats['authorityBlackoutDrops']=stats.get('authorityBlackoutDrops',0)+1;continue
   if a.prediction_faults and kind==5 and not reverse and 1.5<=age<2.4:
    stats['dropped']+=1;stats['inputBlackoutDrops']=stats.get('inputBlackoutDrops',0)+1;continue
   handshake=(reverse,kind)
   if a.impaired and (n%7==0 or (kind in (1,2) and handshake not in relay['handshakes'])):
    relay['handshakes'].add(handshake);stats['dropped']+=1;continue
   delay=(.012+(n%5)*.009) if a.impaired else 0
   if a.mobile_jitter:
    if (n*347)%1000 < 23:
     stats['dropped']+=1;continue
    delay=.089+((n*17)%35)*.001
   if a.prediction_faults and kind==5 and reverse and 2.6<=age<4.4:
    delay+=1.7;stats['historyDelayPackets']=stats.get('historyDelayPackets',0)+1
   serial+=1;heapq.heappush(pending,(time.monotonic()+delay,serial,target,dest,data));stats['delayed']+=int(delay>0)
   if a.impaired and kind==5 and n%13==0:
    serial+=1;heapq.heappush(pending,(time.monotonic()+delay+.006,serial,target,dest,data));stats['duplicated']+=1
 for p in children:
  if p.poll() is None:p.kill()
  p.wait()
 reports={name:json.loads((a.output/(name+'.json')).read_text()) for name in ['server','client1','client2'] if (a.output/(name+'.json')).exists()}
 passed=len(reports)==3 and all(v['passed'] for v in reports.values()) and len({v['pid'] for v in reports.values()})==3 and all(p.returncode==0 for p in children)
 stats.update(passed=passed,batchInputs=a.batch_inputs,mobileJitter=a.mobile_jitter,impaired=a.impaired,firstClientRole=a.first_client_role,reports=reports,exitCodes=[p.returncode for p in children])
 (a.output/'result.json').write_text(json.dumps(stats,indent=2)+'\n');print(json.dumps(stats));raise SystemExit(0 if passed else 1)
except Exception as error:
 stats.update(passed=False,error=str(error),firstClientRole=a.first_client_role,exitCodes=[p.poll() for p in children])
 (a.output/'result.json').write_text(json.dumps(stats,indent=2)+'\n');print(json.dumps(stats));raise
finally:
 for p in children:
  if p.poll() is None:p.kill();p.wait()
 for relay in relays:relay['down'].close();relay['up'].close()
 for log in logs:log.close()
 sel.close()
