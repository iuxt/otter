#!/usr/bin/env python3
"""Test identity selection without a keychain, and signatures on temporary macOS bundles."""
import os
from pathlib import Path
import plistlib
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SIGNER = Path(__file__).resolve().parent / "sign-local-macos.py"
signer = runpy.run_path(str(SIGNER))
signing_identity = signer["signing_identity"]


class IdentityTests(unittest.TestCase):
    def test_release_requires_an_identity_in_the_isolated_search_list(self):
        with patch.dict(os.environ, MACOS_RELEASE_SIGNING="1", MACOS_SIGN_IDENTITY=""), \
             patch("subprocess.check_output", return_value="") as find:
            with self.assertRaisesRegex(RuntimeError, "release keychain"):
                signing_identity()
            find.assert_called_once_with(["security", "find-identity", "-v", "-p", "codesigning"], text=True)
            os.environ["MACOS_SIGN_IDENTITY"] = "-"
            with self.assertRaisesRegex(RuntimeError, "Ad hoc"):
                signing_identity()

    def test_release_signs_sparkle_and_app_by_fingerprint(self):
        identity = "A" * 40
        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, MACOS_RELEASE_SIGNING="1"), \
             patch("subprocess.run") as run, patch("subprocess.check_output", return_value="designated => certificate leaf"):
            app = Path(root) / "Otter.app"
            (app / "Contents/Frameworks/Sparkle.framework").mkdir(parents=True)
            signer["sign"](app, identity)
            commands = [call.args[0] for call in run.call_args_list if "--sign" in call.args[0]]
            self.assertEqual([cmd[-1].name for cmd in commands], [
                "Downloader.xpc", "Installer.xpc", "Autoupdate", "Updater.app", "Sparkle.framework", "Otter.app"])
            for cmd in commands:
                self.assertEqual(cmd[cmd.index("--sign") + 1], identity)
                self.assertNotIn("--keychain", cmd)

    def select(self, names, requested=""):
        listing = "\n".join(f'  {i}) {i:040X} "{name}"' for i, name in enumerate(names, 1))
        with patch.dict(os.environ, MACOS_SIGN_IDENTITY=requested, MACOS_RELEASE_SIGNING=""), \
             patch("subprocess.check_output", return_value=listing) as find:
            result = signing_identity()
            if requested == "-":
                find.assert_not_called()
            else:
                find.assert_called_once_with(["security", "find-identity", "-v", "-p", "codesigning"], text=True)
            return result

    def test_requires_one_development_identity(self):
        names = ["Developer ID Application: Test", "Apple Development: One"]
        self.assertEqual(self.select(names), f"{2:040X}")
        for candidates in ([], names[:1], names + ["Apple Development: Two"]):
            with self.assertRaisesRegex(RuntimeError, "MACOS_SIGN_IDENTITY"):
                self.select(candidates)

    def test_explicit_selection(self):
        names = ["Apple Development: One", "Apple Development: Two"]
        self.assertEqual(self.select(names, names[1]), f"{2:040X}")
        self.assertEqual(self.select(names, f"{1:040X}"), f"{1:040X}")
        with self.assertRaisesRegex(RuntimeError, "MACOS_SIGN_IDENTITY"):
            self.select(names[:1], "unknown")
        with self.assertRaisesRegex(RuntimeError, "MACOS_SIGN_IDENTITY"):
            self.select([names[0]] * 2, names[0])
        self.assertEqual(self.select([], "-"), "-")


@unittest.skipUnless(sys.platform == "darwin", "macOS code signing")
class LocalSigningTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="otter signing 中文 ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def bundle(self, name, value):
        app = self.root / f"{name}.app"
        binary = app / "Contents/MacOS/otter"
        binary.parent.mkdir(parents=True)
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": "com.iuxt.otter.signing-test", "CFBundleExecutable": "otter",
            "CFBundlePackageType": "APPL", "CFBundleVersion": str(value),
        }))
        source = self.root / f"{name}.c"
        source.write_text(f"int main(void) {{ return {value}; }}\n")
        subprocess.run(["cc", str(source), "-o", str(binary)], check=True, capture_output=True)
        return app

    def sign(self, app, identity):
        result = subprocess.run([sys.executable, str(SIGNER), str(app)], capture_output=True, text=True,
                                env={**os.environ, "MACOS_SIGN_IDENTITY": identity, "MACOS_RELEASE_SIGNING": ""})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Identifier=com.iuxt.otter.signing-test", result.stderr)
        return next(line.split("designated => ", 1)[1] for line in result.stdout.splitlines()
                    if "designated => " in line)

    def test_explicit_ad_hoc(self):
        self.assertIn("cdhash", self.sign(self.bundle("test", 0), "-"))

    @unittest.skipUnless(os.environ.get("MACOS_SIGN_IDENTITY", "") not in ("", "-"),
                         "Set MACOS_SIGN_IDENTITY to test with a development key")
    def test_changed_builds_keep_identity(self):
        first, second = self.bundle("first", 0), self.bundle("second", 1)
        requirement = self.sign(first, os.environ["MACOS_SIGN_IDENTITY"])
        self.assertNotIn("cdhash", requirement)
        self.assertIn("certificate", requirement)
        self.assertEqual(self.sign(second, os.environ["MACOS_SIGN_IDENTITY"]), requirement)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", "-R", "=" + requirement,
                        str(second)], check=True, capture_output=True)
        self.sign(second, "-")
        result = subprocess.run(["codesign", "--verify", "--strict", "-R", "=" + requirement,
                                 str(second)], capture_output=True)
        self.assertNotEqual(result.returncode, 0, "An ad-hoc build must not inherit permissions")


if __name__ == "__main__":
    unittest.main()
