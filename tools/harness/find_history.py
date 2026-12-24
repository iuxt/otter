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
    (source / xml).write_text(f"<title>{title}</title><p>{body}</p>\n")
    if name == "preview":
        (source / snapshot).parent.mkdir(parents=True)
        (source / snapshot).write_text(old)
    script = work / f"{name}.txt"
    script.write_text(f"resize 1200 850\nwait 1350\n{steps}\nshot done\n")
    out = work / name
    subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(out)],
                   check=True, timeout=45, env=dict(os.environ, FDL_NOBLINK="1"))
    log = (out / "log").read_text()
    assert "panicked" not in log and (out / "done.png").exists(), log
    for line in steps.splitlines():
        if line.startswith("check-document-safety "):
            assert f"document-safety: {line.split()[1]} checked" in log, log
    lib = out / "lib"
    assert json.loads((lib / "metadata.json").read_text())["notes"][0]["title"] == (title if reading else "dog")
    if name == "preview":
        assert (lib / snapshot).read_text() == old
        assert "正文NEW" in (lib / xml).read_text()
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
run("preview", """click 1104 23
wait 350
click 971 475
wait 650
""" + rename + """check-document-safety preview-renamed
key escape
wait 450
key escape
wait 300
click 368 229
type NEW
wait 1050
""")
print(f"Find and history checks passed: {work}")
