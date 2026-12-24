"""Exercise document tabs and save guards through the scripted window."""
import datetime as dt
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-tabs-"))
source = work / "source"
(source / ".otter").mkdir(parents=True)
(source / "Notes").mkdir()
notes = []
for i, title in enumerate(["Tab A", "Tab B", "Tab C"], 1):
    ident = f"8eb491fe-d96f-45c5-a2b5-{i:012d}"
    filename = f"{ident}.xml"
    notes.append(dict(id=ident, title=title, filename=filename, updatedAt=dt.datetime.fromtimestamp(time.time() - i * 120, dt.timezone.utc).isoformat(),
                      options=dict(root_order=i)))
    (source / "Notes" / filename).write_text(f"<title>{title}</title>\n" +
        "".join(f"<p>{title} line {n}</p>\n" for n in range(120)))
(source / "metadata.json").write_text(json.dumps(dict(version=6, notes=notes, trash=[])))
preferences = json.dumps({
    "appearance": "light", "english": True, "quick_hotkey": False, "onboarding_done": True,
})
(source / ".otter/preferences.json").write_text(preferences)
script = work / "steps.txt"
script.write_text("""resize 1080 700
move 1040 650
check-tabs startup
check-tabs prepare
wait 700
key cmd-t
wait 350
check-tabs blank
shot new-tab
click 85 195
check-tabs second
shot two-tabs
click 674 69
wait 300
check-tabs plus
key cmd-t
key cmd-w
check-tabs plus
key ctrl-shift-tab
key ctrl-tab
check-tabs plus
key cmd-w
key ctrl-shift-tab
wait 300
check-tabs undo
key ctrl-tab
check-tabs peer-edit
wait 250
check-tabs peer
check-tabs conflict-prepare
key cmd-t
check-tabs conflict
key cmd-w
check-tabs replace
key cmd-w
check-tabs single
shot single-tab
key cmd-t
wait 300
click 455 255
check-tabs recent
key cmd-w
key cmd-w
check-tabs home
key cmd-w
check-tabs home
""")
run = work / "run"
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(run)],
               check=True, timeout=60, env=dict(os.environ, FDL_NOBLINK="1"))
log = (run / "log").read_text()
assert "panicked" not in log, log
for phase in ["startup", "prepare", "blank", "second", "plus", "undo", "peer", "conflict-prepare", "conflict", "replace", "single", "recent"]:
    assert f"tabs: {phase} checked" in log, log
assert log.count("tabs: home checked") == 2, log

empty = work / "empty"
(empty / ".otter").mkdir(parents=True)
(empty / ".otter/preferences.json").write_text(preferences)
(empty / "metadata.json").write_text('{"version":6,"notes":[],"trash":[]}')
empty_script = work / "empty-steps.txt"
empty_script.write_text("wait 650\ncheck-tabs empty\nshot empty-tab\nkey cmd-w\ncheck-tabs home\nkey cmd-t\ncheck-tabs empty\n")
empty_run = work / "empty-run"
subprocess.run([sys.executable, str(here / "run.py"), str(empty_script), str(empty), str(empty_run)],
               check=True, timeout=30, env=dict(os.environ, FDL_NOBLINK="1"))
empty_log = (empty_run / "log").read_text()
assert empty_log.count("tabs: empty checked") == 2 and "tabs: home checked" in empty_log and "panicked" not in empty_log, empty_log
print(f"Tabs checks passed: {run}")
