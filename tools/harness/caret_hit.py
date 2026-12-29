"""Check clicks and drag endpoints on both sides of trailing punctuation."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-caret-hit-"))
library = work / "source"
manifest = json.loads((here / "lib_clean/metadata.json").read_text())
entry = manifest["notes"][0]
entry["title"] = "Caret"
note = Path("Notes") / entry["filename"]
(library / note).parent.mkdir(parents=True)
(library / "metadata.json").write_text(json.dumps(manifest))
(library / ".otter").mkdir()
(library / ".otter/preferences.json").write_text(json.dumps({"theme": "craft", "quick_hotkey": False}))

# Craft at 1200pt: body starts at x=346, full-width characters advance 15pt.
cases = [
    ("选择文字；", "click 410", "选择文字X；"),
    ("test;", "click 373", "testX;"),
    ("选择文字；然后", "click 410", "选择文字X；然后"),
    ("选择文字；", "click 418", "选择文字；X"),
    ("；", "click 350", "X；"),
    ("test;", "click 375", "test;X"),
    ("选择文字；", "drag 347 {y} 410", "X；"),
    ("选择文字；", "drag 347 {y} 418", "X"),
    ("选择文字；", "drag 410 {y} 347", "X；"),
]
(library / note).write_text("<title>Caret</title>\n" + "".join(f"<p>{text}</p>\n" for text, _, _ in cases))
steps = ["resize 1200 850", "wait 2000", "move 1100 810", "shot before"]
for i, (_, action, _) in enumerate(cases):
    y = 232 + 35 * i
    steps.extend([f"{action.format(y=y)} {y}", "type X", "wait 150"])
script = work / "steps.txt"
script.write_text("\n".join(steps + ["key cmd-s", "wait 800"]))
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(library), str(work / "run")],
               check=True, timeout=60)
body = (work / "run/lib" / note).read_text()
saved = ET.fromstring(f"<doc>{body}</doc>")
assert [p.text for p in saved.findall("p")] == [expected for _, _, expected in cases], f"{work}\n{body}"
print("Caret clicks and drag endpoints passed")
