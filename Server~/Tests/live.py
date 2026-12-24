import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from uuid import uuid4
from urllib.error import HTTPError
from concurrent.futures import ThreadPoolExecutor

from online import host, ACCOUNTS, SERVERS
from platform_tests import register


class LiveTests(unittest.TestCase):
    def test_role_separation_and_concurrent_writes(self):
        with tempfile.TemporaryDirectory() as folder, host(folder) as send:
            for actor, route in [("east", "publish"), ("owner", "publish"), ("publisher", "server"),
                                 ("publisher", "live"), ("east", "live"), ("owner", "server")]:
                with self.assertRaises(HTTPError) as denied:
                    send(actor, "SetConfig", route, key="season", requestId=str(uuid4()))
                denied.exception.close()
                self.assertEqual(denied.exception.code, 403)

            def save(_):
                return send("owner", "Save", "live", key="save", requestId=str(uuid4()), value="YQ==")["error"]

            with ThreadPoolExecutor(max_workers=8) as clients:
                results = list(clients.map(save, range(64)))
            self.assertEqual(results.count("None"), 1)
            self.assertEqual(results.count("Conflict"), 63)

    def test_services(self):
        with tempfile.TemporaryDirectory() as folder, host(folder) as send:
            def live(player, action, key="spring", **fields):
                fields.setdefault("requestId", str(uuid4()))
                route = "publish" if player == "publisher" else "live"
                return send(player, action, route, key=key, **fields)

            self.assertEqual(live("owner", "Save", value="YQ==")["version"], 1)
            self.assertEqual(live("owner", "Save", value="Yg==")["error"], "Conflict")
            self.assertEqual(live("owner", "Load")["save"]["data"], "YQ==")
            self.assertEqual(live("one", "Load")["error"], "NotFound")
            for player, score in [("owner", 3), ("one", 3), ("two", 1)]:
                live("publisher", "Score", target=player, score=score)
            self.assertEqual([row["rank"] for row in live("one", "Leaderboard")["rows"]], [1, 1, 3])
            page = live("one", "Leaderboard", offset=1, limit=1)["rows"]
            self.assertEqual([row["rank"] for row in page], [1])
            live("publisher", "Score", target="two", score=5)
            self.assertEqual([row["rank"] for row in live("one", "Leaderboard")["rows"]], [1, 2, 2])
            live("publisher", "Score", target="two", score=0)
            self.assertEqual(live("one", "Leaderboard", limit=1)["rows"][0]["score"], 5)
            now = int(time.time() * 1000)
            live("publisher", "Schedule", start=now-10000, end=now+60000, value="season")
            self.assertEqual(live("one", "Activity")["status"], "Active")
            live("publisher", "SetConfig", value="v2")
            self.assertEqual(live("one", "Config")["value"], "v2")
            mail = live("publisher", "Deliver", target="one", item="coin", count=3)["id"]
            self.assertEqual(live("two", "Claim", mail)["error"], "NotFound")
            live("one", "ReadMail", mail)
            key = str(uuid4())
            grant = live("one", "Claim", mail, requestId=key)
            self.assertEqual(grant["attachments"][0]["count"], 3)
            self.assertEqual(grant, live("one", "Claim", mail, requestId=key))
            self.assertEqual(live("one", "Claim", mail)["error"], "Conflict")
            live("owner", "CreateGuild")
            live("one", "JoinGuild")
            self.assertEqual(live("one", "TransferGuild", target="one")["error"], "Forbidden")
            self.assertEqual(live("owner", "TransferGuild", target="one")["error"], "None")
            live("owner", "LeaveGuild")
            member, = live("one", "Guild")["guild"]["members"]
            self.assertEqual(member["role"], "Leader")

    def test_duplex_relay(self):
        with tempfile.TemporaryDirectory() as folder, host(folder) as send:
            register(send)
            match = send("owner", "Start", "match", searchId=str(uuid4()))
            send("east", "Admit", "server", matchId=match["matchId"], playerId="owner",
                 connectionId="connection", ticketId=match["ticketId"])
            url = send.url.replace("http:", "ws:") + "/relay/" + match["matchId"] + "/owner"
            probe = Path(__file__).parent / "RelayProbe/bin/Release/net8.0/RelayProbe.dll"
            subprocess.run(["dotnet", str(probe)], check=True, timeout=15,
                           env=dict(os.environ, PROBE_URL=url, OUTSIDER=ACCOUNTS["one"],
                                    PLAYER=ACCOUNTS["owner"], SERVER=SERVERS["east"]))


if __name__ == "__main__":
    unittest.main()
