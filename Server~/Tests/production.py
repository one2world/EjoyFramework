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
                return a(player,"Start","match", searchId=str(uuid4()), teamSize=2, requireAcceptance=True)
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
