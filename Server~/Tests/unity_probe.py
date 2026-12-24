"""Run the Unity SDK against a local SQLite host. Use a disposable test project."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root / "Server~/Tests"))
from online import host, ACCOUNTS


def main(editor, project, report):
    assets = Path(project) / "Assets"
    if not assets.is_dir():
        raise ValueError("Expected a disposable Unity project")
    folder = Path(tempfile.mkdtemp(prefix="FrameworkOnlineProbe", dir=assets))
    try:
        template, = (root/"Tests/Editor/GamePlay.Tests").glob("*.asmdef")
        assembly = json.loads(template.read_text())
        assembly["name"] = "OnlineIntegration"
        (folder/"OnlineIntegration.asmdef").write_text(json.dumps(assembly))
        shutil.copy(Path(__file__).with_name("OnlineIntegrationTests.cs"), folder)
        with tempfile.TemporaryDirectory() as state, host(state, EJOY_STORAGE="sqlite", EJOY_REQUIRE_SESSION="true") as send:
            send("east", "Register", "server", host="localhost", port=7990, capacity=2, spectatorCapacity=2, region="east")
            subprocess.run([editor, "-batchmode", "-nographics", "-projectPath", project, "-logFile", report+".log",
                            "-runTests", "-testPlatform", "EditMode", "-testResults", report, "-testFilter", "OnlineIntegrationTests"],
                           env=dict(os.environ, SMOKE_URL=send.url, SMOKE_A=ACCOUNTS["owner"], SMOKE_B=ACCOUNTS["one"]),
                           check=True, timeout=300)
        if ET.parse(report).getroot().get("passed") != "1":
            raise RuntimeError("SDK integration failed")
        print("Unity SDK integration passed")
    finally:
        shutil.rmtree(folder)
        folder.with_suffix(".meta").unlink(missing_ok=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
