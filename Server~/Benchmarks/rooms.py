"""Local custom-room lifecycle latency, including password verification and spectator admission."""
import argparse
import json
import os
from pathlib import Path
import secrets
import sys
import tempfile
import time
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "Tests"))
from online import host
from platform_tests import roster


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rounds", type=int, default=20)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("Expected positive round count")
    storage = "postgres" if os.environ.get("EJOY_DATABASE") else "sqlite"
    samples = {"create": [], "join": [], "admission": [], "cycle": []}

    def check(reply):
        if reply.get("error") != "None":
            raise RuntimeError(reply.get("error"))
        return reply

    with tempfile.TemporaryDirectory() as folder, host(folder, EJOY_STORAGE=storage, EJOY_SCOPE=uuid4().hex) as send:
        check(send("east", "Register", "server", host="localhost", port=7781, capacity=1, spectatorCapacity=1))
        for iteration in range(args.rounds + 1):
            password = secrets.token_urlsafe(16)
            start = time.perf_counter()
            room = check(roster(send, "owner", "Create", "Room", capacity=1,
                                spectatorCapacity=1, password=password))["snapshot"]["id"]
            created = time.perf_counter()
            check(roster(send, "one", "Join", "Room", id=room, role="Spectator", password=password))
            joined = time.perf_counter()
            player = check(send("owner", "Start", "match", roomId=room, roomRevision=2, searchId=str(uuid4())))
            spectator = check(send("one", "Current", "match"))
            mid = player["matchId"]
            check(send("east", "Admit", "server", matchId=mid, playerId="owner", connectionId="p",
                       ticketId=player["ticketId"]))
            result = check(send("east", "Admit", "server", matchId=mid, playerId="one", connectionId="s",
                                role="Spectator", spectatorTicketId=spectator["spectatorTicketId"]))
            if result["canSubmitInput"] or result["status"] != "Playing":
                raise RuntimeError("Unexpected observer permissions")
            admitted = time.perf_counter()
            check(send("east", "Finish", "server", matchId=mid))
            check(roster(send, "owner", "Leave", "Room", id=room, revision=2))
            if iteration:
                samples["create"].append(created-start)
                samples["join"].append(joined-created)
                samples["admission"].append(admitted-joined)
                samples["cycle"].append(time.perf_counter()-start)
    print(json.dumps(dict(storage=storage, rounds=args.rounds,
                          p95Ms={k: round(1000*sorted(v)[int(.95*(len(v)-1))], 3) for k,v in samples.items()})))


if __name__ == "__main__":
    main()
