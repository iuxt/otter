"""Measure native drawing input and frame times in generated temporary libraries."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

REPO = Path(__file__).resolve().parents[2]
HARNESS = REPO / "tools/harness"
NOTE = "33333333-3333-4333-8333-333333333333"
DRAWING = Path(f"Drawings/{NOTE}/bench.excalidraw")


def element(kind, name, x, y, width, height, **fields):
    return dict(type=kind, id=name, x=x, y=y, width=width, height=height,
                strokeColor="#1e1e1e", backgroundColor="#e7f5ff", fillStyle="solid",
                strokeWidth=2, strokeStyle="solid", roughness=1, opacity=100, angle=0,
                seed=17, version=1, versionNonce=0, isDeleted=False, groupIds=[],
                locked=False, index=None, updated=0, **fields)


def library(root, count):
    for path in (".otter", "Notes", DRAWING.parent):
        (root / path).mkdir(parents=True)
    (root / ".otter/preferences.json").write_text(json.dumps(
        dict(theme="craft", appearance="light", english=True, quick_hotkey=False)))
    (root / "metadata.json").write_text(json.dumps(dict(version=6, trash=[], notes=[
        dict(id=NOTE, title="Drawing benchmark", filename=f"{NOTE}.xml", parentId=None, options=dict(opened=1))])))
    (root / f"Notes/{NOTE}.xml").write_text(
        f'<title>Drawing benchmark</title>\n<p>Generated drawing</p>\n'
        f'<drawing path="{DRAWING}" width="1200" height="600"/>\n')
    # Keep the bound pair at the center of each board and the background in symmetric pairs.
    columns = 18 if count == 1_000 else 50
    locations = ((x, y) for y in range((count // 2) // columns + 2) for x in range(-columns, columns + 1)
                 if (y > 0 or x > 0) and (abs(x) > 3 or y > 2))
    contents = []
    for row in range((count - 4) // 2):
        x, y = next(locations)
        for sign in (1, -1):
            contents.append(element("rectangle", f"tile-{row}-{sign}", sign * x * 62 - 22,
                                    sign * y * 50 - 16, 44, 32, roundness=dict(type=3)))
    contents.extend([
        element("rectangle", "target", -45, -35, 90, 70,
                boundElements=[dict(id="arrow", type="arrow"), dict(id="label", type="text")]),
        element("text", "label", -25, -10, 50, 20, text="Start", originalText="Start",
                fontSize=16, fontFamily=5, lineHeight=1.25, textAlign="center",
                verticalAlign="middle", containerId="target", autoResize=True),
        element("rectangle", "destination", 105, -35, 90, 70, boundElements=[dict(id="arrow", type="arrow")]),
        element("arrow", "arrow", 45, 0, 60, 0, points=[[0, 0], [60, 0]],
                startBinding=dict(elementId="target", fixedPoint=[1, 0.5], mode="inside"),
                endBinding=dict(elementId="destination", fixedPoint=[0, 0.5], mode="inside"),
                endArrowhead="arrow", elbowed=False),
    ])
    (root / DRAWING).write_text(json.dumps(dict(type="excalidraw", version=2, elements=contents, files={})))


def script(count):
    # The dense 10k overview exceeds the macOS GPUI renderer's instance buffer.
    pan_setup = "magnify 600 499 3\nwait 150" if count == 10_000 else ""
    preview = "\n".join(f"bench 1 pointer dragto {624 + i % 9} {515 + i % 7}" for i in range(50))
    return f"""resize 1200 950
wait 1200
move 1150 900
dclick 650 290
wait 1500
{pan_setup}
shot pan-start
bench 50 wheel 600 499 1
shot panned
key shift-1
wait 100
magnify 600 499 3
bench 50 magnify 600 499 1.008
shot zoomed
key shift-1
wait 100
magnify 600 499 4
wait 100
pointer down 600 499
{preview}
shot dragging
pointer up 628 520
shot dropped
bench 50 key right
shot nudged
key cmd-s
wait 1000
"""


def report(run):
    log = (run / "log").read_text()
    assert "panicked" not in log, log
    for shot in ("pan-start", "panned", "zoomed", "dragging", "dropped", "nudged"):
        assert (run / f"{shot}.png").is_file(), shot
    for first, second in (("pan-start", "panned"), ("panned", "zoomed"), ("dropped", "nudged")):
        assert (run / f"{first}.png").read_bytes() != (run / f"{second}.png").read_bytes(), (first, second)
    scene = json.loads((run / "lib" / DRAWING).read_text())
    saved = {e["id"]: e for e in scene["elements"]}
    assert saved["target"]["x"] > 0 and saved["target"]["y"] > -34, saved["target"]
    assert saved["arrow"]["startBinding"]["elementId"] == "target" and saved["arrow"]["y"] != 0, saved["arrow"]
    previews = []
    for line in log.splitlines():
        if line.startswith('bench "pointer dragto '):
            previews.append(tuple(map(float, re.findall(r"\bp95 ([\d.]+)", line)[:2])))
        elif line.startswith("bench "):
            print(line)
    assert len(previews) == 50
    p95 = round((len(previews) - 1) * 0.95)
    step, frame = (sorted(series)[p95] for series in zip(*previews))
    print(f"Drag preview x50: step p95 {step:.2f} ms, frame p95 {frame:.2f} ms", flush=True)
    for element in scene["elements"]:
        element.pop("updated", None)
        element.pop("versionNonce", None)
    return scene


def main():
    work = Path(tempfile.mkdtemp(prefix="otter-board-bench-"))
    binary = Path(os.environ.get("FDL_BIN", REPO / "target/release/otter")).resolve()
    baseline = os.environ.get("BOARD_BASELINE")
    for count in (1_000, 10_000):
        case = work / str(count)
        case.mkdir()
        source = case / "source"
        library(source, count)
        replay = case / "bench.txt"
        replay.write_text(script(count))
        print(f"{count:,} elements in {case}", flush=True)
        if baseline:
            subprocess.run([sys.executable, HARNESS / "compare.py", replay, baseline, binary, case, source],
                           check=True, timeout=180)
            print("Baseline", flush=True)
            before = report(case / "a")
            print("Current", flush=True)
            after = report(case / "b")
            assert before == after, "Saved scenes differ"
        else:
            target = case / "run"
            subprocess.run([sys.executable, HARNESS / "run.py", replay, source, target], check=True, timeout=90,
                           env=dict(os.environ, FDL_NOBLINK="1"))
            report(target)


if __name__ == "__main__":
    main()
