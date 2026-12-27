#!/usr/bin/env python3
"""Exercise version and packaging commands in a temporary checkout."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
import package_binary

ROOT = Path(__file__).resolve().parent.parent
FILES = ("VERSION", "Cargo.toml", "crates/core/Cargo.toml", "Cargo.lock")


class VersionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="otter version 中文 ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in (*FILES, "scripts/version.py"):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        self.version = (self.root / "VERSION").read_text().strip()

    def run_command(self, *args):
        return subprocess.run([sys.executable, str(self.root / "scripts/version.py"), *args],
                              cwd=self.root.parent, capture_output=True, text=True)

    def snapshot(self):
        return {name: (self.root / name).read_bytes() for name in FILES}

    def artifact(self, name):
        folder = self.root / "custom target" / "dist"
        folder.mkdir(parents=True, exist_ok=True)
        binary = folder / name
        binary.write_bytes(b"new build")
        default = self.root / "target" / "dist"
        default.mkdir(parents=True, exist_ok=True)
        (default / name).write_bytes(b"old build")
        if name.endswith(".exe"):
            binary.with_suffix(".pdb").write_bytes(b"new symbols")
            (default / "otter.pdb").write_bytes(b"old symbols")
        return json.dumps({"reason": "compiler-artifact", "manifest_path": str(self.root / "Cargo.toml"),
                           "target": {"name": "otter", "kind": ["bin"]}, "executable": str(binary)})

    def test_custom_cargo_output_and_matching_windows_symbols(self):
        stage = self.root / "stage"
        artifact = self.artifact("otter.exe")
        with patch.object(package_binary.subprocess, "run") as cargo:
            cargo.return_value.stdout = artifact + '\n{"reason":"build-finished","success":true}\n'
            self.assertEqual(package_binary.stage_binary(self.root.resolve(), stage, windows=True), self.version)
            self.assertIn("--message-format=json-render-diagnostics", cargo.call_args.args[0])
            self.assertEqual((stage / "otter.exe").read_bytes(), b"new build")
            self.assertEqual((stage / "otter.pdb").read_bytes(), b"new symbols")
            for output in ["", artifact + "\n" + artifact]:
                cargo.return_value.stdout = output
                with self.assertRaisesRegex(ValueError, "Expected one"):
                    package_binary.stage_binary(self.root.resolve(), stage, windows=True)
            cargo.return_value.stdout = artifact
            (self.root / "custom target/dist/otter.pdb").unlink()
            with self.assertRaises(FileNotFoundError):
                package_binary.stage_binary(self.root.resolve(), stage, windows=True)

    @unittest.skipUnless(shutil.which("zsh"), "requires zsh for the macOS packaging script")
    def test_macos_assembly_keeps_other_outputs_even_if_signing_cannot_start(self):
        scripts = self.root / "scripts"
        for name in ("package.sh", "package_binary.py"):
            shutil.copyfile(ROOT / "scripts" / name, scripts / name)
        for name in ("LICENSE", "THIRD_PARTY.md"):
            (self.root / name).write_text("fixture")
        (self.root / "assets/licenses").mkdir(parents=True)
        kept = [self.root / path for path in ("dist/linux/file", "dist/windows/file", "dist/test-assets/file", "dist/Otter-older.dmg")]
        for path in kept:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"keep")
        # Stop before any signing, mounting or notarization.
        for name in ("cargo", "macos-icon.sh", "codesign", "security", "spctl"):
            stub = scripts / name
            stub.write_text("#!/bin/sh\n" + ('cat "$ARTIFACT"\n' if name == "cargo" else "exit 17\n"))
            stub.chmod(0o755)
        artifact = self.root / "artifact.json"
        artifact.write_text(self.artifact("otter"))
        env = {**os.environ, "PATH": str(scripts) + os.pathsep + os.environ["PATH"],
               "CODESIGN_ID": "fixture", "ARTIFACT": str(artifact), "TMPDIR": str(self.root)}
        command = [shutil.which("zsh"), "-f", str(scripts / "package.sh")]
        mismatch = subprocess.run([*command, "not-the-workspace-version"], cwd=self.root, env=env, capture_output=True)
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertFalse((self.root / "dist/Otter.app").exists())
        result = subprocess.run([*command, self.version], cwd=self.root, env=env, capture_output=True)
        self.assertEqual(result.returncode, 17, result.stderr)
        self.assertEqual((self.root / "dist/Otter.app/Contents/MacOS/otter").read_bytes(), b"new build")
        for path in kept:
            self.assertEqual(path.read_bytes(), b"keep")

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True, text=True).stdout.strip()

    def init_repository(self):
        self.remote = self.root.parent / (self.root.name + "-remote.git")
        self.addCleanup(shutil.rmtree, self.remote, True)
        self.git("init", "--bare", "--template=", str(self.remote))
        self.git("init", "--template=", "-b", "main")
        for key, value in [("user.name", "Version test"), ("user.email", "version@example.invalid"),
                           ("commit.gpgSign", "false"), ("tag.gpgSign", "false"),
                           ("core.hooksPath", str(self.root / ".git/no-hooks"))]:
            self.git("config", key, value)
        self.git("add", ".")
        self.git("commit", "-m", "Release source")
        self.git("remote", "add", "origin", str(self.remote))
        self.git("push", "origin", "main")

    def test_get_and_invalid_arguments_are_read_only(self):
        before = self.snapshot()
        for args in [(), ("get",)]:
            result = self.run_command(*args)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, self.version + "\n")
        for args in [("bump",), ("get", "extra")]:
            self.assertNotEqual(self.run_command(*args).returncode, 0)
        self.assertEqual(self.snapshot(), before)

    def test_bumps_sync_only_the_workspace_versions(self):
        # Nonzero minor/patch components make resets observable for every bump.
        templates = {
            "VERSION": b"@VERSION@\n",
            "Cargo.toml": b'[package]\nname = "otter"\nversion = "@VERSION@"\n[dependencies]\nfoo = "2.10.0"\n',
            "crates/core/Cargo.toml": b'[package]\nname = "fdl_core"\nversion = "@VERSION@"\n',
            "Cargo.lock": b'# lockfile\nversion = 4\n\n[[package]]\nname = "fdl_core"\nversion = "@VERSION@"\n'
                          b'\n[[package]]\nname = "otter"\nversion = "@VERSION@"\n'
                          b'\n[[package]]\nname = "other"\nversion = "2.10.0"\n',
        }
        for name, contents in templates.items():
            (self.root / name).write_bytes(contents.replace(b"@VERSION@", b"2.9.7"))
        for command, expected in [("bump-minor", "2.10.0"), ("bump-patch", "2.10.1"), ("bump-major", "3.0.0")]:
            result = self.run_command(command)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, expected + "\n")
            for name, contents in self.snapshot().items():
                self.assertEqual(contents, templates[name].replace(b"@VERSION@", expected.encode()))
            self.assertEqual(self.run_command("get").stdout, expected + "\n")

    def test_invalid_or_inconsistent_versions_never_write(self):
        original = self.snapshot()
        for name, contents in [("VERSION", b"01.2.3\n"), ("VERSION", b"1.2.3-beta\n"),
                               ("crates/core/Cargo.toml", b'[package]\nversion = "99.0.0"\n'),
                               ("Cargo.lock", b"# missing workspace packages\n")]:
            for path, data in original.items():
                (self.root / path).write_bytes(data)
            (self.root / name).write_bytes(contents)
            before = self.snapshot()
            result = self.run_command("bump-patch")
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("version:", result.stderr)
            self.assertEqual(self.snapshot(), before)

    def test_release_pushes_current_version_and_can_be_retried(self):
        self.init_repository()
        before = self.snapshot()
        tag = "v" + self.version
        for attempt in range(3):
            if attempt == 2:
                self.git("tag", "-d", tag)
            result = self.run_command("release")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, tag + "\n")
            self.assertEqual(self.git("rev-parse", tag + "^{commit}"), self.git("rev-parse", "HEAD"))
            remote = self.git("ls-remote", "origin", f"refs/tags/{tag}^{{}}")
            self.assertEqual(remote.split()[0], self.git("rev-parse", "HEAD"))
            self.assertEqual(self.snapshot(), before)
            self.assertEqual(self.git("status", "--porcelain"), "")

    def test_release_rejects_dirty_wrong_branch_and_unpushed_commits(self):
        self.init_repository()
        for name in ("VERSION", "untracked.txt"):
            path = self.root / name
            original = path.read_bytes() if path.exists() else None
            path.write_text(self.version + "\n\n" if original is not None else "untracked")
            result = self.run_command("release")
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("clean checkout", result.stderr)
            if original is None:
                path.unlink()
            else:
                path.write_bytes(original)
        self.git("checkout", "-b", "feature")
        self.assertIn("main branch", self.run_command("release").stderr)
        self.git("checkout", "main")
        self.git("commit", "--allow-empty", "-m", "Unpushed source")
        self.assertIn("origin/main", self.run_command("release").stderr)
        self.assertEqual(self.git("tag", "--list"), "")
        self.assertEqual(self.git("ls-remote", "origin", "refs/tags/*"), "")

    def test_release_never_moves_conflicting_local_or_remote_tags(self):
        self.init_repository()
        tag = "v" + self.version
        old = self.git("rev-parse", "HEAD")
        self.git("tag", tag)
        self.git("commit", "--allow-empty", "-m", "New source")
        self.git("push", "origin", "main")
        result = self.run_command("release")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Existing local tag", result.stderr)
        self.assertEqual(self.git("rev-parse", tag), old)
        self.git("push", "origin", f"refs/tags/{tag}")
        self.git("tag", "-d", tag)
        result = self.run_command("release")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Existing remote tag", result.stderr)
        self.assertEqual(self.git("tag", "--list"), "")
        self.assertEqual(self.git("ls-remote", "origin", f"refs/tags/{tag}").split()[0], old)

    def test_release_reuses_matching_local_tag(self):
        self.init_repository()
        tag = "v" + self.version
        self.git("tag", tag)
        result = self.run_command("release")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git("cat-file", "-t", tag), "commit")
        self.assertEqual(self.git("ls-remote", "origin", f"refs/tags/{tag}").split()[0], self.git("rev-parse", "HEAD"))

    def test_failed_push_can_retry_without_recreating_tag(self):
        self.init_repository()
        hook = self.remote / "hooks/pre-receive"
        hook.parent.mkdir()
        hook.write_text("#!/bin/sh\nexit 1\n")
        hook.chmod(0o755)
        # The receiving repository must run its own hook, regardless of global config.
        self.git("--git-dir", str(self.remote), "config", "core.hooksPath", str(hook.parent))
        tag = "v" + self.version
        result = self.run_command("release")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("version:", result.stderr)
        original = self.git("rev-parse", tag)
        self.assertEqual(self.git("ls-remote", "origin", f"refs/tags/{tag}"), "")
        hook.unlink()
        result = self.run_command("release")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git("rev-parse", tag), original)
        self.assertEqual(self.git("ls-remote", "origin", f"refs/tags/{tag}").split()[0], original)


if __name__ == "__main__":
    unittest.main()
