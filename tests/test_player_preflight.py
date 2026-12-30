"""Run after cargo build --bin unity-profiler. No device or real ADB daemon."""
import json
import os
from pathlib import Path
import socket
import socketserver
import subprocess
import tempfile
import threading
import time
import unittest
from urllib.error import HTTPError
from urllib.request import Request, urlopen


class FakeADB(socketserver.StreamRequestHandler):
    def handle(self):
        self.request.settimeout(3)
        while header := self.rfile.read(4):
            cmd = self.rfile.read(int(header, 16)).decode()
            self.server.commands.append(cmd)
            if cmd == 'host:devices-l':
                data = ('other device model:Same\nselected ' + self.server.state + ' model:Same\n').encode()
                self.wfile.write(b'OKAY%04x' % len(data) + data)
            elif cmd == 'host:transport:selected':
                self.wfile.write(b'OKAY')
                continue
            elif cmd == 'shell:cat /proc/net/unix':
                self.wfile.write(b'OKAY' + self.server.sockets)
            elif cmd == 'shell:dumpsys activity activities':
                self.wfile.write(b'OKAYtopResumedActivity=ActivityRecord{abc u0 ' + self.server.activity + b' t2}\n')
            else:
                # End the positive control at the exact Player connection request.
                self.wfile.write(b'FAIL0009no player')
            return


class PlayerPreflight(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.adb = socketserver.ThreadingTCPServer(('127.0.0.1', 0), FakeADB)
        self.addCleanup(self.adb.server_close)
        threading.Thread(target=self.adb.serve_forever, daemon=True).start()
        self.addCleanup(self.adb.shutdown)
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            addr = '127.0.0.1:%d' % sock.getsockname()[1]
        self.url = 'http://' + addr
        exe = Path(__file__).resolve().parents[1] / 'target/debug/unity-profiler'
        env = dict(os.environ, ANDROID_ADB_SERVER_PORT=str(self.adb.server_address[1]),
                   USBMUXD_SOCKET_ADDRESS='127.0.0.1:1', PATH=tmp.name)
        proc = subprocess.Popen([exe, 'serve', '--bind', addr, '--data-dir', tmp.name],
                                env=env, stdout=subprocess.DEVNULL)
        self.addCleanup(proc.wait, 5)
        self.addCleanup(proc.terminate)
        for _ in range(100):
            self.assertIsNone(proc.poll())
            try:
                if self.request('/api/capture/operations')[0] == 200:
                    return
            except OSError:
                time.sleep(.03)
        self.fail('server not ready')

    def request(self, path, payload=None):
        req = Request(self.url + path, json.dumps(payload).encode() if payload else None,
                      {'Origin': self.url, 'Sec-Fetch-Site': 'same-origin', 'Content-Type': 'application/json'})
        try:
            with urlopen(req, timeout=5) as res:
                return res.status, json.load(res)
        except HTTPError as err:
            with err:
                return err.code, json.load(err)

    def test_direct_requests(self):
        for kind in ('raw', 'snap', 'omem'):
            for case, state, sockets, activity, package, allowed in [
                ('launcher', 'device', b'', b'com.miui.home/.launcher.Launcher', 'Unity-com.miui.home', False),
                ('wrong player', 'device', b'@Unity-com.other', b'', 'com.game', False),
                ('offline', 'offline', b'@Unity-com.game', b'', 'com.game', False),
                ('socket', 'device', b'@Unity-com.game', b'', 'Unity-com.game', True),
                ('activity', 'device', b'', b'com.game/com.unity3d.player.UnityPlayerGameActivity', 'com.game', True),
                ('expired', 'device', b'', b'com.miui.home/.launcher.Launcher', 'com.game', False),
            ]:
                with self.subTest(kind=kind, case=case):
                    self.adb.commands = []
                    self.adb.state, self.adb.sockets, self.adb.activity = state, sockets, activity
                    status, response = self.request('/api/capture/' + kind, {'endpoint': 'android:selected:' + package})
                    self.assertEqual(status, 400, response)
                    calls = self.adb.commands
                    self.assertEqual(calls[0], 'host:devices-l')
                    self.assertFalse(any(c.startswith('host:transport') and c != 'host:transport:selected' for c in calls))
                    player = [c for c in calls if c.startswith('localabstract:') or 'forward:' in c]
                    self.assertEqual(player, ['localabstract:Unity-com.game'] if allowed else [])
                    if allowed:
                        self.assertEqual(calls[-2], 'host:transport:selected')
                    elif state == 'offline':
                        self.assertEqual(calls, ['host:devices-l'])
                    else:
                        self.assertIn('Unity Player', response['error'])
                    self.assertEqual(self.request('/api/capture/operations')[1]['active'], [])


if __name__ == '__main__':
    unittest.main()
