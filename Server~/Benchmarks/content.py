"""Measure loopback GET and Range reads, including response validation."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--concurrency", type=int, default=8)
    parser.add_argument("--requests", type=int, default=64)
    args = parser.parse_args()
    if not 1 <= args.concurrency <= 128 or not 1 <= args.requests <= 10000:
        parser.error("Invalid concurrency or request count")
    app = Path(__file__).resolve().parents[1] / "Content/bin/Release/net8.0/EjoyFramework.Content.dll"
    with tempfile.TemporaryDirectory() as folder:
        data = bytes(range(256)) * 16384
        Path(folder, "map.ab").write_bytes(data)
        bundle = dict(Name="map.ab", Size=len(data), Md5=hashlib.md5(data).hexdigest())
        Path(folder, "manifest.json").write_text(json.dumps(dict(Bundles=[bundle])))
        env = {k: os.environ[k] for k in ("PATH", "HOME", "DOTNET_ROOT", "SystemRoot") if k in os.environ}
        env.update(EJOY_CONTENT_ROOT=folder, ASPNETCORE_URLS="http://127.0.0.1:0",
                   Logging__LogLevel__Default="Warning")
        env["Logging__LogLevel__Microsoft.Hosting.Lifetime"] = "Information"
        with subprocess.Popen(["dotnet", app], cwd=folder, env=env, stdout=subprocess.PIPE, text=True) as host:
            try:
                address = next(urlsplit(line.split()[-1]) for line in host.stdout if "http://127.0.0.1:" in line)

                def read(index):
                    start = time.perf_counter()
                    client = http.client.HTTPConnection(address.hostname, address.port, timeout=10)
                    try:
                        offset = len(data) // 2 if index % 2 else 0
                        client.request("GET", "/map.ab", headers={"Range": f"bytes={offset}-"} if offset else {})
                        response = client.getresponse()
                        body = response.read()
                        if response.status != (206 if offset else 200) or body != data[offset:]:
                            raise ValueError("Invalid content response")
                        return (time.perf_counter()-start)*1000, len(body)
                    finally:
                        client.close()

                with ThreadPoolExecutor(args.concurrency) as pool:
                    read(0)
                    start = time.perf_counter()
                    times, sizes = zip(*pool.map(read, range(args.requests)))
                    elapsed = time.perf_counter()-start
                    print(json.dumps(dict(requests=len(times), concurrency=args.concurrency,
                                          p95Ms=sorted(times)[int(.95*(len(times)-1))],
                                          MiBps=sum(sizes)/(1024*1024)/elapsed)))
            finally:
                host.terminate()


if __name__ == "__main__":
    main()
