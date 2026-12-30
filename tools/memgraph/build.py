"""Build a local-only adapter against the adjacent ios-xtools source checkout."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

root = Path(__file__).resolve().parents[2]
xtools = Path(os.environ.get("IOS_XTOOLS_ROOT", root.parent / "ios-xtools")).resolve()
parser = xtools / "crates/xmalloc-history"
build = root / "target/memgraph-adapter"
build.mkdir(parents=True, exist_ok=True)
profile = "release" if "--release" in sys.argv else "debug"
deps = (parser / "Cargo.toml").read_text().split("[dependencies]", 1)[1]
deps = deps.replace('"../xsym"', json.dumps(str(xtools / "crates/xsym")))
(build / "Cargo.toml").write_text('''[workspace]
[package]
name = "up-memgraph-export"
version = "0.1.0"
edition = "2021"
[[bin]]
name = "up-memgraph-export"
path = "main.rs"
[dependencies]
serde_json = "1"
''' + deps)
modules = "calltree calltree_name_overrides format images memgraph maphash msl name_overrides nodes regions sidecar signature uniquing"
paths = ''.join(f'#[path={json.dumps(str(parser / "src" / (m+".rs")))}] mod {m};\n'
                for m in modules.split())
(build / "main.rs").write_text("#![allow(dead_code)]\n" + paths + Path(__file__).with_name("export.rs").read_text())
subprocess.run(["cargo", "build", *(["--release"] if profile == "release" else [])], cwd=build, check=True)
dest = root / "target" / profile
dest.mkdir(exist_ok=True)
suffix = ".exe" if os.name == "nt" else ""
shutil.copy2(build / "target" / profile / ("up-memgraph-export" + suffix), dest)

# Ship both offline readers alongside the server. Never resolve host Apple tools.
subprocess.run(["cargo", "build", "--release", "-p", "xfootprint", "-p", "xvmmap"],
               cwd=xtools, check=True)
for tool in ("xfootprint", "xvmmap"):
    shutil.copy2(xtools / "target/release" / (tool + suffix), dest)

collector = xtools / "target/release" / ("xmsl-collector" + suffix)
if collector.is_file():
    shutil.copy2(collector, dest)
