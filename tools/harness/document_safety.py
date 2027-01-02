"""Regression checks for preview synchronization, imports and delete navigation.

Build with --release --features devtools. All files and libraries are temporary;
windows remain off screen and no real clipboard or system dialogs are used.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-document-safety-"))
source = work / "source"
(source / ".otter").mkdir(parents=True)
(source / "metadata.json").write_text('{"version":6,"notes":[],"trash":[]}')
(source / ".otter/preferences.json").write_text(json.dumps({
    "appearance": "light", "english": True, "quick_hotkey": False, "onboarding_done": True,
}))
incoming = work / "incoming"
incoming.mkdir()
xml = incoming / "Imported.xml"
xml.write_text('<title>Imported safety</title>\n<p>Imported body.</p>\n')
for name in ["FolderA", "FolderB", "FolderC", "FolderD"]:
    folder = incoming / name
    folder.mkdir()
    (folder / "Note.md").write_text(f"{name} body\n")
for name in ["Loose", "SidebarLoose"]:
    (incoming / f"{name}.md").write_text(f"{name} body\n")

script = work / "steps.txt"
script.write_text(f"""resize 1200 900
wait 1500
move 1150 850
check-document-safety shortcuts
check-document-safety ssh-passphrase
check-document-safety preview
pick {xml}
key cmd-shift-i
wait 1600
check-document-safety imported
shot imported
check-document-safety reading-refresh
wait 50
check-document-safety reading-composed
check-document-safety delete-stale
wait 1100
check-document-safety draft-kept
check-document-safety delete
wait 1600
check-document-safety deleted
shot deleted
key cmd-z
wait 800
check-document-safety reopen
key cmd-shift-z
wait 800
check-document-safety deleted-again
check-document-safety restore-pending
click 75 66
wait 400
filedrag 700 300 {incoming / 'FolderA'}|{incoming / 'FolderB'}|{incoming / 'Loose.md'}
wait 250
filedrop 700 300
wait 1800
shot home-batch
filedrag 110 135 {incoming / 'FolderC'}|{incoming / 'FolderD'}|{incoming / 'SidebarLoose.md'}
wait 250
filedrop 110 135
wait 250
shot sidebar-confirm
click 740 485
wait 1800
shot sidebar-batch
check-document-safety git-trash
""")
run = work / "run"
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(run)],
               check=True, timeout=60, env=dict(os.environ, FDL_NOBLINK="1"))
log = (run / "log").read_text()
assert "panicked" not in log, log
for phase in ["shortcuts", "ssh-passphrase", "preview", "imported", "reading-refresh", "reading-composed", "delete-stale", "draft-kept",
              "delete", "deleted", "reopen", "deleted-again", "restore-pending", "git-trash"]:
    assert f"document-safety: {phase} checked" in log, log
manifest = json.loads((run / "lib/metadata.json").read_text())
notes = manifest["notes"]
parents = {n["id"] for n in notes if n["title"] in {"FolderA", "FolderB", "FolderC", "FolderD"}}
assert len(notes) == 12 and len(parents) == 4, notes
assert {n["parentId"] for n in notes if n["title"] == "Note"} == parents, notes
assert {"Preview safety", "Loose", "SidebarLoose"} <= {n["title"] for n in notes}, notes
assert any(t["title"] == "Imported safety" for t in manifest["trash"]), manifest
preview = next(n for n in notes if n["title"] == "Preview safety")
assert "Original from B from A" in (run / "lib/Notes" / preview["filename"]).read_text()

# A manifest can parse even though Notes is a file. The error window must
# survive another failed choice, then open a working library in this process.
invalid = work / "invalid"
shutil.copytree(source, invalid)
(invalid / "Notes").write_text("ordinary file")
recovery = work / "recovery"
script.write_text(f"""wait 1300
pick {invalid}
click 300 231
wait 700
pick {source}
click 300 231
wait 1700
key cmd-n
wait 400
type recovered ok
key cmd-s
wait 650
""")
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(invalid), str(recovery)],
               check=True, timeout=60, env=dict(os.environ, FDL_NOBLINK="1"))
assert (invalid / "Notes").read_text() == (recovery / "lib/Notes").read_text() == "ordinary file"
assert any("recovered ok" in p.read_text() for p in (source / "Notes").glob("*.xml"))
print(f"Document safety checks passed: {run}")
