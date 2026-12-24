"""Off-screen regressions for read-only Find, sidebar renames and version previews."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-find-history-"))
note = "aaaaaaaa-0000-4000-8000-000000000001"
snapshot = Path(".otter/history") / note / "1760000000000-aaaa0000.xml"
old = "<title>原来</title><p>过去</p>\n"

find = """move 100 620
key cmd-f
wait 300
type a
wait 300
click 870 121
wait 400
"""
rename = """rclick 80 166
wait 350
click 142 488
wait 300
key cmd-a
type dog
key enter
wait 400
"""


def run(name, steps):
    reading = name == "reading"
    title, body = ("例子", "a中a") if reading else ("cat", "正文")
    source = work / f"{name}-source"
    (source / "Notes").mkdir(parents=True)
    (source / ".otter").mkdir()
    (source / ".otter/preferences.json").write_text(json.dumps({
        "language": "zh", "english": False, "quick_hotkey": False, "appearance": "light", "onboarding_done": True,
    }))
    entry = {"id": note, "title": title, "filename": f"{note}.xml", "options": {"reading": reading}}
    (source / "metadata.json").write_text(json.dumps({"version": 6, "notes": [entry], "trash": []}))
    xml = Path("Notes") / entry["filename"]
    content = f"<p>{body}</p>"
    reminder = '<time expire-time="1900000000000" notify-time="1900000000000" should-notify="true">Date</time>'
    if name == "live-reminder":
        content = f"<p>{body}{reminder}</p>"
    if name == "cells":
        content = ('<table><colgroup><col width="180"/><col width="180"/></colgroup><tbody><tr>'
                   '<td><p>First cell</p></td><td><p>Second cell</p></td></tr></tbody></table><p>needle elsewhere</p>')
    (source / xml).write_text(f"<title>{title}</title>{content}\n")
    if name in ("preview", "reenter", "live-reminder", "old-reminder"):
        (source / snapshot).parent.mkdir(parents=True)
        (source / snapshot).write_text(old.replace("过去", reminder) if name == "old-reminder" else old)
    script = work / f"{name}.txt"
    finish = "key cmd-q\nwait 600\nshot still-running\n" if name == "reenter" else ""
    script.write_text(f"resize 1200 850\nwait 1350\n{steps}\nshot done\n{finish}")
    out = work / name
    subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(out)],
                   check=True, timeout=45, env=dict(os.environ, FDL_NOBLINK="1"))
    log = (out / "log").read_text()
    assert "panicked" not in log and (out / "done.png").exists(), log
    for line in steps.splitlines():
        if line.startswith("check-document-safety "):
            assert f"document-safety: {line.split()[1]} checked" in log, log
    lib = out / "lib"
    expected = "dog" if name in ("title", "preview") else title
    if name == "undo-title":
        expected = "catTEST"
    actual = json.loads((lib / "metadata.json").read_text())["notes"][0]["title"]
    assert actual == expected, (name, actual, log)
    if name.endswith("-reminder"):
        assert log.count("notification:") == int(name == "live-reminder"), log
    if name in ("preview", "reenter"):
        assert (lib / snapshot).read_text() == old
        assert "正文NEW" in (lib / xml).read_text()
        assert not (out / "still-running.png").exists(), log
    elif name == "undo-title":
        assert "<title>catTEST</title>" in (lib / xml).read_text()
    elif name == "cells":
        saved = (lib / xml).read_text()
        assert "<td><p>First cell</p></td><td><p>Second cell</p></td>" in saved and "<p> elsewhere</p>" in saved, saved
    else:
        assert (lib / xml).read_text() == (source / xml).read_text()


run("reading", find + """check-document-safety find-reading
click 946 322
wait 420
click 946 322
wait 350
""")
run("title", find + "check-document-safety find-title\n" + rename + """check-document-safety find-renamed
click 944 320
wait 980
""")
history = """click 1104 23
wait 350
click 971 475
wait 650
"""
run("undo-title", rename + """key cmd-z
wait 600
click 398 160
type TEST
wait 980
""")
for case in ("live-reminder", "old-reminder"):
    run(case, history + "check-document-safety preview-reminders\n")
run("preview", history + rename + """check-document-safety preview-renamed
key escape
wait 450
key escape
wait 300
click 368 229
type NEW
wait 1050
""")
run("reenter", history + """click 740 110
wait 250
click 376 229
type NEW
click 1030 217
wait 1200
check-document-safety preview-saved
""")
run("cells", """drag 370 246 562 246
wait 250
check-document-safety cells-selected
key cmd-f
wait 220
type needle
wait 350
key escape
wait 280
key backspace
wait 1100
""")
print(f"Find and history checks passed: {work}")
