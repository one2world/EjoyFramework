"""Black-box checks against the real Framework host with isolated accounts and storage."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
import unittest
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

APP = Path(__file__).resolve().parents[1] / "Online/bin/Release/net8.0/EjoyFramework.Online.dll"
ACCOUNTS = {name: secrets.token_hex(32) for name in ("owner", "one", "two")}


PUBLISHERS = {"publisher": secrets.token_hex(32)}
SERVERS = {name: secrets.token_hex(32) for name in ("east", "west")}


@contextmanager
def host(folder, **options):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    env = dict(os.environ, EJOY_ACCOUNTS=json.dumps(ACCOUNTS), EJOY_STATE=str(folder),
               ASPNETCORE_URLS=url, Logging__LogLevel__Default="Warning", EJOY_SERVERS=json.dumps(SERVERS),
               EJOY_PUBLISHERS=json.dumps(PUBLISHERS))
    env.update(options)
    process = subprocess.Popen(["dotnet", str(APP)], env=env)

    def send(player, action, route="social", credential=None, **fields):
        payload = json.dumps(dict(action=action, **fields)).encode()
        request = Request(url + "/" + route, payload, {
            "Authorization": "Bearer " + (credential or ACCOUNTS.get(player) or SERVERS.get(player) or PUBLISHERS.get(player, "invalid")),
            "Content-Type": "application/json"})
        with urlopen(request, timeout=5) as response:
            return json.load(response)

    try:
        for _ in range(150):
            if process.poll() is not None:
                raise RuntimeError("host failed to start")
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=.2):
                    break
            except OSError:
                time.sleep(.05)
        else:
            raise TimeoutError("host startup")
        send.url = url
        yield send
    finally:
        process.terminate()
        process.wait(timeout=10)


class OnlineTests(unittest.TestCase):
    def test_social_commit_and_restart(self):
        with tempfile.TemporaryDirectory() as folder:
            with host(folder) as send:
                with self.assertRaises(HTTPError) as error:
                    send("unknown", "sync")
                error.exception.close()
                self.assertEqual(error.exception.code, 401)
                for _ in range(2):
                    send("owner", "friend", target="one")
                invite, = send("one", "sync")["pending"]
                self.assertEqual(send("two", "accept", target=invite["id"])["error"], "Forbidden")
                # A failed file commit must leave both the invitation and friendship unchanged.
                conflict = Path(folder) / "online.json.tmp"
                conflict.mkdir()
                failed = send("one", "accept", target=invite["id"])
                self.assertEqual(failed["error"], "Unavailable")
                self.assertEqual(failed["contacts"], [])
                self.assertEqual(failed["pending"], [invite])
                conflict.rmdir()
                for _ in range(2):
                    self.assertEqual(send("one", "accept", target=invite["id"])["error"], "None")
            with host(folder) as send:
                self.assertEqual(send("owner", "sync")["contacts"], [{"id": "one", "online": False}])
                send("one", "sync", look=3)
                self.assertEqual(send("owner", "sync", look=0)["contacts"][0]["look"], 3)
                self.assertNotIn("look", send("owner", "sync")["contacts"][0])
                room = "127.0.0.1:17913"
                send("owner", "invite", target="one", room=room, look=2)
                invite, = send("one", "sync", look=3)["pending"]
                self.assertEqual(invite["look"], 2)
                send("owner", "sync")
                self.assertEqual(send("one", "accept", target=invite["id"])["error"], "Conflict")
                send("owner", "invite", target="one", room=room, look=2)
                invite, = send("one", "sync", look=3)["pending"]
                self.assertEqual(invite["look"], 2)
                self.assertEqual(send("one", "accept", target=invite["id"])["join"], room)
                send("owner", "remove", target="one")
                self.assertEqual(send("one", "accept", target=invite["id"])["join"], "")
                self.assertEqual(send("one", "sync")["contacts"], [])

    def test_roster_authority(self):
        with tempfile.TemporaryDirectory() as folder, host(folder) as send:
            for kind in ("Room", "Party"):
                def command(player, action, **fields):
                    fields.setdefault("requestId", str(uuid4()))
                    return send(player, action, "roster", kind=kind, **fields)

                key = str(uuid4())
                created = command("owner", "Create", capacity=2, requestId=key)
                self.assertEqual(created, command("owner", "Create", capacity=2, requestId=key))
                self.assertEqual(command("owner", "Create", capacity=3, requestId=key)["error"], "Conflict")
                group = created["snapshot"]["id"]
                with ThreadPoolExecutor(2) as executor:
                    replies = list(executor.map(lambda p: command(p, "Join", id=group), ("one", "two")))
                self.assertCountEqual([r["error"] for r in replies], ["None", "Full"])
                winner = "one" if replies[0]["error"] == "None" else "two"
                self.assertEqual(command(winner, "Ready", id=group, revision=1)["error"], "Conflict")
                self.assertEqual(command(winner, "Remove", id=group, revision=2, target="owner")["error"], "Forbidden")
                ready = command(winner, "Ready", id=group, revision=2)["snapshot"]
                self.assertTrue(ready["slots"][1]["isReady"])
                self.assertEqual(command("owner", "Sync")["snapshot"], ready)
                new = command("owner", "TransferOwnership", id=group, revision=3, target=winner)
                self.assertEqual(new["snapshot"]["ownerId"], winner)
                command(winner, "Remove", id=group, revision=4, target="owner")
                self.assertEqual(command("owner", "Sync")["error"], "NotFound")
                revision = 5
                if kind == "Room":
                    moved = command(winner, "Move", id=group, revision=revision, seat=0)["snapshot"]
                    self.assertEqual(moved["slots"][0]["playerId"], winner)
                    self.assertFalse(moved["slots"][0]["isReady"])
                    revision += 1
                self.assertEqual(command(winner, "Leave", id=group, revision=revision)["error"], "None")
                self.assertEqual(command("owner", "Join", id=group)["error"], "NotFound")


if __name__ == "__main__":
    unittest.main()
