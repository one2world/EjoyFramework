"""Real adapter, fake subprocess boundary. No adb service, application or hardware."""
import hashlib
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools/memgraph'))
import sysfirst as adapter


class Binding(unittest.TestCase):
    def attempt(self, fail):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/'observe').write_bytes(b'test')
            (root/'libc.so').write_bytes(b'test')
            digest=hashlib.sha256(b'test').hexdigest()
            cfg=dict(serial='selected',package=adapter.PKG,build=adapter.BUILD,
                     kit=tmp,llvm=tmp,il2cpp=tmp,unity=tmp)
            body=dict(job='1-1',target=adapter.target(cfg),cold=True,confirm=True)
            checks=0
            actions=[]
            def fake(cmd,**kw):
                nonlocal checks
                self.assertEqual(cmd[:5],['adb','-s','selected','shell','-T'])
                args=cmd[5:]
                if args[0]=='run-as':
                    self.assertEqual(args[1],adapter.PKG)
                    args=args[2:]
                if args[0]=='pm':
                    self.assertEqual(args,['pm','path',adapter.PKG])
                    checks+=1
                    if fail==checks:
                        return b''
                    if fail=='disconnect' and checks==2:
                        raise adapter.sp.CalledProcessError(1,cmd)
                    return b'package:/data/app/test/base.apk'
                if args[0]=='sha256sum':
                    if args[1].endswith('apk'):
                        return b'changed' if fail=='replaced' and checks==3 else adapter.BUILD.encode()
                    return digest.encode()
                if args[0]=='cmd':
                    return b'other.app/.Main' if fail=='other' else (adapter.PKG+'/.Main').encode()
                if args[0]=='id':
                    return b'10991'
                if args[0]=='getprop':
                    return b'2201123C'
                if args[0]=='am':
                    actions.append(args)
                    if args[1]=='start':
                        if fail=='start-disconnect':
                            raise adapter.sp.CalledProcessError(1,cmd)
                        return ('Starting: Intent { cmp='+args[-1]+' }').encode()
                if args[0]=='pidof':
                    self.assertEqual(args[1],adapter.PKG)
                    if fail=='pid-reused' and len(actions)>1:return b'999'
                    return b'999' if fail=='wrong-process' else b''
                if args[0]=='cat' and args[-1].endswith('/stat'):
                    return b'0 '*21+b'100'
                if args[0]=='cat' and args[-1].endswith('cmdline'):
                    return b'com.miui.home'
                return b''
            with patch.object(adapter,'HELPER',digest), patch.object(adapter.sp,'check_output',side_effect=fake),patch.object(adapter.sp,'Popen') as observer:
                with self.assertRaises((ValueError,adapter.sp.CalledProcessError)):
                    adapter.capture(root,cfg,body)
                if fail in ('pid-reused','start-disconnect','no-pid'):
                    observer.assert_called_once()
                    cmd=observer.call_args.args[0]
                    self.assertEqual(cmd[:5],['adb','-s','selected','shell','-T'])
                    self.assertIn('pidof '+adapter.PKG,cmd[5])
                    self.assertNotIn('launcher',cmd[5])
                else:
                    observer.assert_not_called()
            return actions

    def test_lost_before_stop(self):
        for failure in (1,2,'disconnect','other'):
            self.assertEqual(self.attempt(failure),[])

    def test_lost_after_stop_no_relaunch(self):
        for failure in (3,'replaced','wrong-process'):
            self.assertEqual(self.attempt(failure),[['am','force-stop',adapter.PKG]])

    def test_no_relaunch_fallback_when_launch_or_pid_fails(self):
        for failure in ('start-disconnect','no-pid','pid-reused'):
            self.assertEqual(self.attempt(failure),[
                ['am','force-stop',adapter.PKG],
                ['am','start','-n',adapter.PKG+'/.Main']])

if __name__=='__main__':
    unittest.main()
