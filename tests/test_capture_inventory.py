"""Exercise inventory and dispatch with fake subprocesses only."""
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools/memgraph"))
import android_api
import sysfirst
import unity_launch


class Inventory(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.regular = dict(serial="usb2", package="com.other.app", build="c"*64)
        self.system = dict(serial="usb1", package=sysfirst.PKG, build=sysfirst.BUILD)
        (self.root/"android-devices.json").write_text(json.dumps([self.regular]))
        (self.root/"sysfirst.json").write_text(json.dumps(self.system))

    def test_broken_kit_does_not_hide_regular_target(self):
        with patch.object(sys,"argv",["api",str(self.root),"targets"]), \
             patch("subprocess.check_output", return_value="usb1\tdevice\nusb2\tdevice\n"), \
             patch.object(unity_launch,"run",side_effect=["package:/data/app/x/base.apk",self.regular["build"],"10051",""]):
            result = android_api.main()
        self.assertEqual(result["targets"],[self.regular])
        self.assertFalse(result["system_ready"])
        self.assertTrue(result["warnings"])

    def test_invalid_sources_are_isolated(self):
        (self.root/"sysfirst.json").write_text("{")
        (self.root/"android-devices.json").write_text(json.dumps([None, self.regular, {"build":3}]))
        self.test_broken_kit_does_not_hide_regular_target()
        self.assertEqual(unity_launch.android_targets(self.root),[self.regular])
        (self.root/"android-devices.json").write_text("{")
        (self.root/"sysfirst.json").write_text(json.dumps(self.system))
        self.assertEqual(unity_launch.android_targets(self.root),[dict(self.system,system=True)])

    def test_no_empty_result(self):
        for ids in (None,[],[""],"unexpected"):
            with self.assertRaises(ValueError):
                android_api.completed(ids)

    def test_removed_after_discovery_never_starts(self):
        def reply(*args):
            if "sha256sum" in args:
                (self.root/"android-devices.json").write_text("[]")
                return self.regular["build"]
            if "id" in args: return "10103"
            if "pidof" in args: return ""
            if "cmd" in args: return "com.other.app/.CustomActivity"
            return "package:/data/app/a/base.apk"
        with patch.object(unity_launch,"run",side_effect=reply) as run:
            with self.assertRaises(ValueError):
                unity_launch.android(self.root,self.regular)
        self.assertFalse(any("am" in call.args for call in run.call_args_list))

    def test_explicit_params_and_own_ids(self):
        def request(seconds,interval):
            body=dict(target=self.regular,seconds=seconds,interval=interval,cold=True,confirm=True)
            with patch.object(sys,"argv",["api",str(self.root),"start"]), \
                 patch.object(sys,"stdin",io.TextIOWrapper(io.BytesIO(json.dumps(body).encode()))):
                return android_api.main()
        with patch.object(android_api,"sample_app",return_value=["requested"]) as sample:
            for pair in [(24,65536),(45,1),(121,65536),(30,True)]:
                with self.assertRaises(ValueError): request(*pair)
            sample.assert_not_called()
            self.assertEqual(request(37,131072)["ids"],["requested"])
            self.assertEqual(sample.call_args.kwargs,dict(cold=True,seconds=37,interval=131072))
