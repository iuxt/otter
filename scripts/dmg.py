#!/usr/bin/env python3
"""Build and verify the Finder installer for an already signed Otter.app."""
import argparse
from contextlib import contextmanager
from io import BytesIO
import json
import os
from pathlib import Path
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

RESOURCES = Path(__file__).resolve().parent.parent / "Resources"
BACKGROUND = Path(".background/install.svg")
TEMPLATE = RESOURCES / "dmg.DS_Store"
PAGE_SIZE = 4096


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_layout(data):
    """Read the six records in our single-leaf Bud1 template, in Finder sort order."""
    # Block addresses exclude the first four bytes. Their low five bits encode log2(size).
    magic, directory, size, copy = struct.unpack_from(">8sIII", data)
    require(magic == b"\0\0\0\1Bud1" and directory == copy and size == 2048, "Bad Bud1 header")
    count, _, allocator, tree, leaf = struct.unpack_from(">5I", data, directory + 4)
    require(count == 3 and allocator == directory + 11 and tree & 31 == 5, "Bad block directory")
    toc = directory + 4 + 8 + 256 * 4
    require(data[toc:toc+13] == struct.pack(">I5sI", 1, b"\4DSDB", 1), "Bad DSDB index")
    root = struct.unpack_from(">5I", data, 4 + (tree & ~31))
    require(root == (2, 0, 6, 1, PAGE_SIZE), "Expected one Finder page with six records")
    start = 4 + (leaf & ~31)
    # The allocator reserved an 8 KiB block for the 4 KiB B-tree page.
    require((1 << (leaf & 31)) == len(data) - start == 2 * PAGE_SIZE, "Bad Finder page size")
    stream = BytesIO(data)
    stream.seek(start)
    require(stream.read(8) == struct.pack(">II", 0, 6), "Bad Finder leaf")

    def record(name, code, kind=b"blob"):
        key = struct.pack(">I", len(name)) + name.encode("utf-16be") + code + kind
        require(stream.read(len(key)) == key, f"Invalid Finder record {name} {code!r}")
        if kind != b"blob":
            return stream.read(4)
        length, = struct.unpack(">I", stream.read(4))
        return stream.read(length)

    window = plistlib.loads(record(".", b"bwsp"))
    require(window["WindowBounds"] == "{{180, 160}, {660, 400}}", "Wrong window bounds")
    for key in ("ShowToolbar", "ShowSidebar", "ContainerShowSidebar", "ShowStatusBar", "ShowPathbar", "ShowTabView"):
        require(window[key] is False, f"Expected {key} to be off")
    require(record(".", b"icvl", b"type") == b"icnv", "Expected icon view")
    blob = record(".", b"icvp")
    end = stream.tell()
    options = plistlib.loads(blob)
    for key, value in dict(iconSize=128, textSize=16, labelOnBottom=True, arrangeBy="none", backgroundType=2,
                           scrollPositionX=0, scrollPositionY=0, showItemInfo=False).items():
        require(options[key] == value, f"Wrong Finder option {key}")
    require(record(".", b"vSrn", b"long") == struct.pack(">I", 1), "Bad Finder version")
    for name, x in (("Applications", 495), ("Otter.app", 165)):
        require(record(name, b"Iloc") == struct.pack(">4I", x, 180, 0xffffffff, 0xffff0000), f"Bad position for {name}")
    used = stream.tell()
    require(used <= start + PAGE_SIZE and not any(stream.read()), "Invalid Finder page padding")
    return options, end - len(blob) - 4, end, used


def layout(alias):
    data = TEMPLATE.read_bytes()
    options, begin, end, used = read_layout(data)
    options["backgroundImageAlias"] = alias
    blob = plistlib.dumps(options, fmt=plistlib.FMT_BINARY)
    # Replace the length-prefixed plist, moving all subsequent records within the same page.
    page = data[:begin] + struct.pack(">I", len(blob)) + blob + data[end:used]
    require(len(page) <= len(data) - PAGE_SIZE, "Finder layout exceeds one page")
    return page.ljust(len(data), b"\0")


