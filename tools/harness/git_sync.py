"""Open a library, configure Git, commit and view article history through the native UI.

Build with --release --features devtools. Uses only a temporary library;
no Git executable, network, real clipboard or installed application.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zlib

here = Path(__file__).resolve().parent
library_version = json.loads((here / "lib_clean/metadata.json").read_text(encoding="utf-8"))["version"]
work = Path(tempfile.mkdtemp(prefix="otter-git-ui-"))
source = work / "source"
(source / ".otter").mkdir(parents=True)
doc_id = "aaaaaaaa-0000-4000-8000-000000000001"
body = "<title>Git regression</title>\n<p>Keep this body.</p>\n"
(source / "Notes").mkdir()
(source / f"Notes/{doc_id}.xml").write_text(body)
(source / "metadata.json").write_text(json.dumps({
    "version": library_version, "trash": [],
    "notes": [{"id": doc_id, "title": "Git regression", "filename": f"{doc_id}.xml", "createdAt": "1970-01-01T00:00:01Z", "updatedAt": "1970-01-01T00:00:01Z"}],
}))
(source / ".otter/preferences.json").write_text(json.dumps({
    "appearance": "light", "english": True, "quick_hotkey": False,
}))
script = work / "steps.txt"
script.write_text("""resize 1200 860
wait 1700
move 1150 950
key cmd-,
wait 300
click 120 192
wait 300
shot library-settings
click 120 223
wait 300
click 880 216
key cmd-a
type ui@example.invalid
click 880 353
type ui-secret-token
click 600 285
type ssh://git@example.invalid:2222/notes.git
click 600 686
type https://lfs.example.invalid/notes.git/info/lfs
click 600 422
type old-key
pick /tmp/otter-ui-test-key
click 1010 422
wait 150
click 600 490
type ui-secret-passphrase
pick /tmp/otter-ui-test-ca.crt
click 1010 755
wait 150
pick /tmp/otter-ui-client 证书.crt
click 1010 854
wait 150
pick
click 1010 854
wait 150
wheel 600 750 140
wait 250
click 600 783
type old-private-key
pick /tmp/other folder/device.pem
click 1010 783
wait 150
pick
click 1010 783
wait 350
wheel 600 750 -140
wait 300
move 1150 800
shot masked-token
click 1010 549
wait 200
click 960 621
wait 350
shot configured
click 560 216
key cmd-a
mark Git UI
commit Git UI Tester
click 142 24
wait 300
click 110 98
wait 1500
click 390 788
wait 200
key cmd-a
type First UI commit
wait 250
click 400 832
wait 1500
shot committed
click 970 24
wait 300
shot settings-after-commit
click 142 24
wait 300
click 110 166
wait 300
click 1104 24
wait 300
shot article-menu
click 1070 475
wait 700
shot git-history
type SHOULD_NOT_WRITE
wait 200
key escape
key escape
wait 300
shot returned
""")
run = work / "native-git-integration"
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(run)],
               check=True, timeout=60, env=dict(os.environ, FDL_NOBLINK="1"))
lib = run / "lib"
metadata = json.loads((lib / "metadata.json").read_text())
assert metadata["version"] == library_version and len(metadata["notes"]) == 1, metadata
assert metadata["notes"][0]["filename"] == f"{doc_id}.xml"
assert metadata["notes"][0]["title"] == "Git regression"
assert (lib / f"Notes/{doc_id}.xml").read_text() == body
repo = lib / ".git"
attributes = (lib / ".gitattributes").read_text()
for folder in ("Images", "Files", "Drawings"):
    assert f"/{folder}/** filter=lfs diff=lfs merge=lfs -text" in attributes
assert ".otter/" in (lib / ".gitignore").read_text().splitlines()
assert not (lib / ".otter/format.json").exists()
config = (repo / "config").read_text()
app_config = (lib / ".otter/git.json").read_text()
for secret in ("ui-secret-token", "ui-secret-passphrase"):
    assert secret not in config and secret not in app_config
saved = json.loads(app_config)
assert saved["name"] == "Git UI Tester" and saved["email"] == "ui@example.invalid", saved
assert saved["remote"] == "ssh://git@example.invalid:2222/notes.git", saved
assert saved["lfs_url"] == "https://lfs.example.invalid/notes.git/info/lfs", saved
assert saved["ssh_key"] == "/tmp/otter-ui-test-key" and saved["lfs_ca_info"] == "/tmp/otter-ui-test-ca.crt", saved
assert saved["lfs_client_cert"] == "/tmp/otter-ui-client 证书.crt" and "otter-ui-client" not in config
assert saved["lfs_client_key"] == "/tmp/other folder/device.pem" and "device.pem" not in config
assert saved["auto_pull_minutes"] == 1, saved
assert "ssh://git@example.invalid:2222/notes.git" in config
assert "/tmp/otter-ui-test-key" in config and "/tmp/otter-ui-test-ca.crt" in config
commit = (repo / "refs/heads/main").read_text().strip()
contents = zlib.decompress((repo / "objects" / commit[:2] / commit[2:]).read_bytes())
assert b"First UI commit" in contents and b"Git UI Tester <ui@example.invalid>" in contents
for name in ("library-settings", "masked-token", "configured", "committed", "settings-after-commit", "article-menu", "git-history", "returned"):
    assert (run / f"{name}.png").is_file(), name
print(f"Git UI: author, commit, SSH key and LFS certificate/key pickers, secret privacy and readonly history verified; screenshots: {run}")
