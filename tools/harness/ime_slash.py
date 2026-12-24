"""Verify slash commands through macOS marked text and commit callbacks."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-ime-slash-"))
library = work / "source"
doc_id = "aaaaaaaa-0000-0000-0000-000000000001"
note = Path("Notes") / f"{doc_id}.xml"
(library / note).parent.mkdir(parents=True)
(library / note).write_text("<title>IME slash commands</title>\n<p>TARGET</p>\n")
(library / "metadata.json").write_text(json.dumps({
    "version": 6, "trash": [],
    "notes": [{"id": doc_id, "title": "IME slash commands", "filename": note.name,
               "createdAt": "1970-01-01T00:00:01Z", "updatedAt": "1970-01-01T00:00:01Z"}],
}))
(library / ".otter").mkdir()
(library / ".otter/preferences.json").write_text(json.dumps({"english": True, "quick_hotkey": False}))

cases = [
    ("plain", "type /code", None),
    ("query-composition", "type /\nmark c\nmark code\ncommit code", None),
    ("batched-commit", "mark /code\ncommit /code", None),
    ("ideographic-comma", "commit 、\nmark code\ncommit code", "、code"),
    ("chinese-query", "type /\nmark daimakuai\ncommit 代码块", None),
    ("fullwidth", "mark ／ｃｏｄｅ\ncommit ／ｃｏｄｅ", "／ｃｏｄｅ"),
    ("word-boundary", "type x\ncommit /code", "x/code"),
    ("escape", "type /\nkey escape\nmark code\ncommit code", "/code"),
]

print(f"Artifacts: {work}", flush=True)
failed = []
for name, commands, expected_text in cases:
    script = work / f"{name}.txt"
    script.write_text(f"wait 800\nkey cmd-f\ntype TARGET\nkey escape\nkey backspace\n{commands}\nkey enter\nkey cmd-s\nwait 500\n")
    folder = work / name
    subprocess.run([sys.executable, str(here / "run.py"), str(script), str(library), str(folder)],
                   check=True, timeout=60)
    body = (folder / "lib" / note).read_text()
    doc = ET.fromstring(f"<doc>{body}</doc>")
    if expected_text is None:
        passed = doc.find("pre/code") is not None and doc.findtext("pre/code") == ""
    else:
        passed = doc.find("pre") is None and [p.text or "" for p in doc.findall("p")] == [expected_text, ""]
    print(f"{name}: {'passed' if passed else body}", flush=True)
    if not passed:
        failed.append(name)

assert not failed, f"Failed cases: {', '.join(failed)}"
