"""Exercise Kestrel, the shared catalog verifier and real TLS with disposable keys."""
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import time
import unittest

APP = Path(__file__).resolve().parents[1] / "Content/bin/Release/net8.0/EjoyFramework.Content.dll"


class ContentTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.root = self.folder / "public"
        self.root.mkdir()
        self.body = b"mock asset bundle"
        self.env = dict(os.environ, EJOY_CONTENT_ROOT=str(self.root), Logging__LogLevel__Default="Warning")
        self.bundle = dict(Name="level", RelativePath="maps/a.ab", Size=len(self.body),
                           Md5=hashlib.md5(self.body).hexdigest())
        self.manifest = dict(Platform="Android", Bundles=[self.bundle])
        (self.root / "maps").mkdir()
        (self.root / "maps/a.ab").write_bytes(self.body)
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        (self.root / "config.json").write_text("private")

    def serve(self, tls=False):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        self.env["ASPNETCORE_URLS"] = ("https" if tls else "http") + f"://127.0.0.1:{port}"
        process = subprocess.Popen(["dotnet", APP], env=self.env, cwd=self.folder)
        self.addCleanup(process.wait, 10)
        self.addCleanup(process.terminate)
        for _ in range(150):
            if process.poll() is not None:
                self.fail("Content host failed")
            try:
                with socket.create_connection(("127.0.0.1", port), .2):
                    break
            except OSError:
                time.sleep(.05)
        if tls:
            context = ssl.create_default_context(cafile=str(self.folder/"cert.pem"))
            self.client = http.client.HTTPSConnection("127.0.0.1", port, timeout=5, context=context)
        else:
            self.client = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        self.addCleanup(self.client.close)

    def get(self, path, status=200, method="GET", **headers):
        self.client.request(method, path, headers=headers)
        response = self.client.getresponse()
        data = response.read()
        self.assertEqual(response.status, status, path)
        return data, response.headers

    def test_legacy_ranges_and_allow_list(self):
        self.serve()
        self.assertEqual(self.get("/manifest.json")[1]["Cache-Control"], "no-cache")
        url = "/maps/a.ab"
        data, headers = self.get(url)
        self.assertEqual(data, self.body)
        self.assertEqual(self.get(url, method="HEAD")[0], b"")
        self.get(url, 304, **{"If-None-Match": headers["ETag"]})
        self.assertEqual(data[:4] + self.get(url, 206, Range="bytes=4-")[0], data)
        self.get(url, 416, Range="bytes=100-")
        self.get(url, 405, "POST")
        for path in ["/", "/maps/", "/config.json", "/.env", "/maps/%2e%2e/config.json", "/maps%2fa.ab"]:
            self.get(path, 404)
        file = self.root/"maps/a.ab"
        file.unlink()
        file.symlink_to(self.root/"config.json")
        self.get(url, 503)

    def verify(self, valid):
        result = subprocess.run(["dotnet", APP, "verify"], env=self.env, cwd=self.folder,
                                capture_output=True, timeout=10)
        self.assertEqual(result.returncode == 0, valid, result.stderr)

    def test_fail_closed(self):
        self.verify(True)
        self.env["EJOY_PRODUCTION"] = "true"
        self.verify(False)
        self.env["EJOY_PRODUCTION"] = "false"
        (self.root/"maps/a.ab").write_bytes(b"x"*len(self.body))
        self.verify(False)
        self.bundle["RelativePath"] = "../file"
        (self.folder/"file").write_bytes(self.body)
        (self.root/"manifest.json").write_text(json.dumps(self.manifest))
        self.verify(False)

    def test_https_signed_optional_blob(self):
        def openssl(*args, data=None):
            return subprocess.run(["openssl", *args], cwd=self.folder, input=data, capture_output=True,
                                  check=True).stdout
        openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost",
                "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", "tls.key", "-out", "cert.pem")
        openssl("genpkey", "-algorithm", "RSA", "-out", "sign.key")
        openssl("pkey", "-in", "sign.key", "-pubout", "-out", "public.pem")
        digest = hashlib.sha256(self.body).hexdigest()
        name = digest + ".bundle"
        (self.root/name).write_bytes(self.body)
        catalog = json.dumps(dict(SchemaVersion=1, ContentVersion=3, BuildCompatibilityId="a",
                                  MinClientVersion="1.0", MaxClientVersion="1.1", Manifest=self.manifest,
                                  Files=[dict(BundleName="level", Sha256=digest, Optional=True)]))
        signature = openssl("dgst", "-sha256", "-sign", "sign.key", data=catalog.encode())
        envelope = dict(KeyId="test", Json=catalog, Signature=base64.b64encode(signature).decode())
        (self.root/"catalog.json").write_text(json.dumps(envelope))
        self.env.update(EJOY_PUBLIC_KEY=str(self.folder/"public.pem"), EJOY_PLATFORM="Android",
                        EJOY_BUILD="a", EJOY_CLIENT_VERSION="1.0", EJOY_KEY_ID="test", EJOY_PRODUCTION="true",
                        ASPNETCORE_Kestrel__Certificates__Default__Path=str(self.folder/"cert.pem"),
                        ASPNETCORE_Kestrel__Certificates__Default__KeyPath=str(self.folder/"tls.key"))
        self.serve(tls=True)
        self.assertEqual(json.loads(self.get("/catalog.json")[0]), envelope)
        self.assertIn("immutable", self.get("/"+name)[1]["Cache-Control"])
        self.assertEqual(self.get("/"+name, 206, Range="bytes=-3")[0], self.body[-3:])
        self.get("/manifest.json", 404)
        self.env["EJOY_BUILD"] = "wrong"
        self.verify(False)
        self.env["EJOY_BUILD"] = "a"
        envelope["Json"] += " "
        (self.root/"catalog.json").write_text(json.dumps(envelope))
        self.verify(False)
