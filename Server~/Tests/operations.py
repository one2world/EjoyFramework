import json
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest
from urllib.request import Request, urlopen
from uuid import uuid4

from online import host, ACCOUNTS, SERVERS
from platform_tests import register, roster


class OperationsTests(unittest.TestCase):
    def test_replay_and_ack(self):
        with tempfile.TemporaryDirectory() as folder:
            with host(folder) as send:
                party = roster(send, "owner", "Create", capacity=2)["snapshot"]["id"]
                roster(send, "one", "Join", id=party)
                options = dict(target=party, requestId=str(uuid4()), channel="Group", text="hello")
                first = send("owner", "Send", "messages", **options)
                self.assertEqual(first, send("owner", "Send", "messages", **options))
                self.assertEqual(send("two", "Send", "messages", **options)["error"], "Forbidden")
                request = Request(send.url + "/events", headers={"Authorization": "Bearer " + ACCOUNTS["one"]})
                with urlopen(request, timeout=4) as events:
                    self.assertTrue(events.readline().startswith(b"id:"))
                    batch = json.loads(events.readline().decode().removeprefix("data: "))
                self.assertEqual([i["type"] for i in batch["items"]], ["Roster", "Chat"])
                self.assertEqual(json.loads(batch["items"][-1]["value"])["text"], "hello")
            with host(folder) as send:
                self.assertEqual(send("one", "Read", "messages"), batch)
                send("one", "Ack", "messages", after=batch["cursor"])
                self.assertFalse(send("one", "Read", "messages")["items"])
                register(send)
                request = Request(send.url + "/health", headers={"Authorization": "Bearer " + SERVERS["east"]})
                with urlopen(request, timeout=4) as response:
                    self.assertEqual(json.load(response)["servers"], 1)

    def test_worker_restart_and_shutdown(self):
        with tempfile.TemporaryDirectory() as folder:
            marker = Path(folder) / "pids"
            script = Path(folder) / "worker.py"
            script.write_text("""import os,sys,time
assert 'EJOY_ACCOUNTS' not in os.environ and 'EJOY_SERVERS' not in os.environ
with open(sys.argv[1], 'a') as f: f.write(str(os.getpid()) + '\\n')
if len(open(sys.argv[1]).readlines()) > 1: time.sleep(30)
""")
            with host(folder, Workers__0__Executable=sys.executable,
                      Workers__0__Arguments__0=str(script), Workers__0__Arguments__1=str(marker)):
                for _ in range(60):
                    if marker.exists() and len(marker.read_text().splitlines()) >= 2:
                        break
                    time.sleep(.1)
                first, second = marker.read_text().splitlines()
                self.assertNotEqual(first, second)
            with self.assertRaises(ProcessLookupError):
                os.kill(int(second), 0)


    def test_dynamic_pool_drain(self):
        with tempfile.TemporaryDirectory() as folder:
            size = Path(folder, "desired")
            size.write_text("0")
            worker = Path(folder, "worker.py")
            marker = Path(folder, "status")
            worker.write_text("""import os, sys, time
from pathlib import Path
index = int(os.environ['EJOY_POOL_INDEX'])
desired = Path(os.environ['EJOY_POOL_SIZE_FILE'])
marker = Path(sys.argv[1])
marker.write_text('started')
while int(desired.read_text()) > index:
    time.sleep(.05)
marker.write_text('drained')
""")
            with host(folder, Workers__0__Executable=sys.executable, EJOY_POOL_SIZE_FILE=str(size),
                      Workers__0__Arguments__0=str(worker), Workers__0__Arguments__1=str(marker)):
                for count, state in [("1", "started"), ("0", "drained"), ("1", "started")]:
                    Path(folder, "new").write_text(count)
                    Path(folder, "new").replace(size)
                    for _ in range(100):
                        if marker.exists() and marker.read_text() == state:
                            break
                        time.sleep(.05)
                    self.assertEqual(marker.read_text(), state)

    def test_upgrade_old_sqlite_scope_and_terminal_search_capacity(self):
        import sqlite3
        from contextlib import closing
        with tempfile.TemporaryDirectory() as folder:
            with host(folder, EJOY_STORAGE="sqlite") as send:
                party = roster(send, "one", "Create", capacity=2)["snapshot"]["id"]
                search = str(uuid4())
                send("owner", "Start", "match", searchId=search)
                send("owner", "Cancel", "match", searchId=search)
            with closing(sqlite3.connect(Path(folder, "online.db"))) as db:
                db.execute("UPDATE ejoy_scopes SET schema_version=1")
                db.execute("DELETE FROM ejoy_tags")
                db.execute("DELETE FROM ejoy_roster_due")
                payload, = db.execute("SELECT payload FROM ejoy_records WHERE collection='Searches'").fetchone()
                db.executemany("INSERT INTO ejoy_records VALUES('default','Searches',?,?,NULL)",
                               [(str(i), payload) for i in range(4096)])
                db.commit()
            with host(folder, EJOY_STORAGE="sqlite") as send:
                self.assertEqual(roster(send, "one", "Sync")["snapshot"]["id"], party)
                self.assertEqual(send("owner", "Start", "match", searchId=str(uuid4()))["status"], "Queued")


if __name__ == "__main__":
    unittest.main()
