"""Local adapter for the verified, app-specific SysFirst debug kit. No user commands."""
import contextlib, hashlib, json, os, re, shutil, subprocess as sp, sys, time, uuid
from datetime import datetime, timezone
from pathlib import Path

PKG='com.EjoyGame.EjoyMoba.sysfirst'
HELPER='8ac2bbc826a524ca8294944c9bf7914ea7d2cd6a66a8bf1f6fa23832068e14dd'
BUILD='82b2a316fbb0d9e683645d2f975feeee3f6cbc44d743f3e7eae16b5bc3788a4e'

def check(ok,message):
    if not ok:
        raise ValueError(message)

def config(root):
    cfg=json.loads((root/'sysfirst.json').read_text())
    check(cfg['package']==PKG and cfg['build']==BUILD and re.fullmatch('[A-Za-z0-9._]+',cfg['serial']),'未授权的 SysFirst 开发构建')
    return cfg

def target(cfg):
    return {k:cfg[k] for k in ('package','build','serial')}

def path(cfg,k):
    return Path(os.path.expandvars(cfg[k])).resolve(strict=True)

def symbolize(folder,cfg):
    kit=path(cfg,'kit')
    llvm=path(cfg,'llvm')
    rows=(folder/'events').read_text().splitlines()
    pcs={int(p,16) for line in rows if line.startswith('E ') for p in line.split()[11:]}
    offsets={r[0].split('"')[1][1:]:int(r[1]) for r in (line.split(',') for line in (kit/'modules.h').read_text().splitlines())}
    names={}
    for line in rows:
        if not line.startswith('lib '):continue
        _,mod,lo,hi,_=line.split()
        name=mod[1:]
        check(name in offsets and Path(name).name==name,'未知镜像')
        image={'libunity.so':path(cfg,'unity'),'libil2cpp.so':path(cfg,'il2cpp')}.get(name,kit/name)
        note=sp.check_output([llvm/'llvm-readelf','-n',image],text=True,timeout=10)
        bid=re.search(r'Build ID: (\w+)',note)[1]
        base=int(lo,16)
        chosen=sorted(p for p in pcs if base<=p-4<int(hi,16))
        values=[p-4-base+offsets[name] for p in chosen]
        symbols=sp.run([llvm/'llvm-addr2line','-Cf','-e',image],input=''.join(hex(v)+'\n' for v in values),
                       text=True,capture_output=True,check=True,timeout=60).stdout.splitlines()[::2]
        check(len(chosen)==len(symbols),'符号对应失败')
        for p,v,s in zip(chosen,values,symbols):
            names['%x'%p]=[s if s!='??' else name+'+'+hex(v),name,hex(v),bid,s!='??']
    (folder/'symbols.json').write_text(json.dumps(names))
    shutil.copyfile(kit/'libc.so',folder/'libc.so')

def processor():
    configured=os.environ.get("ANDROID_TOOLS_TRACE_PROCESSOR")
    if configured:
        binary=Path(configured)
    else:
        candidates=sorted((Path.home()/'.local/share/perfetto/prebuilts').glob('trace_processor_shell-*'),key=lambda f:f.stat().st_mtime)
        check(candidates,"缺少 Trace Processor")
        binary=candidates[-1]
    check(binary.is_file() and os.access(binary,os.X_OK),"Trace Processor 不可用")
    return binary

def check_kit(cfg):
    processor()
    kit=path(cfg,'kit')
    check(all((kit/f).is_file() for f in ('observe','libc.so','modules.h')),"观察器套件不完整")
    check(hashlib.sha256((kit/'observe').read_bytes()).hexdigest()==HELPER,'专用观察器校验失败')
    check(all((path(cfg,'llvm')/f).is_file() for f in ('llvm-readelf','llvm-addr2line')),"缺少 LLVM 工具")
    check(all(path(cfg,k).is_file() for k in ('unity','il2cpp')),"缺少构建符号")

