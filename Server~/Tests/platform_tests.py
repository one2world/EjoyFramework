from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import tempfile
import unittest
from urllib.error import HTTPError
from uuid import uuid4

from online import host


def roster(send, actor, action, kind="Party", **kwargs):
    kwargs.setdefault("requestId", str(uuid4()))
    return send(actor, action, "roster", kind=kind, **kwargs)


def register(send, server="east", capacity=2):
    return send(server, "Register", "server", host="localhost", port=7990 if server == "east" else 7991, capacity=capacity, region=server)


class PlatformTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name

    def assert_status(self, code, send, *args, **kwargs):
        with self.assertRaises(HTTPError) as error:
            send(*args, **kwargs)
        error.exception.close()
        self.assertEqual(code, error.exception.code)

    def test_presence_across_local_hosts(self):
        with host(self.folder) as first:
            with host(self.folder) as second:
                first("owner", "friend", target="one")
                invite, = second("one", "sync")["pending"]
                second("one", "accept", target=invite["id"])
                self.assertTrue(first("owner", "sync")["contacts"][0]["online"])
            self.assertFalse(first("owner", "sync")["contacts"][0]["online"])

    def test_device_replacement_revocation_and_role_isolation(self):
        with host(self.folder, EJOY_REQUIRE_SESSION="true") as send:
            self.assert_status(401, send, "owner", "sync")
            def login(device):
                return send("owner", "Login", "session", device=device)["token"]
            first, other, replacement = login("mobile"), login("mac"), login("mobile")
            self.assert_status(401, send, "owner", "sync", credential=first)
            self.assertEqual(send("owner", "sync", credential=other)["actor"], "owner")
            self.assert_status(403, send, "owner", "Register", "server", credential=other)
            self.assert_status(403, send, "east", "sync")
            send("owner", "Logout", "session", credential=other)
            self.assert_status(401, send, "owner", "sync", credential=other)
            send("owner", "LogoutAll", "session", credential=replacement)
            self.assert_status(401, send, "owner", "sync", credential=replacement)

    def test_persistent_invitation_and_private_membership(self):
        key = str(uuid4())
        with host(self.folder) as send:
            send("owner", "friend", target="one")
            invite, = send("one", "sync")["pending"]
        with host(self.folder) as send:
            send("one", "accept", target=invite["id"])
            group = roster(send, "owner", "Create", capacity=2, private=True, requestId=key)["snapshot"]
            self.assertEqual(roster(send, "one", "Join", id=group["id"])["error"], "Forbidden")
            self.assertEqual(roster(send, "one", "List")["items"], [])
            send("owner", "inviteGroup", groupId=group["id"], target="one")
            invite, = send("one", "sync")["pending"]
        with host(self.folder) as send:
            self.assertEqual(roster(send, "owner", "Create", capacity=2, private=True, requestId=key)["snapshot"], group)
            for _ in range(2):
                self.assertEqual(send("one", "accept", target=invite["id"])["error"], "None")
            self.assertEqual(roster(send, "one", "Sync")["snapshot"]["revision"], 2)

    def test_two_processes_last_seat(self):
        with host(self.folder) as a, host(self.folder) as b, ThreadPoolExecutor(2) as pool:
            room = roster(a, "owner", "Create", "Room", capacity=2)["snapshot"]
            jobs = [pool.submit(roster, service, actor, "Join", "Room", id=room["id"])
                    for service, actor in [(a, "one"), (b, "two")]]
            self.assertCountEqual([j.result()["error"] for j in jobs], ["None", "Full"])

    def test_queue_reservation_admission_reconnect_finish(self):
        with host(self.folder) as send:
            group = roster(send, "owner", "Create", capacity=2)["snapshot"]["id"]
            roster(send, "one", "Join", id=group)
            search = str(uuid4())
            options = dict(teamSize=2, region="east", groupAttributes={
                "searchId": search, "partyId": group, "partyRevision": "2"})
            self.assertEqual(send("owner", "Start", "match", **options)["status"], "Queued")
            self.assertEqual(register(send, "west")["reserved"], 0)
            self.assertEqual(register(send)["reserved"], 2)
            a, b = [send(p, "Current", "match") for p in ("owner", "one")]
            self.assertEqual(a["matchId"], b["matchId"])
            self.assertNotEqual(a["ticketId"], b["ticketId"])
            other = str(uuid4())
            self.assertEqual(send("two", "Start", "match", searchId=other, region="east")["status"], "Queued")
            def admit(player, result, conn):
                return send("east", "Admit", "server", playerId=player, connectionId=conn,
                            ticketId=result["ticketId"], matchId=result["matchId"])
            self.assertEqual(admit("owner", b, "1")["error"], "Forbidden")
            self.assertEqual(admit("owner", a, "1")["status"], "Assigned")
            self.assertEqual(admit("one", b, "2")["status"], "Playing")
            self.assertEqual(admit("one", b, "3")["previousConnection"], "2")
            self.assertEqual(send("owner", "Cancel", "match", searchId=search)["error"], "AlreadyStarted")
            send("east", "Finish", "server", matchId=a["matchId"])
            self.assertEqual(admit("one", b, "4")["error"], "NotFound")
            self.assertEqual(send("two", "Current", "match")["status"], "Assigned")
            self.assertEqual(roster(send, "one", "Sync")["snapshot"]["id"], group)

    def test_cancel_revision_and_server_expiry(self):
        with host(self.folder) as send:
            register(send)
            party = roster(send, "owner", "Create", capacity=2)["snapshot"]["id"]
            key = str(uuid4())
            send("owner", "Start", "match", searchId=key, partyId=party, partyRevision=1)
            roster(send, "owner", "Ready", id=party, revision=1)
            self.assertEqual(send("owner", "Current", "match", searchId=key)["status"], "Cancelled")
            early = str(uuid4())
            send("one", "Cancel", "match", searchId=early)
            self.assertEqual(send("one", "Start", "match", searchId=early)["status"], "Cancelled")
            code = str(uuid4())
            send("one", "Start", "match", searchId=code)
            send("one", "Cancel", "match", searchId=code)
            self.assertIsNone(send("one", "Start", "match", searchId=code)["ticketId"])
            key = str(uuid4())
            send("two", "Start", "match", searchId=key)
        path = Path(self.folder) / "online.json"
        state = json.loads(path.read_text())
        state["servers"]["east"]["until"] = "2000-01-01T00:00:00Z"
        path.write_text(json.dumps(state))
        with host(self.folder) as send:
            self.assertEqual(send("two", "Current", "match", searchId=key)["status"], "Expired")


if __name__ == "__main__":
    unittest.main()
