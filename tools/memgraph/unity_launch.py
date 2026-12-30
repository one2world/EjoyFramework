"""Launch a local allowlisted Unity player without stack logging or forced restart."""
import json
from pathlib import Path
import subprocess
import sys
import re
import shlex

def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def android_targets(root):
    allowed = []
    for filename, system in [('android-devices.json', False), ('sysfirst.json', True)]:
        try:
            config = json.loads((root / filename).read_text())
        except (OSError, ValueError):
            continue  # deny this source only, inventory reports its error
        keys = {'serial','package','build'}
        if system:
            if isinstance(config, dict) and all(isinstance(config.get(k), str) for k in keys):
                allowed.append(dict({k:config[k] for k in keys}, system=True))
        elif isinstance(config, list):
            allowed.extend(t for t in config if isinstance(t, dict) and set(t)==keys
                           and all(isinstance(v, str) for v in t.values()))
    return allowed


def run(*args):
    return subprocess.check_output(args, timeout=25, text=True, stderr=subprocess.PIPE).strip()


def ios(root, selected):
    allowed = json.loads((root / 'memgraph-devices.json').read_text())
    check(selected in allowed and set(selected) == {'udid','bundle'}, '未授权 iOS 目标')
    udid, bundle = selected['udid'], selected['bundle']
    check(re.fullmatch('[0-9a-fA-F-]{8,64}',udid) and not udid.startswith('-')
          and re.fullmatch(r'[a-zA-Z0-9][a-zA-Z0-9.-]+',bundle), '无效 iOS 目标')
    check(udid.lower() in run('idevice_id','-l').lower().splitlines(), '所选 iPhone 已断开')
    def dvt(action, *options):
        return run('pymobiledevice3','developer','dvt',action,'--udid',udid,*options,bundle)
    def pid():
        value = dvt('process-id-for-bundle-id')
        check(value.isdecimal(), '无法确认 iOS 进程')
        return int(value)
    before = pid()
    # Explicit launch also requests foreground activation for an existing process.
    dvt('launch','--no-kill-existing')
    after = pid()
    check(after and (not before or after == before), '目标未启动或进程已更换')
    return dict(pid=after, existing=bool(before), endpoint='ios:'+udid)


def verify_android(root, selected):
    check(selected in android_targets(root), '未授权 Android 目标')
    serial, package = selected['serial'], selected['package']
    check(re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._:-]{0,100}',serial)
          and re.fullmatch(r'[A-Za-z][A-Za-z0-9_]*(?:[.][A-Za-z0-9_]+)+',package)
          and re.fullmatch('[a-f0-9]{64}',selected['build']), '无效 Android 目标')
    def shell(*args):
        return run('adb','-s',serial,'shell','-T',*args)
    apk=shell('pm','path',package)
    check(re.fullmatch(r'package:/data/app/[A-Za-z0-9._=/~+-]+/base[.]apk',apk), '未找到独立开发 APK')
    digest=shell('sha256sum',apk[8:]).split()
    check(digest and digest[0]==selected['build'], '开发包摘要不符')
    uid=shell('run-as',package,'id','-u')
    check(uid.isdecimal() and int(uid)>=10000,'无法确认可调试应用身份')
    return shell, apk, uid


def android(root, selected):
    shell, apk, uid = verify_android(root, selected)
    serial, package = selected['serial'], selected['package']
    before=shell('pidof',package,'||','true')
    check(not before or before.isdecimal(), '目标进程不唯一')
    if not before:
        lines=shell('cmd','package','resolve-activity','--brief','-a','android.intent.action.MAIN',
                    '-c','android.intent.category.LAUNCHER','-p',package).splitlines()
        check(lines and re.fullmatch(re.escape(package)+r'/[A-Za-z0-9_.$]+',lines[-1]), '无可验证的启动 Activity')
        component=lines[-1]
        check(selected in android_targets(root) and shell('pm','path',package)==apk
              and shell('run-as',package,'id','-u')==uid, '启动前安装或授权已变化')
        result=shell('am','start','-W','-n',shlex.quote(component))
        check('Error' not in result and ('Status: ok' in result or component in result), '未能启动指定开发包')
    after=shell('pidof',package)
    check(after.isdecimal() and int(after)>0 and (not before or after==before),'目标进程已更换')
    check(shell('ps','-p',after,'-o','UID,NAME').splitlines()[-1].split()==[uid,package], '启动后身份不符')
    return dict(pid=int(after), existing=bool(before), endpoint='android:'+serial+':Unity-'+package)


if __name__=='__main__':
    try:
        selected=json.load(sys.stdin)
        root=Path(sys.argv[1])
        result=(ios if 'udid' in selected else android)(root,selected)
    except FileNotFoundError:
        result={'error':'本机缺少启动工具或授权配置，请检查 pymobiledevice3、idevice_id 和 ADB'}
    except (subprocess.SubprocessError, OSError):
        result={'error':'启动或进程确认失败，请检查 USB、开发服务及授权 App'}
    except (KeyError,TypeError,ValueError) as error:
        result={'error':str(error)[:160]}
    print(json.dumps(result))
