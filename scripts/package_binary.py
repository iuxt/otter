#!/usr/bin/env python3
"""Stage exactly the executable reported by this Cargo build, even with a custom target directory."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
from version import ROOT, version_files


def stage_binary(root, stage, windows=False, expected=None):
    version, _ = version_files(root)
    if expected and expected != version:
        raise ValueError(f"Requested version {expected} differs from VERSION ({version})")
    result = subprocess.run(["cargo", "build", "--profile", "dist", "--locked", "--bin", "otter",
                             "--message-format=json-render-diagnostics"], cwd=root, check=True,
                            stdout=subprocess.PIPE, encoding="utf-8")
    artifacts = []
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if item["reason"] == "compiler-artifact" and item["target"]["name"] == "otter" and item["target"]["kind"] == ["bin"] \
                and Path(item["manifest_path"]).resolve() == root / "Cargo.toml" and item.get("executable"):
            artifacts.append(Path(item["executable"]))
    name = "otter.exe" if windows else "otter"
    if len(artifacts) != 1 or artifacts[0].name != name or not artifacts[0].is_file():
        raise ValueError(f"Expected one {name} executable from Cargo")
    if version_files(root)[0] != version:
        raise ValueError("VERSION changed while building")
    binary = artifacts[0]
    stage.mkdir(parents=True, exist_ok=True)
    if windows:
        shutil.copyfile(binary.with_suffix(".pdb"), stage / "otter.pdb")
    shutil.copy2(binary, stage / name)
    return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--windows", action="store_true")
    parser.add_argument("--expect")
    args = parser.parse_args()
    try:
        print(stage_binary(ROOT, args.stage, args.windows, args.expect))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Packaging stopped: {error}\n")
