"""Run unchanged against SQLite and, when configured, a disposable PostgreSQL database."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import unittest
from urllib.error import HTTPError
from uuid import uuid4

from online import host, APP, ACCOUNTS
from platform_tests import roster


class ProductionTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name
        self.operator = secrets.token_hex(32)
        self.options = dict(EJOY_STORAGE=os.getenv("TEST_STORAGE", "sqlite"), EJOY_SCOPE=uuid4().hex,
                            EJOY_OPERATORS=json.dumps({"admin": self.operator}))

    def host(self):
        return host(self.folder, **self.options)

    def test_cross_instance_seat_and_properties(self):
        with self.host() as a, self.host() as b:
            party = roster(a, "owner", "Create", capacity=2)["snapshot"]["id"]
            with ThreadPoolExecutor(max_workers=2) as pool:
                results = list(pool.map(lambda x: roster(*x, "Join", id=party)["error"], [(a,"one"), (b,"two")]))
            self.assertCountEqual(results, ["None", "Full"])
            member = ["one","two"][results.index("None")]
            roster(b, member, "Ready", id=party, revision=2)
            fields = dict(id=party, revision=3, properties=[dict(key="map", value="A")], resetReady=True)
            self.assertEqual(roster(b, member, "SetProperties", **fields)["error"], "Forbidden")
            key = str(uuid4())
            first = roster(a, "owner", "SetProperties", requestId=key, **fields)
            self.assertEqual(first, roster(b, "owner", "SetProperties", requestId=key, **fields))
            self.assertEqual(roster(b, "owner", "SetProperties", **fields)["error"], "Conflict")
            self.assertFalse(any(x["isReady"] for x in first["snapshot"]["slots"]))
            self.assertEqual(roster(b, member, "SetMemberProperties", revision=4, id=party,
                                    properties=[dict(key="look", value="x"*65)])["error"], "Conflict")
            roster(b, member, "SetMemberProperties", revision=4, id=party, properties=[dict(key="look", value="3")])
            self.assertNotIn("look", str(roster(a, "owner", "List")))
        with self.host() as a:
            props = roster(a, "owner", "Sync")["snapshot"]["properties"]
            self.assertEqual(props[1]["playerId"], member)
            self.assertEqual(props[0]["value"], "A")

    def test_account_rotation_and_renewal(self):
        with self.host() as a:
            def manage(action, **fields):
                return a("admin", action, "accounts", credential=self.operator, **fields)
            account = manage("Provision")
            player = account["playerId"]
            first = a("", "Login", "session", device="d", credential=account["credential"])["token"]
            second = a("", "Renew", "session", credential=first)["token"]
            self.assertEqual(a("", "sync", credential=second)["actor"], player)
            self.assertEqual(manage("Bind", playerId=player, provider="local", subject="one")["error"], "None")
            self.assertEqual(manage("Bind", playerId="one", provider="local", subject="one")["error"], "Conflict")
            manage("Rotate", playerId=player)
            for token in [first, second, account["credential"]]:
                with self.assertRaises(HTTPError) as error:
                    a("", "sync", credential=token)
                error.exception.close()
                self.assertEqual(error.exception.code, 401)

    def test_ledger_and_mail(self):
        with self.host() as a, self.host() as b:
            credit = dict(kind="Currency", key="gold", amount=5)
            def settle(send):
                return send("publisher", "Apply", "settle", target="one", operationId="round1", changes=[credit])
            with ThreadPoolExecutor(max_workers=2) as pool:
                left, right = pool.map(settle, [a,b])
            self.assertEqual(left, right)
            failed = a("publisher", "Apply", "settle", target="one", operationId="round2",
                       changes=[credit, dict(kind="Item", key="stone", amount=-1)])
            self.assertEqual(failed["error"], "Conflict")
            mail = a("publisher", "Deliver", "publish", key="gift", requestId=str(uuid4()), item="stone", count=2, target="one")
            for send in [a,b]:
                send("one", "Claim", "live", key=mail["id"], requestId=str(uuid4()))
            assets = b("one", "Read", "assets", key="round1")
            self.assertEqual(assets["revision"], 2)
            self.assertEqual([x["amount"] for x in assets["entries"]], [5,2])
            self.assertEqual(assets["receipt"], left["receipt"])

    def test_migration(self):
        with host(self.folder, EJOY_STORAGE="json") as a:
            a("owner", "Save", "live", key="s", value="AQ==", requestId=str(uuid4()))
        env = dict(os.environ, EJOY_STATE=self.folder, EJOY_ACCOUNTS=json.dumps(ACCOUNTS), **self.options)
        for action in ["import", "verify", "export"]:
            subprocess.run(["dotnet", str(APP), action], env=env, check=True, timeout=15)
        self.assertTrue(Path(self.folder, "online.export.json").exists())
        with self.host() as a:
            self.assertEqual(a("owner", "Load", "live", key="s")["save"]["data"], "AQ==")

    def test_fencing(self):
        with self.host() as a:
            a("east","Register","server",host="localhost",port=7777,capacity=3,instanceId="v1")
            self.assertEqual(a("east","Heartbeat","server",instanceId="old")["error"], "Expired")
            m = a("owner","Start","match",searchId=str(uuid4()))
            for generation, expected in [(1,"None"),(2,"None"),(1,"Conflict")]:
                reply = a("east","Admit","server",instanceId="v1", matchId=m["matchId"], playerId="owner",
                          ticketId=m["ticketId"], generation=generation, connectionId=str(generation))
                self.assertEqual(reply["error"], expected)

    def test_delivery_and_scope(self):
        self.options["EJOY_OUTBOX"] = "true"
        with self.host() as a:
            roster(a, "owner", "Create", capacity=2)
            row, = a("", "Read", "outbox", credential=self.operator)["items"]
        with self.host() as b:
            self.assertEqual(b("", "Read", "outbox", credential=self.operator)["items"], [row])
            b("", "Ack", "outbox", credential=self.operator, after=row["event"]["sequence"])
            self.assertEqual(b("", "Read", "outbox", credential=self.operator)["items"], [])
        self.options["EJOY_SCOPE"] = uuid4().hex
        with self.host() as a:
            self.assertEqual(roster(a, "owner", "Sync")["error"], "NotFound")

    def test_confirmation_and_rejection(self):
        with self.host() as a:
            a("east", "Register", "server", host="localhost", port=7777, capacity=2)
            def queue(player):
                return a(player,"Start","match", searchId=str(uuid4()), teamSize=2, requireAcceptance=True,
                         **({"fallbackRegion": ""} if player == "owner" else {}))
            for action in ["Decline","Accept"]:
                queue("owner")
                result = queue("one")
                self.assertEqual(result["status"], "Confirming")
                self.assertIsNone(result["ticketId"])
                for actor, decision in [("owner","Accept"), ("one",action)]:
                    current = a(actor,"Current","match")
                    a(actor,decision,"match",searchId=current["searchId"])
                final = a("owner","Current","match",searchId=next(x["source"] for x in reversed(
                    a("owner","Read","messages")["items"]) if x["type"] == "Match"))
                self.assertEqual(final["status"], "Assigned" if action == "Accept" else "Cancelled")

    def test_device_delivery(self):
        with self.host() as a, self.host() as b:
            first, other = [a("owner","Login","session",device=d)["token"] for d in ("phone","tablet")]
            party = roster(a, "owner", "Create", capacity=2)["snapshot"]["id"]
            a("owner","Send","messages",target=party,channel="Group",text="team",requestId=str(uuid4()))
            batch = b("owner","Read","messages",credential=first)
            b("owner","Ack","messages",credential=first,after=batch["cursor"])
            self.assertEqual(a("owner","Read","messages",credential=first)["items"], [])
            self.assertEqual(a("owner","Read","messages",credential=other), batch)
            self.assertEqual(len(a("owner","History","messages",credential=first)["items"]), 1)
            fresh = a("owner","Renew","session",credential=first)["token"]
            self.assertEqual(b("owner","Read","messages",credential=fresh)["items"], [])

    def test_checkpoint_and_region(self):
        with self.host() as a:
            for server, port in [("east",7781), ("west",7782)]:
                a(server,"Register","server",host="localhost",region=server,port=port,capacity=4)
            ticket = a("one","Start","match",searchId=str(uuid4()),region="east",fallbackRegion="west")
            self.assertEqual(ticket["serverPort"],7781)
            mid = ticket["matchId"]
            def admit(server, token, epoch=0):
                return a(server,"Admit","server",matchId=mid,playerId="one",connectionId="conn",ticketId=token,epoch=epoch)
            self.assertEqual(admit("east",ticket["ticketId"])["status"], "Playing")
            for tick, expected in [(11,"None"),(10,"Conflict")]:
                self.assertEqual(a("east","Checkpoint","server",matchId=mid,payload="game",tick=tick)["error"],expected)
            a("east","Migrate","server",matchId=mid,destination="west")
            self.assertEqual(a("east","Restore","server",matchId=mid)["error"],"NotFound")
            self.assertEqual(a("west","Restore","server",matchId=mid)["payload"],"game")
            self.assertEqual(admit("west",ticket["ticketId"],1)["error"],"Conflict")
            for epoch, tick, expected in [(0,11,"Conflict"),(1,10,"Conflict"),(1,11,"None"),(1,11,"None")]:
                self.assertEqual(a("west","RestoreComplete","server",matchId=mid,epoch=epoch,tick=tick)["error"],expected)
            self.assertEqual(admit("west",ticket["ticketId"],1)["error"],"Forbidden")
            new = a("one","Current","match")
            self.assertEqual(new["matchId"],mid)
            self.assertEqual(admit("west",new["ticketId"],new["epoch"])["status"],"Playing")

    def test_live_rollout(self):
        with self.host() as a:
            def publish(action, key="release", **options):
                return a("publisher",action,"publish",key=key,requestId=str(uuid4()),**options)
            publish("SetConfig",value="v1")
            publish("SetConfig",value="v2",rollout=0)
            self.assertEqual(a("owner","Config","live",key="release")["version"],1)
            publish("SetConfig",value="v3")
            publish("Rollback",version=1)
            current = a("owner","Config","live",key="release")
            self.assertEqual((current["value"],current["version"]),("v1",4))
            for kind, expected in [("Quest","Completed"), ("Achievement","Unlocked")]:
                publish("Define"+kind,kind,count=3)
                publish("ReportProgress",kind,target="owner",count=3)
                self.assertEqual(a("owner","Progress","live",key=kind)["status"],expected)
            publish("Score",target="one",score=2)
            publish("CloseSeason")
            self.assertEqual(publish("Score",target="one",score=5)["error"],"Conflict")

    def test_datagram(self):
        import socket
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as port:
            port.bind(("127.0.0.1",0))
            self.options["EJOY_UDP_PORT"] = str(port.getsockname()[1])
        with self.host() as a, socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as client, socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as server:
            a("east","Register","server",host="localhost",port=7777,capacity=2)
            ticket = a("one","Start","match",searchId=str(uuid4()))
            options = dict(matchId=ticket["matchId"],playerId="one")
            for name, sock in [("one",client),("east",server)]:
                sock.settimeout(2)
                probe = a(name,"Open","datagram",**options)
                sock.connect(("127.0.0.1",probe["port"]))
                sock.send(bytes.fromhex(probe["probe"]))
                proof = sock.recv(64).hex().upper()
                reply = a(name,"Confirm","datagram",proof=proof,**options)
                self.assertEqual(reply["observed"],"127.0.0.1:"+str(sock.getsockname()[1]))
            self.assertIsNotNone(reply["candidate"])
            client.send(b"first connection")
            self.assertEqual(server.recv(64),b"first connection")
            # A dedicated server must use a distinct endpoint for each link.
            other = a("two","Start","match",searchId=str(uuid4()))
            probe = a("east","Open","datagram",matchId=other["matchId"],playerId="two")
            server.send(bytes.fromhex(probe["probe"]))
            server.send(b"reply")
            self.assertEqual(client.recv(64),b"reply")
            self.assertTrue(a("one","Close","datagram",**options)["closed"])

    def test_account_binding_and_operator_audit(self):
        with self.host() as a:
            def admin(action, **fields):
                return a("",action,"accounts",credential=self.operator,**fields)
            binding = dict(provider="test",subject="identity")
            admin("Bind", playerId="one", **binding)
            token = admin("SignInBound", device="phone", **binding)["token"]
            self.assertEqual(a("","sync",credential=token)["actor"],"one")
            admin("Suspend",playerId="one")
            self.assertEqual(admin("SignInBound",device="phone",**binding)["error"],"Forbidden")
            audit = a("","Audit","admin",credential=self.operator)["items"]
            self.assertEqual(audit[0]["action"],"Suspend")
            self.assertNotIn(token, str(audit))

    def test_failure_between_assets_and_receipt(self):
        if self.options["EJOY_STORAGE"] != "sqlite":
            # Lock out a stale writer on a separate service instance using the same SQL scope.
            with self.host() as a, self.host() as b:
                first = a("owner","Save","live",key="v",value="AQ==",requestId=str(uuid4()))
                self.assertEqual(first["version"],1)
                result = b("owner","Save","live",key="v",value="Ag==",requestId=str(uuid4()))
                self.assertEqual(result["error"],"Conflict")
                self.assertEqual(a("owner","Load","live",key="v")["save"]["data"],"AQ==")
            return
        import sqlite3
        import contextlib
        with self.host() as a, contextlib.closing(sqlite3.connect(Path(self.folder,"online.db"))) as db:
            db.execute("""CREATE TRIGGER fail BEFORE INSERT ON ejoy_records WHEN NEW.collection='Ledger'
                          BEGIN SELECT RAISE(ABORT, 'injected'); END""")
            delta = [dict(kind="Currency", key="gold", amount=3)]
            with self.assertRaises(HTTPError) as error:
                a("publisher","Apply","settle",target="one",operationId="test",changes=delta)
            error.exception.close()
            self.assertEqual(error.exception.code,503)
            self.assertEqual(a("one","Read","assets")["revision"],0)
            db.execute("DROP TRIGGER fail")
            a("publisher","Apply","settle",target="one",operationId="test",changes=delta)
            self.assertEqual(a("one","Read","assets")["revision"],1)

    def test_operator_cli(self):
        with self.host() as a:
            cli = Path(__file__).resolve().parents[2]/"Server~/Operations/admin.py"
            result = subprocess.run([os.sys.executable, "-B", str(cli), "admin"],
                                    env=dict(os.environ,EJOY_URL=a.url,EJOY_ADMIN_TOKEN=self.operator),
                                    input='{"action":"Servers"}',text=True,capture_output=True,check=True)
            self.assertEqual(json.loads(result.stdout)["items"],[])

    def test_allowlisted_lan_host_rounds(self):
        self.options["LanHosts__owner"] = "192.168.1.2:7941"
        with self.host() as a:
            party = roster(a, "owner", "Create", capacity=2)["snapshot"]["id"]
            roster(a, "one", "Join", id=party)
            for round_index in range(3):
                search = str(uuid4())
                match = a("owner","Start","match",searchId=search,lan=True,partyId=party,partyRevision=2,teamSize=2)
                self.assertEqual(match["serverHost"],"192.168.1.2")
                peer = a("one","Current","match")
                self.assertEqual(peer["matchId"],match["matchId"])
                self.assertEqual(a("one","LanFinish","match",searchId=search)["error"],"Forbidden")
                if not round_index:
                    self.assertEqual(a("owner","Cancel","match",searchId=search)["status"],"Cancelled")
                    continue
                self.assertEqual(a("owner","LanHeartbeat","match",searchId=search)["reserved"],2)
                for player, result in [("owner",match),("one",peer)]:
                    reply = a("owner","LanAdmit","match",searchId=search,playerId=player,ticketId=result["ticketId"],
                              generation=1,connectionId=player)
                self.assertEqual(reply["status"],"Playing")
                self.assertEqual(a("owner","LanFinish","match",searchId=search)["error"],"None")
                self.assertEqual(roster(a,"one","Sync")["snapshot"]["id"],party)

    def test_provider_boundary_and_console(self):
        from urllib.request import urlopen
        broker = secrets.token_hex(32)
        self.options.update(EJOY_BROKERS=json.dumps({"studio": broker}), EJOY_CONSOLE="true")
        with self.host() as send:
            with urlopen(send.url + "/console") as page:
                self.assertIn("frame-ancestors 'none'", page.headers["Content-Security-Policy"])
                self.assertNotIn(self.operator.encode(), page.read())
            binding = dict(provider="studio", subject="external")
            send("", "Bind", "accounts", credential=self.operator, playerId="one", **binding)
            result = send("", "SignInBound", "exchange", credential=broker, device="client", **binding)
            self.assertEqual(send("", "sync", credential=result["token"])["actor"], "one")
            for action, provider in [("SignInBound", "other"), ("Provision", "studio")]:
                self.assertEqual(send("", action, "exchange", credential=broker, provider=provider,
                                      subject="external", device="client")["error"], "Forbidden")

    def test_publication_approval_and_retry(self):
        self.options["EJOY_APPROVALS"] = "true"
        with self.host() as send, self.host() as peer:
            publication = dict(action="SetConfig", key="options", value="release", requestId=str(uuid4()))
            self.assertEqual(send("publisher", route="publish", **publication)["error"], "ApprovalRequired")
            proposal = dict(requestId=str(uuid4()))
            submit = lambda: send("publisher", "Submit", "proposals", publication=publication, **proposal)
            self.assertEqual(submit(), submit())
            publication["value"] = "changed"
            self.assertEqual(submit()["error"], "Conflict")
            def review(client, action):
                return client("", action, "review", credential=self.operator, **proposal)
            self.assertEqual(review(peer, "Inspect")["proposal"]["publication"]["value"], "release")
            self.assertEqual(review(peer, "Approve")["version"], 1)
            self.assertEqual(review(send, "Approve")["version"], 1)
            self.assertEqual(review(send, "Reject")["error"], "Conflict")
            self.assertEqual(send("one", "Config", "live", key="options")["value"], "release")
            proposal["requestId"] = str(uuid4())
            batch = dict(target="one", operationId="pay", changes=[dict(kind="Currency", key="gold", amount=3)])
            self.assertEqual(send("publisher", "Apply", "settle", **batch)["error"], "ApprovalRequired")
            send("publisher", "Submit", "proposals", settlement=batch, **proposal)
            self.assertEqual(review(send, "Reject")["error"], "None")
            self.assertEqual(review(peer, "Approve")["error"], "Conflict")
            self.assertEqual(send("one", "Balance", "assets")["revision"], 0)

    def test_incremental_checkpoint_and_discovery(self):
        with self.host() as send:
            send("east", "Register", "server", host="localhost", port=8800, capacity=3, region="a", buildId="1")
            self.assertEqual(send("one", "Regions", "match", buildId="2")["regions"], [])
            ticket = send("one", "Start", "match", searchId=str(uuid4()), region="a", buildId="1")
            self.assertEqual(send("one", "Regions", "match", buildId="1")["regions"], [dict(id="a", available=2)])
            mid = ticket["matchId"]
            send("east", "Admit", "server", matchId=mid, playerId="one", connectionId="c", ticketId=ticket["ticketId"])
            for tick, base, data, expected in [(1,0,"YQ==","None"), (3,2,"Yg==","Conflict"),
                                                (2,1,"Yg==","None"), (2,1,"Yg==","None"), (3,2,"?","Conflict")]:
                self.assertEqual(send("east", "Checkpoint", "server", matchId=mid, tick=tick, encoding="base64",
                                      baseTick=base, payload=data)["error"], expected)
            self.assertEqual(send("east", "Restore", "server", matchId=mid)["payload"], "YWI=")

    def test_export_restore_durable_progress(self):
        request = dict(key="steps", requestId=str(uuid4()), target="one", count=1)
        with self.host() as send:
            send("publisher", "DefineQuest", "publish", key="steps", count=20, requestId=str(uuid4()))
            send("publisher", "ReportProgress", "publish", **request)
            roster(send, "one", "Create", capacity=2)
        def run(action):
            subprocess.run(["dotnet", APP, action], check=True, cwd=self.folder,
                           env=dict(os.environ, EJOY_STATE=self.folder, **self.options))
        run("export")
        backup = json.loads(Path(self.folder, "online.export.json").read_text())
        self.assertTrue(backup["operations"]["publisher:publisher/"+request["requestId"]]["until"].startswith("9999"))
        Path(self.folder, "online.json").write_text(json.dumps(backup))
        self.options["EJOY_SCOPE"] = uuid4().hex
        run("import")
        run("verify")
        with self.host() as send:
            self.assertEqual(roster(send, "one", "Sync")["error"], "None")
            send("publisher", "ReportProgress", "publish", **request)
            self.assertEqual(send("one", "Progress", "live", key="steps")["current"], 1)

    def test_deployment_policy(self):
        self.options.update(Builds__beta__Protocol="2", Builds__beta__Content="47", RegionRoutes__a__b="true")
        with self.host() as send:
            options = dict(host="localhost", port=7780, capacity=2, buildId="beta", region="b")
            self.assertEqual(send("west", "Register", "server", **options)["error"], "Forbidden")
            self.assertEqual(send("west", "Register", "server", protocol="2", content="47", **options)["error"], "None")
            fields = dict(searchId=str(uuid4()), buildId="beta", region="a")
            self.assertEqual(send("one", "Start", "match", fallbackRegion="c", **fields)["error"], "Forbidden")
            self.assertEqual(send("one", "Start", "match", fallbackRegion="b", **fields)["status"], "Assigned")

    def test_archive_audit_once(self):
        backup = dict(schema=1, auditLog={"old": dict(actor="a", action="test", target="b", at="2001-01-01T00:00:00Z")})
        Path(self.folder, "online.json").write_text(json.dumps(backup))
        for action in ["import", "archive", "archive"]:
            subprocess.run(["dotnet", APP, action], cwd=self.folder, env=dict(os.environ, EJOY_STATE=self.folder,
                           **self.options), check=True)
        archive, = Path(self.folder).glob("audit-*.json")
        self.assertEqual(json.loads(archive.read_text())["old"]["actor"], "a")
        with self.host() as send:
            self.assertEqual(send("", "Audit", "admin", credential=self.operator)["items"], [])

    def test_room_password_guard(self):
        pwd = secrets.token_urlsafe(20)
        with self.host() as a, self.host() as b:
            operation = str(uuid4())
            create = lambda password: roster(a, "owner", "Create", "Room", capacity=3, password=password, requestId=operation)
            group = create(pwd)["snapshot"]
            self.assertEqual(create(pwd)["snapshot"], group)
            self.assertEqual(create("different")["error"], "Conflict")
            params = dict(kind="Room", id=group["id"])
            listing, = roster(b, "one", "List", "Room")["items"]
            self.assertTrue(listing["requiresPassword"])
            self.assertNotIn(pwd, str([listing, group]))
            for index in range(6):
                reply = roster([a,b][index%2], "one", "Join", password="wrong", **params)
                self.assertEqual(reply["error"], "InvalidCredential" if index < 5 else "RateLimited")
            self.assertEqual(roster(a, "two", "Join", password=pwd, **params)["error"], "None")
            self.assertEqual(roster(a, "two", "ClearPassword", revision=2, **params)["error"], "Forbidden")
            self.assertEqual(roster(b, "owner", "SetPassword", revision=2, password="replacement", **params)["error"], "None")
            self.assertEqual(roster(a, "owner", "ClearPassword", revision=3, **params)["error"], "None")
            self.assertEqual(roster(b, "one", "Join", **params)["error"], "None")
        subprocess.run(["dotnet", APP, "export"], cwd=self.folder, check=True,
                       env=dict(os.environ, EJOY_STATE=self.folder, **self.options))
        self.assertNotIn(pwd, Path(self.folder, "online.export.json").read_text())

    def test_seat_approval_and_capacity(self):
        with self.host() as a, self.host() as b:
            room = roster(a, "owner", "Create", "Room", capacity=2, spectatorCapacity=1,
                          requireSeatApproval=True)["snapshot"]
            def call(actor, action, **fields):
                return roster(a, actor, action, "Room", id=room["id"], **fields)
            with ThreadPoolExecutor(max_workers=2) as pool:
                results = list(pool.map(lambda pair: roster(pair[0], pair[1], "Join", "Room", id=room["id"],
                                    role="Spectator")["error"], [(a,"one"),(b,"two")]))
            self.assertCountEqual(results, ["None", "Full"])
            watcher = ["one", "two"][results.index("None")]
            player = ["one", "two"][results.index("Full")]
            self.assertEqual(call(watcher,"Ready",revision=2)["error"], "Forbidden")
            self.assertEqual(call(watcher,"Move",revision=2,seat=1)["error"], "Forbidden")
            request = call(watcher,"RequestSeatChange",revision=2,seat=1)["snapshot"]["seatRequests"][0]
            self.assertEqual(call(watcher,"ApproveSeatChange",revision=3,seatRequestId=request["id"])["error"],"Forbidden")
        with self.host() as a:
            self.assertEqual(call("owner","Sync")["snapshot"]["seatRequests"], [request])
            self.assertEqual(call("owner","ApproveSeatChange",revision=2,seatRequestId=request["id"])["error"],"Conflict")
            updated = call("owner","ApproveSeatChange",revision=3,seatRequestId=request["id"])["snapshot"]
            self.assertEqual(updated["slots"][1]["playerId"],watcher)
            self.assertFalse(updated["slots"][1]["isReady"])
            self.assertEqual(call(player,"Join",role="Spectator")["error"],"None")
            self.assertEqual(call(watcher,"Move",revision=5,seat=0)["error"],"Forbidden")
            self.assertEqual(call("owner","Leave",revision=5)["error"],"None")
            self.assertEqual(call(watcher,"Leave",revision=6)["error"],"None")
            self.assertEqual(call(player,"Sync")["error"],"NotFound")

    def test_custom_match_and_read_only_admission(self):
        from online import SERVERS
        with self.host() as send:
            for node, port in [("east", 7001), ("west", 7002)]:
                send(node, "Register", "server", host="localhost", port=port, capacity=1, spectatorCapacity=2)
            room = roster(send, "owner", "Create", "Room", capacity=4, spectatorCapacity=2)["snapshot"]["id"]
            roster(send, "one", "Join", "Room", id=room, role="Spectator")
            opts = dict(roomId=room, searchId=str(uuid4()), requireAcceptance=True)
            self.assertEqual(send("one", "Start", "match", roomRevision=2, **opts)["error"], "Forbidden")
            self.assertEqual(send("owner", "Start", "match", roomRevision=1, **opts)["error"], "Conflict")
            self.assertEqual(send("owner", "Start", "match", roomRevision=2, **opts)["status"], "Confirming")
            self.assertEqual(send("one", "Decline", "match", searchId=opts["searchId"])["error"], "Forbidden")
            player = send("owner", "Accept", "match", searchId=opts["searchId"])
            viewer = send("one", "Current", "match")
            self.assertEqual(viewer["role"], "Spectator")
            self.assertIsNone(viewer["ticketId"])
            self.assertNotEqual(viewer["spectatorTicketId"], player["ticketId"])
            mid = player["matchId"]
            audience = dict(matchId=mid, playerId="one", connectionId="s", role="Spectator",
                            spectatorTicketId=viewer["spectatorTicketId"])
            playing = dict(matchId=mid, playerId="owner", connectionId="p", ticketId=player["ticketId"])
            self.assertEqual(send("east","Admit","server",matchId=mid,playerId="one",connectionId="s",
                                  ticketId=viewer["spectatorTicketId"])["error"], "Forbidden")
            self.assertEqual(send("east","Admit","server",**playing)["status"], "Playing")
            self.assertFalse(send("east","Admit","server",**audience)["canSubmitInput"])
            self.assertEqual(send("east","AuthorizeInput","server",**audience)["error"], "Forbidden")
            self.assertEqual(send("east","AuthorizeInput","server",**playing)["error"], "None")
            self.assertEqual(send("east","Heartbeat","server")["reserved"], 1)
            probe = Path(__file__).parent / "RelayProbe/bin/Release/net8.0/RelayProbe.dll"
            subprocess.run(["dotnet", str(probe)], check=True, timeout=15,
                           env=dict(os.environ, PROBE_URL=send.url.replace("http:", "ws:")+"/relay/"+mid+"/one",
                                    PLAYER=ACCOUNTS["one"], SERVER=SERVERS["east"], OUTSIDER=ACCOUNTS["two"], READ_ONLY="1"))
            send("east", "Checkpoint", "server", matchId=mid, tick=1, payload="ok")
            self.assertEqual(send("east", "Migrate", "server", matchId=mid,destination="west")["error"], "None")
            send("west", "RestoreComplete", "server", matchId=mid, tick=1, epoch=1)
            self.assertEqual(send("west", "Admit", "server", epoch=1, **audience)["error"], "Forbidden")
            audience["spectatorTicketId"] = send("one", "Current", "match")["spectatorTicketId"]
            self.assertEqual(send("west", "Admit", "server", epoch=1, **audience)["error"], "None")
            self.assertEqual(roster(send,"owner","Remove","Room",id=room,revision=2,target="one")["error"], "None")
            self.assertEqual(send("west","Admit","server",epoch=1,**audience)["error"],"Forbidden")
            self.assertEqual(send("west","Finish","server",epoch=1,matchId=mid)["error"], "None")
            self.assertEqual(roster(send,"owner","Sync","Room")["snapshot"]["id"], room)

    def test_spectator_datagram_direction(self):
        import socket
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as port:
            port.bind(("127.0.0.1", 0))
            self.options["EJOY_UDP_PORT"] = str(port.getsockname()[1])
        with self.host() as send, socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as client, socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as server:
            send("east", "Register", "server", host="localhost", port=7010, capacity=1, spectatorCapacity=1)
            room = roster(send, "owner", "Create", "Room", capacity=1, spectatorCapacity=1)["snapshot"]["id"]
            roster(send,"one","Join","Room",id=room,role="Spectator")
            match = send("owner","Start","match",searchId=str(uuid4()),roomId=room,roomRevision=2)
            options = dict(matchId=match["matchId"], playerId="one")
            with self.assertRaises(HTTPError) as denied:
                send("one", "Open", "datagram", **options)
            self.assertEqual(denied.exception.code, 403)
            denied.exception.close()
            watcher = send("one", "Current", "match")
            send("east", "Admit", "server", role="Spectator", connectionId="watch",
                 spectatorTicketId=watcher["spectatorTicketId"], **options)
            for name, sock in [("one", client), ("east", server)]:
                sock.settimeout(2)
                probe = send(name, "Open", "datagram", **options)
                sock.connect(("127.0.0.1",probe["port"]))
                sock.send(bytes.fromhex(probe["probe"]))
                proof = sock.recv(64).hex().upper()
                self.assertIsNone(send(name,"Confirm","datagram",proof=proof,**options)["candidate"])
            server.send(b"snapshot")
            self.assertEqual(client.recv(64), b"snapshot")
            server.settimeout(.3)
            client.send(b"input")
            with self.assertRaises(socket.timeout):
                server.recv(64)

    def test_private_room_rotation_and_spectator_listing(self):
        with self.host() as send:
            room = roster(send, "owner", "Create", "Room", capacity=1, spectatorCapacity=1,
                          private=True, password="alpha")["snapshot"]["id"]
            self.assertFalse(roster(send, "one", "List", "Room", role="Spectator")["items"])
            self.assertEqual(roster(send, "owner", "SetPassword", "Room", id=room, revision=1,
                                    password="beta")["error"], "None")
            def watch(secret):
                return roster(send, "one", "Join", "Room", id=room, role="Spectator", password=secret)["error"]
            self.assertEqual(watch("alpha"), "InvalidCredential")
            self.assertEqual(watch("beta"), "None")
            self.assertEqual(roster(send, "owner", "TransferOwnership", "Room", id=room, revision=3,
                                    target="one")["error"], "Forbidden")
            self.assertEqual(roster(send, "owner", "Remove", "Room", id=room, revision=3, target="one")["error"], "None")
            roster(send, "owner", "ClearPassword", "Room", id=room, revision=4)
            self.assertEqual(watch("beta"), "Forbidden")
            roster(send, "owner", "Leave", "Room", id=room, revision=5)
            roster(send, "owner", "Create", "Room", capacity=1, spectatorCapacity=2)
            self.assertFalse(roster(send, "two", "List", "Room")["items"])
            item, = roster(send, "two", "List", "Room", role="Spectator")["items"]
            self.assertEqual((item["playerCount"], item["spectatorCount"], item["spectatorCapacity"]), (1,0,2))

    def test_seat_requests_and_match_invalidation(self):
        with self.host() as send:
            room = roster(send,"owner","Create","Room",capacity=3,spectatorCapacity=2)["snapshot"]["id"]
            def call(actor, action, revision, **fields):
                return roster(send, actor, action, "Room", id=room, revision=revision, **fields)
            for member in ["one","two"]:
                call(member, "Join", -1, role="Spectator")
            first = call("one","RequestSeatChange",3,seat=2)["snapshot"]["seatRequests"][0]
            self.assertFalse(call("owner","RejectSeatChange",4,seatRequestId=first["id"])["snapshot"]["seatRequests"])
            call("one","RequestSeatChange",5,seat=2)
            pending = call("two","RequestSeatChange",6,seat=2)["snapshot"]["seatRequests"]
            self.assertEqual(len(pending), 2)
            self.assertEqual(call("two","Leave",7)["error"], "None")
            self.assertEqual(call("owner","ApproveSeatChange",8,seatRequestId=pending[1]["id"])["error"], "NotFound")
            self.assertEqual(call("owner","ApproveSeatChange",8,seatRequestId=pending[0]["id"])["error"], "None")
            call("one","Ready",9)
            moved = call("owner","MoveMember",10,target="one",role="Spectator",seat=0)["snapshot"]
            self.assertFalse(moved["spectatorSlots"][0]["isReady"])
            send("east","Register","server",host="localhost",port=7701,capacity=4)
            options = dict(roomId=room, roomRevision=11, searchId=str(uuid4()))
            self.assertEqual(send("owner","Start","match",**options)["status"],"Queued")
            send("west","Register","server",host="localhost",port=7702,capacity=2,spectatorCapacity=1)
            ticket = send("one","Current","match")
            self.assertEqual(ticket["serverPort"],7702)
            self.assertEqual(send("west","Heartbeat","server")["spectatorReserved"],1)
            call("owner","MoveMember",11,target="one",seat=1)
            self.assertEqual(send("owner","Current","match",searchId=options["searchId"])["status"],"Cancelled")
            self.assertEqual(send("west","Heartbeat","server")["spectatorReserved"],0)
            self.assertEqual(send("west","Admit","server",matchId=ticket["matchId"],playerId="one",connectionId="watch",
                                  role="Spectator",spectatorTicketId=ticket["spectatorTicketId"])["error"],"NotFound")
