import sys
import unittest
import json
from unittest.mock import patch
from tempfile import TemporaryDirectory
from pathlib import Path

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"tools/memgraph"))
import unity_launch as launch


class Launch(unittest.TestCase):
    def setUp(self):
        tmp=TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.ios={"bundle":"com.example.game","udid":"abc12345"}
        (self.root/"memgraph-devices.json").write_text(json.dumps([self.ios]))
        self.android=dict(serial="allowed",package="com.example.app",build="a"*64)
        (self.root/"sysfirst.json").write_text(json.dumps(self.android))
        self.android["system"]=True

    @patch("unity_launch.run")
    def test_ios_no_restart_or_stack_logging(self, run):
        for before in ("0","12"):
            run.reset_mock()
            run.side_effect=["abc12345",before,"", "12"]
            self.assertEqual(launch.ios(self.root,self.ios)["pid"],12)
            self.assertEqual(run.call_args_list[2].args,("pymobiledevice3","developer","dvt","launch","--udid","abc12345","--no-kill-existing","com.example.game"))

    @patch("unity_launch.run")
    def test_wrong_app_and_disconnected(self,run):
        with self.assertRaises(ValueError):
            launch.ios(self.root,dict(self.ios,bundle="other"))
        with self.assertRaises(ValueError):
            launch.android(self.root,dict(self.android,serial="other"))
        run.assert_not_called()
        run.return_value="different"
        with self.assertRaises(ValueError):
            launch.ios(self.root,self.ios)
        self.assertEqual(run.call_count,1)

    @patch("unity_launch.run")
    def test_android_identity_and_launch(self,run):
        apk="package:/data/app/pkg/base.apk"
        component=self.android["package"]+"/com.unity3d.player.UnityPlayerGameActivity"
        run.side_effect=[apk,self.android["build"],"10345","",component,apk,"10345","Starting "+component,"123","10345 com.example.app"]
        self.assertEqual(launch.android(self.root,self.android)["pid"],123)
        self.assertEqual(run.call_args_list[-3].args[-5:],("am","start","-W","-n",component))
        run.reset_mock()
        run.side_effect=[apk,self.android["build"],"10264","",component,"package:/data/app/replacement/base.apk"]
        with self.assertRaises(ValueError):
            launch.android(self.root,self.android)
        self.assertFalse(any("am" in c.args for c in run.call_args_list))

    @patch("unity_launch.run")
    def test_standard_target_rejects_fallback_and_wrong_build(self,run):
        t=dict(serial="usb2",package="com.other.game",build="b"*64)
        (self.root/"android-devices.json").write_text(json.dumps([t]))
        apk="package:/data/app/pkg/base.apk"
        for replies in ([apk,"a"*64],[apk,t["build"],"10013","","com.launcher/.Main"]):
            run.side_effect=replies
            with self.assertRaises(ValueError):
                launch.android(self.root,t)
        self.assertFalse(any("am" in c.args for c in run.call_args_list))
        run.side_effect=[apk,t["build"],"10013","","com.other.game/.Main",apk,"10013","Status: ok","44","10013 com.other.game"]
        self.assertEqual(launch.android(self.root,t)["endpoint"],"android:usb2:Unity-com.other.game")
        self.assertTrue(all(c.args[:3]==("adb","-s","usb2") for c in run.call_args_list))