def analyze(folder,cfg,root,progress):
    from system_vm import publish
    progress('解析真实栈帧与 GPU 计数')
    symbolize(folder,cfg)
    pid=int(json.loads((folder/'checkpoint.json').read_text())['pid'])
    tp=processor()
    sql=f"select p.pid,c.ts,c.value from counter c join process_counter_track t on t.id=c.track_id join process p using(upid) where p.pid={pid} and t.name='GPU Memory'"
    (folder/'42.gpu').write_bytes(sp.check_output([tp,'-Q',sql,folder/'42.pftrace'],timeout=30))
    progress('核对 PSS、映射代次和计账区间')
    stage=folder/'derived'/'memgraphs'
    with (folder/'replay.log').open('w') as f,contextlib.redirect_stdout(f):
        publish(folder,stage,recover_leaf=True)
    dest=root/'memgraphs'
    dest.mkdir(exist_ok=True)
    key=next(p.stem for p in stage.glob('*.summary') if json.loads(p.read_text())['basis']=='system_pss_map')
    if (folder/'request.json').is_file():
        request=json.loads((folder/'request.json').read_text())
        report=json.loads((stage/(key+'.summary')).read_text())
        check(request['target']==target(cfg) and report['project']==PKG and report['build']==BUILD
              and report['pid']==request['process'] and report['start_ticks']==request['start_ticks']
              and report['sources']['request.json']['evidence_id']==hashlib.sha256((folder/'request.json').read_bytes()).hexdigest()
              and report['run']==hashlib.sha256((folder/'events').read_bytes()).hexdigest(),'新报告与采集作业不一致')
    progress('写入本机归档')
    for p in sorted(stage.iterdir(),key=lambda p:p.suffix=='.summary'):
        if not (dest/p.name).exists():os.link(p,dest/p.name)
    return key

