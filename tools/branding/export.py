#!/usr/bin/env python3
"""Export the Icon Composer layers for other platforms. Requires CairoSVG and Pillow."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

import cairosvg
from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BRAND = ROOT / "assets/branding"
ICON = HERE / "AppIcon.icon"
NS = "http://www.w3.org/2000/svg"
ET.register_namespace("", NS)


def compose():
    # Icon Composer stores the front layer first. Reuse the same geometry,
    # adding the margins and mask that macOS supplies at display time.
    spec = json.loads((ICON / "icon.json").read_text())
    rgb = spec["fill-specializations"][0]["value"]["solid"].split(":")[1].split(",")[:3]
    paper = "#" + "".join(f"{round(float(x) * 255):02X}" for x in rgb)
    svg = ET.fromstring(f'''<svg xmlns="{NS}" width="1024" height="1024" viewBox="0 0 1024 1024">
      <title>Otter</title>
      <desc>A sea otter with small round ears, a dark nose and two large cream cheeks.</desc>
      <defs>
        <clipPath id="tile"><rect width="1024" height="1024" rx="222"/></clipPath>
      </defs>
      <g transform="translate(100 100) scale(0.8046875)" clip-path="url(#tile)">
        <rect width="1024" height="1024" fill="{paper}"/>
      </g>
    </svg>''')
    portrait = svg.find(f"{{{NS}}}g")
    for group in reversed(spec["groups"]):
        for layer in reversed(group["layers"]):
            path = ICON / "Assets" / layer["image-name"]
            source = ET.parse(path).getroot()
            assert source.get("viewBox") == "0 0 1024 1024", path
            ET.SubElement(portrait, f"{{{NS}}}g", id=path.stem).extend(source)
    ET.indent(svg)
    return "<!-- 本项目绘制；由 tools/branding/export.py 生成 -->\n" + ET.tostring(svg, encoding="unicode") + "\n"


def main():
    svg = compose()
    (HERE / "app-icon.svg").write_text(svg, encoding="utf-8")
    cairosvg.svg2png(bytestring=svg.encode(), write_to=str(BRAND / "app-icon.png"), output_width=1024, output_height=1024)
    with Image.open(BRAND / "app-icon.png") as icon:
        icon.save(BRAND / "app-icon.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
    # Inno Setup uses a separate 64 px bitmap for the wizard header.
    with tempfile.TemporaryDirectory() as tmp:
        header = Path(tmp) / "icon.png"
        cairosvg.svg2png(bytestring=svg.encode(), write_to=str(header), output_width=64, output_height=64)
        subprocess.run(["sips", "-s", "format", "bmp", header,
                        "--out", ROOT / "scripts/packaging/windows/wizard-logo.bmp"], check=True)
    subprocess.run([sys.executable, HERE / "dev_icon.py"], check=True)


if __name__ == "__main__":
    main()
