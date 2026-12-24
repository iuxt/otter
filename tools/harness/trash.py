"""Browse deleted parent documents and history using only a temporary library."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-trash-ui-"))
source = work / "source"
(source / ".otter").mkdir(parents=True)
(source / "Notes").mkdir()
folder = "11111111-1111-4111-8111-111111111111"
nested = "22222222-2222-4222-8222-222222222222"
xml = "33333333-3333-4333-8333-333333333333"
second = "44444444-4444-4444-8444-444444444444"
(source / ".otter/preferences.json").write_text(json.dumps({
    "appearance": "light", "english": True, "quick_hotkey": False,
}))

def deleted(id, title, parent=None, filename=None, root=None):
    return dict(id=id, title=title, parentId=parent, filename=filename or id + ".xml", deletedAt="2026-11-16T03:33:20Z", rootId=root)

trash = [deleted(folder, "Deleted parent"), deleted(nested, "Nested", folder, root=folder),
         deleted(xml, "Deleted XML", nested, xml + ".xml", folder),
         deleted(second, "Deleted second note", nested, second + ".xml", folder)]
(source / "metadata.json").write_text(json.dumps(dict(version=6, notes=[], trash=trash)))
xml_body = "<title>Old stored title</title>\n<p>Current deleted document.</p>\n"
second_body = "<title>Second note in Trash</title>\n<p>Current second body.</p>\n"
(source / "Notes" / f"{xml}.xml").write_text(xml_body)
(source / "Notes" / f"{second}.xml").write_text(second_body)
for id, title in [(folder, "Deleted parent"), (nested, "Nested")]:
    (source / "Notes" / f"{id}.xml").write_text(f"<title>{title}</title>\n<p>Read-only parent body.</p>\n")
old_xml = "<title>Earlier title</title>\n<p>Earlier XML body.</p>\n"
for id, ext, old in [(xml, "xml", old_xml), (second, "xml", "<title>Earlier second note</title>\n<p>Earlier second body.</p>\n")]:
    history = source / ".otter/history-trash" / id
    history.mkdir(parents=True)
    (history / f"1794700000000-aaaaaaaa.{ext}").write_text(old)
    (history / f"1794700000000-aaaaaaaa.{ext}.name").write_text("Before deletion")

script = work / "steps.txt"
script.write_text("""resize 1200 900
wait 800
click 217 875
wait 350
click 430 109
wait 300
move 1150 850
shot deleted-parent
click 420 315
wait 300
shot nested-parent
click 420 315
wait 300
shot readonly-document
key e
type SHOULD_NOT_WRITE
click 1087 24
wait 300
shot xml-history
type SHOULD_NOT_WRITE_HISTORY
click 950 877
wait 500
shot history-copy
click 217 875
wait 300
click 430 109
wait 300
click 420 315
wait 300
click 420 351
wait 300
shot readonly-second-note
key e
type SHOULD_NOT_WRITE_SECOND_NOTE
click 1150 24
wait 250
click 735 485
wait 600
key cmd-down
type RESTORED_EDIT
wait 800
move 1150 850
shot restored-editable
""")
run = work / "run"
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(run)],
               check=True, timeout=60, env=dict(os.environ, FDL_NOBLINK="1"))
lib = run / "lib"
manifest = json.loads((lib / "metadata.json").read_text())
assert {t["id"] for t in manifest["trash"]} == {folder, nested, xml}, manifest
assert (lib / "Notes" / f"{xml}.xml").read_text() == xml_body, "Viewing Trash must not write the original"
copies = [n for n in manifest["notes"] if n["id"] != second]
assert len(copies) == 1 and "Before deletion" in copies[0]["title"], copies
copy_body = (lib / "Notes" / copies[0]["filename"]).read_text()
assert "Earlier XML body." in copy_body and "Current deleted document." not in copy_body, copy_body
restored = (lib / "Notes" / f"{second}.xml").read_text()
assert "RESTORED_EDIT" in restored and "SHOULD_NOT_WRITE" not in restored, restored
for path in lib.rglob("*.xml"):
    assert "SHOULD_NOT_WRITE" not in path.read_text(), path
for path in (source / ".otter/history-trash" / xml).iterdir():
    assert (lib / ".otter/history-trash" / xml / path.name).read_bytes() == path.read_bytes()
assert (lib / ".otter/history" / second / "1794700000000-aaaaaaaa.xml").read_text().startswith("<title>Earlier second note</title>")
assert "panicked" not in (run / "log").read_text()

keep = "55555555-5555-4555-8555-555555555555"
keep_body = "<title>Keep in Trash</title>\n<p>Cancel permanent deletion.</p>\n"
(source / "Notes" / f"{keep}.xml").write_text(keep_body)
kept = deleted(keep, "Keep in Trash")
kept["deletedAt"] = "2026-11-15T03:33:20Z"
(source / "metadata.json").write_text(json.dumps(dict(version=6, notes=[], trash=[*trash, kept])))
for id in [folder, nested, xml, second, keep]:
    for directory in ["Images", "Files", "Drawings"]:
        owned = source / directory / id
        owned.mkdir(parents=True)
        (owned / "original.txt").write_text(id)
script.write_text("""resize 1200 900
wait 800
click 217 875
wait 350
rclick 430 165
wait 300
click 500 284
wait 300
click 570 505
wait 350
click 430 109
wait 300
click 420 315
wait 300
click 420 315
wait 300
click 1053 24
wait 300
shot child-delete-confirm
click 700 505
wait 600
shot child-deleted
rclick 430 109
wait 300
shot trash-menu
click 500 228
wait 300
shot branch-delete-confirm
click 700 505
wait 600
shot branch-deleted
""")
purged = work / "purged"
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(purged)],
               check=True, timeout=60, env=dict(os.environ, FDL_NOBLINK="1"))
lib = purged / "lib"
manifest = json.loads((lib / "metadata.json").read_text())
assert not manifest["notes"] and [t["id"] for t in manifest["trash"]] == [keep], manifest
assert list((lib / "Notes").iterdir()) == [lib / "Notes" / f"{keep}.xml"]
assert (lib / "Notes" / f"{keep}.xml").read_text() == keep_body
for directory in ["Images", "Files", "Drawings"]:
    assert list((lib / directory).iterdir()) == [lib / directory / keep]
    assert (lib / directory / keep / "original.txt").read_text() == keep
assert not list((lib / ".otter/history-trash").iterdir())
assert not (lib / ".otter/purge").exists()
assert "panicked" not in (purged / "log").read_text()
print(f"Trash navigation, history, restore, and permanent deletion verified; screenshots: {run} and {purged}")