def capture(root,cfg,body):
    check(body.get('target')==target(cfg) and body.get('confirm') is True,'需确认重启指定开发包')
    job=body.get('job','')
    check(body.get('cold') is True and re.fullmatch(r'[0-9]+-[0-9]+',job),'缺少冷启动作业标识')
    cancel=root/('.sysfirst-cancel-'+job)
    folder=root/'sysfirst-runs'/uuid.uuid4().hex
    folder.mkdir(mode=0o700,parents=True)
    def progress(msg):
        print(msg,flush=True)
        if cancel.exists():raise ValueError('已取消，保留已有证据')
    kit=path(cfg,'kit')
    helper=(kit/'observe').read_bytes()
    check(hashlib.sha256(helper).hexdigest()==HELPER,'专用观察器校验失败')
    for k in ('unity','il2cpp','llvm'):path(cfg,k)
    adb=['adb','-s',cfg['serial'],'shell','-T']
    def read(*args,**kw):
        return sp.check_output(adb+list(args),timeout=20,**kw)
    def own(*args,**kw):return read('run-as',PKG,*args,**kw)
    progress('核实 APK 摘要、调试身份及设备')
    def verify_install():
        check(not cancel.exists(),'已取消')
        apk=read('pm','path',PKG).decode().strip()
        check(re.fullmatch('package:/data/app/[A-Za-z0-9._=/~+-]+/base.apk',apk),'未找到独立开发包')
        check(read('sha256sum',apk[8:]).decode().split()[0]==BUILD,'APK 摘要不匹配')
        uid=own('id','-u').strip()
        check(uid.isdigit() and int(uid)>=10000,'无法确认开发包 UID')
        check(not cancel.exists(),'已取消')
        return apk,int(uid)
    selected=verify_install()
    uid=selected[1]
    def launcher():
        lines=read('cmd','package','resolve-activity','--brief','-a','android.intent.action.MAIN',
                   '-c','android.intent.category.LAUNCHER','-p',PKG).decode().splitlines()
        check(lines and re.fullmatch(re.escape(PKG)+r'/[A-Za-z0-9_.]+',lines[-1]),'无法确认开发包启动入口')
        return lines[-1]
    component=launcher()
    def recheck():
        check(verify_install()==selected,'选定的安装已更换，停止作业')
    model=read('getprop','ro.product.model').decode().strip()
    check(model=='2201123C','设备型号不匹配')
    check(read('sha256sum','/apex/com.android.runtime/lib64/bionic/libc.so').decode().split()[0]==hashlib.sha256((kit/'libc.so').read_bytes()).hexdigest(),'系统镜像不匹配')
    name='code_cache/up_'+folder.name
    tr=None
    def save(k,b):(folder/k).write_bytes(b)
    def log(*args):
        with (folder/'log').open('a') as f:print(datetime.now(timezone.utc).isoformat(),*args,file=f)
    def delay(deadline):
        while time.monotonic()<deadline:
            if cancel.exists():raise ValueError('已取消，观察器将在本轮时限内退出')
            time.sleep(.2)
    try:
        own('sh','-c',f"'umask 077; cat > {name} && chmod 700 {name}'",input=helper)
        check(own('sha256sum',name).decode().split()[0]==HELPER,'手机端专用观察器校验失败')
        progress('仅重启 SysFirst，核对冷启动前进程')
        recheck()
        read('am','force-stop',PKG)
        recheck()
        check(not read('pidof',PKG,'||','true').strip(),'目标进程仍存活')
        log('absent',read('cat','/proc/uptime'))
        with (folder/'events').open('wb') as stream:
            tr=sp.Popen(adb+[f'for i in $(seq 1 180);do p=$(pidof {PKG}) || continue; run-as {PKG} ./{name} "$p"; if [ $? != 2 ];then break;fi;done'],stdout=stream)
        time.sleep(.15)
        check(not cancel.exists(),'已取消')
        recheck()
        check(launcher()==component,'启动入口已变化')
        log('launch',read('cat','/proc/uptime'))
        t=time.monotonic()
        launch=read('am','start','-n',component)
        log(launch)
        check(component.encode() in launch and b'Error' not in launch,'开发包启动未确认')
        time.sleep(.22)
        pid=read('pidof',PKG).decode().strip()
        check(pid.isdigit(),'未获得唯一进程 PID')
        def ticks():return read('cat',f'/proc/{pid}/stat').split()[21]
        start=ticks()
        check(own('cat',f'/proc/{pid}/cmdline').split(b'\0')[0]==PKG.encode(),'进程包名不匹配')
        save('request.json',json.dumps(dict(job=job,target=target(cfg),cold=True,uid=uid,
            process=int(pid),start_ticks=int(start),folder=folder.name),sort_keys=True).encode())
        save('checkpoint.json',json.dumps(dict(pid=int(pid),package=PKG,start_ticks=int(start),stage='42',model=model,build=BUILD)).encode())
        def smaps():return own('cat',f'/proc/{pid}/smaps')
        save('early.smaps',smaps())
        for i in (1,8,18,28,42):
            progress(f'PID {pid} · 等待冷启动 +{i}s 检查点')
            delay(t+i)
            check(tr.poll() is None and ticks()==start and read('pidof',PKG).decode().strip()==pid,'观察器结束或进程身份变化')
            if i==42:save('before.meminfo',read('dumpsys','meminfo',pid))
            log(i,pid,read('cat','/proc/uptime'))
            save(f'{i}.smaps',smaps())
            if i in (28,42):save('gpu2.fd' if i==28 else 'gpu3.fd',own('ls','-l',f'/proc/{pid}/fd','|grep /dev/kgsl-3d0 || true'))
            if i==42:
                save('pages',own('./'+name,pid,'pages'))
                save('after.smaps',smaps())
            log('end',read('cat','/proc/uptime'),ticks())
            save(f'{i}.meminfo',read('dumpsys','meminfo',pid))
            save(f'{i}.processes',read(f'ps -A -o UID,PID,NAME |grep -F {PKG}'))
            save('anchors',read('logcat','-d','--pid='+pid,'-v','monotonic','SysFirst:I','"*:S"'))
        save('uid.processes',read(f"ps -A -o UID,PID,NAME |awk '$1=={uid}'"))
        progress('读取 Perfetto GPU 独立计数，等待事件窗口关闭')
        remote='/data/misc/perfetto-traces/up-'+folder.name
        try:
            read('perfetto','--txt','-c','-','-o',remote,input=b'buffers { size_kb: 4096 }\nduration_ms: 500\ndata_sources { config { name:"android.gpu.memory" } }')
            trace=read('cat',remote)
            check(len(trace)==int(read('stat','-c','%s',remote)),'GPU trace 不完整')
            save('42.pftrace',trace)
        finally:
            with contextlib.suppress(sp.SubprocessError):
                read('rm','-f',remote)
        check(tr.wait(timeout=30)==0 and ticks()==start,'采集未正常结束')
    finally:
        if tr and tr.poll() is None:
            tr.terminate()
            try:
                tr.wait(timeout=8)
            except sp.TimeoutExpired:
                tr.kill()
                tr.wait()
        own('rm','-f',name)
    return analyze(folder,cfg,root,progress)

if __name__=='__main__':
    try:
        root=Path(sys.argv[1]).resolve()
        if sys.argv[2]=='targets':
            devices=sp.check_output(['adb','devices'],text=True,timeout=8).splitlines()
            cfg=config(root)
            print(json.dumps(dict(devices=sum(s.endswith('\tdevice') for s in devices),configured=True,
                targets=[dict(target(cfg),system=True)] if cfg['serial']+'\tdevice' in devices else [])))
        else:
            cfg=config(root)
            check_kit(cfg)
            key=capture(root,cfg,json.load(sys.stdin))
            print('id='+key)
    except Exception as e:
        print(str(e)[:240],flush=True)
        sys.exit(1)
