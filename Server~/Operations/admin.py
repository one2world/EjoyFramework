"""Trusted operator CLI. Read one JSON command from stdin, use a route-specific bearer from the environment."""
import argparse
import json
import os
import sys
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("route", choices=["admin", "publish", "settle", "outbox", "health", "accounts", "proposals", "review"])
    args = parser.parse_args()
    base = os.environ["EJOY_URL"].rstrip("/")
    url = urlsplit(base)
    if not url.hostname or url.username or url.password or url.query or url.fragment or not (
            url.scheme == "https" or (url.scheme == "http" and url.hostname in ("127.0.0.1", "::1", "localhost"))):
        parser.error("Use HTTPS or loopback HTTP")
    token = os.environ["EJOY_ADMIN_TOKEN"]
    command = None if args.route == "health" else json.load(sys.stdin)
    if args.route == "accounts" and command.get("action") not in ("Suspend", "Restore", "Bind"):
        parser.error("Use the trusted identity integration for credential operations")
    request = Request(base + "/" + args.route, None if command is None else json.dumps(command).encode(),
                      {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
    with build_opener(NoRedirect()).open(request, timeout=10) as response:
        result = json.load(response)
    print(json.dumps(result, indent=2, ensure_ascii=False))
    if result.get("error", "None") != "None":
        sys.exit(1)


if __name__ == "__main__":
    main()
