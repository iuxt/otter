#!/usr/bin/env python3
"""Shared macOS, Windows and Linux checks; run inside the platform build environment."""
import os
from pathlib import Path
import re
import subprocess
import sys

os.chdir(Path(__file__).resolve().parent.parent)
def cargo(*args, env=None):
    subprocess.run(["cargo", *args], check=True, env=env)

subprocess.run([sys.executable, "scripts/version.py"], check=True)
subprocess.run([sys.executable, "scripts/test_version.py"], check=True)
subprocess.run([sys.executable, "scripts/test_changelog.py"], check=True)
subprocess.run([sys.executable, "scripts/test_publish_github_release.py"], check=True)
subprocess.run([sys.executable, "scripts/test_sign_local_macos.py"], check=True)
subprocess.run([sys.executable, "scripts/test_dmg.py"], check=True)
cargo("test", "--release", "--workspace", "--locked")
cargo("test", "--release", "--locked", "-p", "fdl_core", "library_round_trips", "--", "--ignored",
      env={**os.environ, "FDL_ROUNDTRIP_DIR": str(Path("shared-mock/library").resolve())})
source = Path("shared-mock/guides/assets")
sample_library = Path("shared-mock/library")
asset_sources = set()
for note in (sample_library / "Notes").glob("*.xml"):
    xml = note.read_text(encoding="utf-8")
    for path in re.findall(r'\b(?:path|src|preview|cover)="((?:Images|Files|Drawings)/[^"]+)"', xml):
        _, owner, name = path.split("/", 2)
        assert owner == note.stem, f"Sample asset belongs to a different note: {path}"
        asset = Path("assets") / name if name.startswith("covers/") else source / name
        assert (sample_library / path).read_bytes() == asset.read_bytes(), f"Sample library asset is stale: {asset}"
        asset_sources.add(asset)
expected = {p for p in source.rglob("*") if p.is_file() and not p.name.startswith(".")}
assert expected <= asset_sources, f"Sample library assets are missing: {expected - asset_sources}"
print("Sample library assets match their sources")
cargo("clippy", "--release", "--workspace", "--locked", "--all-targets", "--", "-D", "warnings")
# The harness build (script driver compiled in) must stay clean too.
cargo("clippy", "--release", "--workspace", "--locked", "--all-targets", "--features", "devtools", "--", "-D", "warnings")
