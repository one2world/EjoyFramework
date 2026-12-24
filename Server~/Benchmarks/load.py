"""Isolated local matchmaking traffic. No dependency on deployed accounts."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import secrets
import sys
import tempfile
import time
import threading
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "Server~/Tests"))
from online import host, ACCOUNTS


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--players", type=int, default=32)
    parser.add_argument("--rounds", type=int, default=2)
    parser.add_argument("--concurrency", type=int, default=8)
    parser.add_argument("--rate", type=int, default=180, help="maximum requests/second across all workers")
    options = parser.parse_args()
    if not (1 <= options.rate <= 240 and 1 <= options.players <= 512 and options.rounds > 0 and 1 <= options.concurrency <= 128):
        parser.error("Invalid player count, rounds or concurrency")
    players = ["bot" + str(i) for i in range(options.players)]
    ACCOUNTS.update({p: secrets.token_hex(32) for p in players})
    with tempfile.TemporaryDirectory() as folder, host(folder, EJOY_STORAGE="sqlite") as post:
        gate = threading.Lock()
        next_send = last_beat = time.monotonic()

        def send(*args, **kwargs):
            nonlocal next_send, last_beat
            with gate:
                time.sleep(max(0, next_send - time.monotonic()))
                next_send = time.monotonic() + 1 / options.rate
                if next_send - last_beat > 10:
                    post("east", "Heartbeat", "server")
                    last_beat = next_send
            return post(*args, **kwargs)

        send("east", "Register", "server", host="localhost", port=7447, capacity=len(players))
        def play(actor):
            start = time.monotonic()
            token = send(actor,"Login","session",device="sim")["token"]
            match = send(actor,"Start","match",credential=token,searchId=str(uuid4()))
            if match["status"] != "Assigned":
                raise RuntimeError(match["status"])
            for generation in range(2):
                reply = send("east","Admit","server",matchId=match["matchId"],playerId=actor,
                             ticketId=match["ticketId"],connectionId=str(generation))
                if reply.get("status") != "Playing":
                    raise RuntimeError(reply.get("error"))
            for reply in (send("east","Finish","server",matchId=match["matchId"]),
                          send(actor,"Logout","session",credential=token)):
                if reply["error"] != "None":
                    raise RuntimeError(reply["error"])
            return (time.monotonic() - start) * 1000
        with ThreadPoolExecutor(max_workers=options.concurrency) as pool:
            for i in range(options.rounds):
                send("east","Heartbeat","server")
                times = sorted(pool.map(play, players))
                print(json.dumps(dict(round=i+1, completed=len(times), p95CycleMs=times[int(.95*(len(times)-1))])))


if __name__ == "__main__":
    main()
