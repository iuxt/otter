#!/usr/bin/env python3
"""Exercise the real installer template and, on macOS, both disk image paths."""
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
import dmg


class LayoutTests(unittest.TestCase):
    def test_background(self):
        svg = ET.parse(dmg.RESOURCES / "dmg.svg").getroot()
        self.assertEqual(svg.get("viewBox"), "0 0 660 400")
        self.assertEqual([child.get("fill") for child in svg], ["#F1F1F5", "#4E5969"])

    def test_plist_growth_preserves_following_records_and_page_size(self):
        template = dmg.TEMPLATE.read_bytes()
        for size in (230, 255, 256, 350):
            alias = b"x" * size
            data = dmg.layout(alias)
            self.assertEqual(len(data), len(template))
            self.assertEqual(dmg.read_layout(data)[0]["backgroundImageAlias"], alias)
        with self.assertRaises(ValueError):
            dmg.layout(b"x" * 4096)

    def test_corruption_is_rejected(self):
        store = dmg.TEMPLATE.read_bytes()
        for old, new in [(b"Bud1", b"Bud2"), (b"DSDB", b"DSDC"), (b"660, 400", b"640, 400"),
                         (b"icnv", b"clmv"), (b"none", b"name"), (struct.pack(">d", 128), struct.pack(">d", 64)),
                         (struct.pack(">II", 165, 180), struct.pack(">II", 164, 180))]:
            with self.subTest(field=old), self.assertRaises(ValueError):
                dmg.read_layout(store.replace(old, new, 1))

    def test_notarization_must_be_accepted_before_stapling(self):
        image = Path("Otter.dmg")
        with patch.dict(os.environ, NOTARY_PROFILE="otter", NOTARY_KEYCHAIN="test.keychain"), \
                patch.object(subprocess, "run") as run, patch.object(subprocess, "check_output") as submit:
            submit.return_value = b'{"status":"Invalid"}'
            with self.assertRaisesRegex(ValueError, "notarization failed"):
                dmg.sign(image, "Developer ID Application: Test")
            self.assertEqual(run.call_count, 1)
            self.assertEqual(submit.call_args.args[0][0:8], ["xcrun", "notarytool", "submit", image,
                                                          "--keychain-profile", "otter", "--keychain", "test.keychain"])
            run.reset_mock()
            submit.return_value = b'{"status":"Accepted"}'
            dmg.sign(image, "Developer ID Application: Test")
            self.assertEqual([call.args[0][:3] for call in run.call_args_list], [
                ["codesign", "--force", "--timestamp"], ["xcrun", "stapler", "staple"],
                ["xcrun", "stapler", "validate"], ["codesign", "--verify", "--strict"],
            ])


@unittest.skipUnless(sys.platform == "darwin", "Requires macOS disk images")
class ImageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="otter dmg 中文 ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.app = self.root / "Otter.app"
        binary = self.app / "Contents/MacOS/otter"
        binary.parent.mkdir(parents=True)
        subprocess.run(["cc", "-x", "c", "-", "-o", binary], input=b"int main(void) { return 0; }", check=True)

    def bundle(self, version):
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": "com.iuxt.otter.dmg-test", "CFBundleExecutable": "otter",
            "CFBundlePackageType": "APPL", "CFBundleVersion": version, "CFBundleShortVersionString": version,
        }))
        subprocess.run(["codesign", "--force", "--sign", "-", self.app], check=True)
        return self.root / f"Otter-{version}.dmg"

    def test_version_change_and_hdiutil_fallback(self):
        for version, path in (("9.9.9", os.environ["PATH"]), ("10.0.0", "/usr/bin:/bin:/usr/sbin:/sbin")):
            with self.subTest(version=version), patch.dict(os.environ, PATH=path):
                image = self.bundle(version)
                dmg.build(self.app, image, version, "-")
                subprocess.run(["shasum", "-a", "256", "-c", image.name + ".sha256"], cwd=self.root, check=True)
                volume = f"Otter {version}"
                with dmg.mounted(image, volume, readonly=True) as root:
                    data = (root / ".DS_Store").read_bytes()
                    alias = dmg.read_layout(data)[0]["backgroundImageAlias"]
                    self.assertEqual(struct.unpack_from(">HH", alias, 4), (len(alias), 2))
                    self.assertEqual(struct.unpack_from(">28p", alias, 10)[0], volume.encode())
                    self.assertIn(volume.encode("utf-16be"), alias)
                    self.assertIn(b"/.background/install.svg", alias)
                    self.assertIn(f"/Volumes/{volume}".encode(), alias)
                    self.assertNotIn(str(root).encode(), data)
                    self.assertNotIn(str(self.root).encode(), data)

    def test_wrong_alias_does_not_publish_a_package(self):
        image = self.bundle("12.34.567")
        wrong = dmg.layout(b"stale alias")
        with patch.object(dmg, "layout", return_value=wrong), self.assertRaisesRegex(ValueError, "background alias"):
            dmg.build(self.app, image, "12.34.567", "-")
        self.assertFalse(image.exists())
        self.assertFalse(image.with_suffix(".dmg.sha256").exists())


if __name__ == "__main__":
    unittest.main()
