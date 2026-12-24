"""Content-aware Markdown table widths, through the native paste/import paths.

Build with --release --features devtools, then run this file.
FDL_BIN selects another build. Only a fake clipboard and scratch libraries are used.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-table-paste-"))
source = work / "source"
(source / "Notes").mkdir(parents=True)
doc_id = "aaaaaaaa-0000-0000-0000-000000000001"
(source / ".otter").mkdir()
(source / "metadata.json").write_text(json.dumps({
    "version": 6, "trash": [],
    "notes": [{"id": doc_id, "title": "Markdown table widths", "filename": f"{doc_id}.xml", "createdAt": "1970-01-01T00:00:01Z", "updatedAt": "1970-01-01T00:00:01Z"}],
}))
(source / ".otter/preferences.json").write_text(json.dumps({
    "appearance": "light", "english": True, "quick_hotkey": False,
}))
original = "<title>Markdown table widths</title>\n<p>PASTE HERE</p>\n"
(source / "Notes" / f"{doc_id}.xml").write_text(original)
markdown = """| ID | Status | Description |
| ---: | :---: | --- |
| 1 | OK | A longer description should get more room than a short identifier or status. |
| 2 | Done | 中文内容也应得到足够的空间，避免每一行只有几个字。 |
"""
clipboard = work / "table.md"
clipboard.write_text(markdown)


def run(name, commands, library=source):
    folder = work / name
    script = work / f"{name}.txt"
    script.write_text(f"""resize 1200 850
wait 1200
move 1100 700
{commands}
wait 800
move 1100 700
shot result
""")
    subprocess.run([sys.executable, str(here / "run.py"), str(script), str(library), str(folder)],
                   env=dict(os.environ, FDL_NOBLINK="1"), check=True, timeout=60)
    return folder


def tables(folder):
    result = []
    for path in (folder / "lib" / "Notes").glob("*.xml"):
        doc = ET.fromstring("<doc>" + path.read_text() + "</doc>")
        result.extend(doc.findall("table"))
    return result


def verify(folder, expected=None):
    found = tables(folder)
    assert len(found) == 1, f"expected one table; see {folder}"
    table = found[0]
    widths = [int(c.get("width")) for c in table.findall("colgroup/col")]
    assert len(widths) == 3 and 50 <= widths[0] < widths[1] < 200 < widths[2] <= 480, widths
    assert sum(widths) <= 720, widths
    text = "".join(table.itertext())
    assert "A longer description" in text and "中文内容" in text, text
    if expected is not None:
        assert ET.canonicalize(ET.tostring(table, encoding="unicode"), strip_text=True) == expected
    print(f"{folder.name}: saved widths {widths}", flush=True)
    return ET.canonicalize(ET.tostring(table, encoding="unicode"), strip_text=True)


print(f"Artifacts: {work}", flush=True)
paste = f"""key cmd-f
type PASTE HERE
key escape
key backspace
wait 200
clip text {clipboard}
key cmd-v
wait 500
"""
pasted = run("paste", paste)
expected = verify(pasted)
verify(run("reopen", "", pasted / "lib"), expected)
undone = run("undo", paste + "key cmd-z")
assert not tables(undone), f"undo left a table; see {undone}"
doc = ET.fromstring("<doc>" + (undone / "lib" / "Notes" / f"{doc_id}.xml").read_text() + "</doc>")
assert all(not "".join(p.itertext()) for p in doc.findall("p"))
print("undo: restored empty paste target", flush=True)
verify(run("redo", paste + "key cmd-z\nwait 200\nkey cmd-shift-z"), expected)
imported = run("import", f"pick {clipboard}\nkey cmd-shift-i")
notes = json.loads((imported / "lib/metadata.json").read_text())["notes"]
entry = next(note for note in notes if note["id"] != doc_id)
assert entry["filename"] == f'{entry["id"]}.xml'
body = (imported / "lib/Notes" / entry["filename"]).read_text()
table = ET.fromstring("<doc>" + body + "</doc>").find("table")
assert [column.get("width") for column in table.findall("colgroup/col")] == ["50", "72", "480"]
print("import: saved DocxXML with content-aware widths", flush=True)

resized = run("resize", "move 396 230\nwait 200\ndrag 396 230 426 230", pasted / "lib")
assert [c.get("width") for c in tables(resized)[0].findall("colgroup/col")] == ["80", "72", "480"]
reopened = run("resize_reopen", "", resized / "lib")
assert [c.get("width") for c in tables(reopened)[0].findall("colgroup/col")] == ["80", "72", "480"]
print("resize: manual width persisted after reopening", flush=True)

# An explicitly sized table remains unchanged by save/reopen.
explicit = source / "Notes" / f"{doc_id}.xml"
explicit.write_text('<title>Explicit widths</title>\n<table><colgroup><col width="85"/><col width="420"/></colgroup>'
                    '<tbody><tr><td><p>Short</p></td><td><p>Long content stays at its saved width.</p></td></tr></tbody></table>\n')
folder = run("explicit", "")
assert [c.get("width") for c in tables(folder)[0].findall("colgroup/col")] == ["85", "420"]
print("explicit: preserved saved widths", flush=True)