def background_alias(root, volume):
    """Minimal Alias v2 on HFS+. Only encode the logical volume and its internal path."""
    file = root / BACKGROUND
    target = file.stat()
    # Alias dates are seconds since 1904. HFS+ stores whole seconds.
    created = int(root.stat().st_birthtime) + 2082844800
    saved = int(target.st_birthtime) + 2082844800

    def tag(key, value):
        return struct.pack(">hH", key, len(value)) + value + b"\0" * (len(value) % 2)

    def unicode_name(name):
        value = name.encode("utf-16be")
        return struct.pack(">H", len(value) // 2) + value

    fields = (tag(16, struct.pack(">Q", created << 16)) + tag(17, struct.pack(">Q", saved << 16)) +
              tag(14, unicode_name(file.name)) + tag(15, unicode_name(volume)) +
              tag(18, f"/{BACKGROUND}".encode()) + tag(19, f"/Volumes/{volume}".encode()) + tag(-1, b""))
    # Match FSNewAliasMinimal on an ejectable HFS+ volume, omitting the host disk image alias.
    header = struct.Struct(">4xHHH28pI2sHI64pII8xhhI12x")
    return header.pack(header.size + len(fields), 2, 0, volume.encode(), created, b"H+", 5,
                       file.parent.stat().st_ino, file.name.encode(), target.st_ino, saved, -1, -1, 0x4d02) + fields


@contextmanager
def mounted(image, volume, readonly):
    mode = "-readonly" if readonly else "-readwrite"
    info = subprocess.check_output(["hdiutil", "attach", "-plist", "-noautoopen", "-nobrowse", mode,
                                    "-mountrandom", "/Volumes", image])
    entities = plistlib.loads(info)["system-entities"]
    device = entities[0]["dev-entry"]
    try:
        root, = [Path(e["mount-point"]) for e in entities if "mount-point" in e]
        disk = plistlib.loads(subprocess.check_output(["diskutil", "info", "-plist", root]))
        require(disk["VolumeName"] == volume and disk["FilesystemType"] == "hfs", "Unexpected DMG volume")
        require(disk["WritableVolume"] is (not readonly), "Wrong DMG mount mode")
        yield root
    finally:
        for delay in (1, 2, 4):
            if subprocess.run(["hdiutil", "detach", "-quiet", device]).returncode == 0:
                break
            time.sleep(delay)
        else:
            subprocess.run(["hdiutil", "detach", "-force", device], check=True)


def verify(root, volume, version):
    app = root / "Otter.app"
    link = root / "Applications"
    require(link.is_symlink() and os.readlink(link) == "/Applications", "Wrong Applications link")
    require({p.name for p in root.iterdir() if not p.name.startswith(".")} == {"Otter.app", "Applications"},
            "Unexpected installer contents")
    binary = app / "Contents/MacOS/otter"
    require(not app.is_symlink() and binary.is_file() and os.access(binary, os.X_OK), "Missing app")
    plist = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(plist["CFBundleShortVersionString"] == plist["CFBundleVersion"] == version, "Wrong app version")
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    for name in (".background", BACKGROUND, ".DS_Store"):
        require(not (root / name).is_symlink(), f"Unexpected symlink {name}")
    background = (root / BACKGROUND).read_bytes()
    require(background == (RESOURCES / "dmg.svg").read_bytes(), "Wrong background")
    svg = ET.fromstring(background)
    require(svg.tag == "{http://www.w3.org/2000/svg}svg" and svg.get("viewBox") == "0 0 660 400",
            "Invalid installer SVG")
    data = (root / ".DS_Store").read_bytes()
    options, *_ = read_layout(data)
    alias = options["backgroundImageAlias"]
    require(alias == background_alias(root, volume), "Wrong background alias")
    require(data == layout(alias), "Unexpected changes to Finder template")
    # Ask macOS itself to resolve the stored alias on a different, random mount point.
    check = """
import Foundation
let data = FileHandle.standardInput.readDataToEndOfFile()
guard let bookmark = CFURLCreateBookmarkDataFromAliasRecord(nil, data as CFData) else { exit(1) }
var stale = false
let url = try URL(resolvingBookmarkData: bookmark.takeRetainedValue() as Data,
                  options: [.withoutUI, .withoutMounting], relativeTo: nil, bookmarkDataIsStale: &stale)
guard url.path == CommandLine.arguments.last else { exit(1) }
"""
    subprocess.run(["swift", "-suppress-warnings", "-e", check, root / BACKGROUND], input=alias, check=True)


def sign(image, identity):
    subprocess.run(["codesign", "--force", "--timestamp", "--sign", identity, image], check=True)
    args = ["--keychain-profile", os.environ["NOTARY_PROFILE"]]
    if os.environ.get("NOTARY_KEYCHAIN"):
        args += ["--keychain", os.environ["NOTARY_KEYCHAIN"]]
    result = subprocess.check_output(["xcrun", "notarytool", "submit", image, *args, "--wait", "--output-format", "json"])
    require(json.loads(result)["status"] == "Accepted", f"DMG notarization failed: {result.decode()}")
    for command in ("staple", "validate"):
        subprocess.run(["xcrun", "stapler", command, image], check=True)
    subprocess.run(["codesign", "--verify", "--strict", image], check=True)


def homebrew_create_dmg():
    # npm has an unrelated tool with the same name.
    if shutil.which("brew"):
        prefix = subprocess.run(["brew", "--prefix", "create-dmg"], capture_output=True, text=True)
        tool = Path(prefix.stdout.strip()) / "bin/create-dmg"
        if prefix.returncode == 0 and os.access(tool, os.X_OK):
            help_text = subprocess.check_output([tool, "--help"])
            if b"--skip-jenkins" in help_text and b"--skip-finalize" in help_text:
                return tool
    return None


def build(app, output, version, identity):
    volume = f"Otter {version}"
    with tempfile.TemporaryDirectory(prefix=".otter-dmg-", dir=output.parent) as tmp:
        source = Path(tmp) / "source"
        source.mkdir()
        subprocess.run(["ditto", app, source / "Otter.app"], check=True)
        (source / "Applications").symlink_to("/Applications")
        (source / BACKGROUND).parent.mkdir()
        shutil.copyfile(RESOURCES / "dmg.svg", source / BACKGROUND)
        writable = Path(tmp) / "writable.dmg"
        # create-dmg removes .DS_Store from its source. Both paths install it on the writable image.
        tool = homebrew_create_dmg()
        print(f"Creating {volume} with {tool or 'hdiutil'}", flush=True)
        if tool:
            subprocess.run([tool, "--skip-jenkins", "--skip-finalize", "--volname", volume,
                            "--filesystem", "HFS+", writable, source], check=True, stdout=subprocess.DEVNULL)
        else:
            subprocess.run(["hdiutil", "create", "-quiet", "-volname", volume, "-fs", "HFS+",
                            "-format", "UDRW", "-srcfolder", source, writable], check=True)
        with mounted(writable, volume, readonly=False) as root:
            (root / ".DS_Store").write_bytes(layout(background_alias(root, volume)))
        image = Path(tmp) / output.name
        subprocess.run(["hdiutil", "convert", "-quiet", writable, "-format", "UDZO",
                        "-imagekey", "zlib-level=9", "-o", image], check=True)
        if identity not in ("-", "local"):
            sign(image, identity)
        with mounted(image, volume, readonly=True) as root:
            verify(root, volume, version)
        checksum = image.with_suffix(".dmg.sha256")
        checksum.write_bytes(subprocess.check_output(["shasum", "-a", "256", image.name], cwd=tmp))
        image.replace(output)
        checksum.replace(output.with_suffix(".dmg.sha256"))
    print(f"Verified DMG: {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    try:
        build(args.app, args.output, args.version, os.environ["SIGNING_IDENTITY"])
    except (OSError, ValueError, KeyError, struct.error, ET.ParseError, subprocess.CalledProcessError) as error:
        sys.exit(f"DMG build stopped: {error}")
