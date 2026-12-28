#!/usr/bin/env python3
"""Release safety checks; all packages and uploads are isolated test fixtures."""
import hashlib
import importlib.util
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
SPEC = importlib.util.spec_from_file_location("publish", Path(__file__).with_name("publish-github-release.py"))
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)
CHANGELOG = "## 更新日志 / Changelog\n\n- 改进编辑器"


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="otter release 中文 ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.version = release.version()
        self.packages = []
        for platform, pattern in release.PLATFORMS.items():
            path = self.root / pattern.format(version=self.version)
            path.write_bytes(platform.encode())
            self.packages.append(path)

    def dmgs(self):
        images = [path.with_suffix(".dmg") for path in self.packages if path.suffix == ".zip"]
        for image in images:
            image.write_bytes(image.name.encode())
        return images

    def test_public_repository_matches_release_target(self):
        slug = re.escape(release.REPO.split("/")[1])
        paths = [*release.ROOT.glob("README*.md"), *(release.ROOT / name for name in (
            ".github/workflows/release.yml",
            "scripts/packaging/windows/otter.iss", "src/editor/drawing_scene.rs",
            "services/stats/wrangler.jsonc",
        ))]
        for path in paths:
            with self.subTest(path=path):
                repos = re.findall(rf"[\w.-]+/{slug}(?=[/?'\"#)\s]|$)", path.read_text(encoding="utf-8"))
                self.assertEqual(set(repos), {release.REPO})

    def test_package_identity(self):
        def read(path):
            return (release.ROOT / path).read_text(encoding="utf-8")
        for manifest in ("Cargo.toml", "crates/core/Cargo.toml"):
            self.assertIn('authors = ["iuxt"]', read(manifest))
        self.assertIn('name = "otter"', read("Cargo.toml"))
        identifier = "com.iuxt.otter"
        self.assertIn(f'APP_ID: &str = "{identifier}"', read("src/main.rs"))
        self.assertIn(f"<key>CFBundleIdentifier</key><string>{identifier}</string>", read("scripts/release.sh"))
        desktop = read(f"scripts/packaging/linux/{identifier}.desktop").splitlines()
        for line in ("Name=Otter", "Exec=otter", f"Icon={identifier}", f"StartupWMClass={identifier}"):
            self.assertIn(line, desktop)
        installer = read("scripts/packaging/windows/otter.iss").splitlines()
        for line in ("AppName=Otter", "AppPublisher=iuxt", r"DefaultDirName={localappdata}\Programs\Otter"):
            self.assertIn(line, installer)

    def test_release_checks_mac_signatures_in_both_archive_formats(self):
        certificate = "A" * 40
        packages = self.packages + self.dmgs()
        with patch.dict(os.environ, MACOS_RELEASE_CERT_SHA1=certificate), patch.object(release, "run") as run, \
             patch("dmg.mounted") as mounted:
            mounted.return_value.__enter__.return_value = self.root
            release.inventory(packages, self.version)
            self.assertEqual(mounted.call_count, 2)
            checks = [call.args for call in run.call_args_list if call.args[0] == "codesign"]
            self.assertEqual(len(checks), 4)
            for check in checks:
                self.assertEqual(check[:5], ("codesign", "--verify", "--deep", "--strict", "-R"))
                self.assertIn(f'certificate leaf = H"{certificate}"', check[5])
                self.assertEqual(check[6].name, "Otter.app")
            run.side_effect = subprocess.CalledProcessError(1, "codesign")
            with self.assertRaises(subprocess.CalledProcessError):
                release.inventory(packages, self.version)
            os.environ["MACOS_RELEASE_CERT_SHA1"] = ""
            with self.assertRaisesRegex(ValueError, "certificate fingerprint"):
                release.inventory(packages, self.version)

    def release_state(self, assets, draft=True):
        return {"tagName": f"v{self.version}", "isDraft": draft, "isPrerelease": False,
                "assets": [{"name": path.name, "state": "uploaded", "size": path.stat().st_size,
                            "digest": f"sha256:{hashlib.sha256(path.read_bytes()).hexdigest()}"} for path in assets]}

    def test_dry_run_is_read_only_and_requires_all_platforms(self):
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        result = subprocess.run([sys.executable, str(Path(release.__file__)), "--dry-run", *map(str, self.packages)],
                                check=True, capture_output=True, text=True)
        plan = json.loads(result.stdout)
        self.assertEqual(set(plan), set(release.PLATFORMS))
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})
        with self.assertRaisesRegex(ValueError, "All four"):
            release.inventory(self.packages[:-1], self.version)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            release.inventory(self.packages + self.packages[:1], self.version)
        unexpected = self.root / "unexpected.zip"
        unexpected.write_bytes(b"unexpected build")
        with self.assertRaisesRegex(ValueError, "Unexpected"):
            release.inventory([unexpected, *self.packages[1:]], self.version)

    def test_installers_require_both_architectures_and_keep_update_zips(self):
        images = self.dmgs()
        with self.assertRaisesRegex(ValueError, "both macOS DMGs"):
            release.inventory(self.packages + images[:1], self.version)
        with self.assertRaisesRegex(ValueError, "All four"):
            release.inventory(self.packages[1:] + images, self.version)
        items = release.inventory(self.packages + images, self.version)
        output = self.root / "assets"
        self.assertEqual(len(release.prepare(items, output)), 12)
        for image in images:
            self.assertEqual((output / image.name).read_bytes(), image.read_bytes())
            self.assertEqual((output / (image.name + ".sha256")).read_text(), f"{release.digest(image)}  {image.name}\n")
        Path(str(images[0]) + ".sha256").write_text("wrong checksum")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            release.inventory(self.packages + images, self.version)

    def test_signing_requires_an_explicit_key(self):
        command = ["publish-github-release.py", "--sparkle", "--prepare", str(self.root / "out"), *map(str, self.packages)]
        with patch.object(sys, "argv", command), patch.dict(os.environ, {"SPARKLE_PRIVATE_KEY": ""}):
            with self.assertRaisesRegex(ValueError, "SPARKLE_PRIVATE_KEY"):
                release.main()
            self.assertNotIn("SPARKLE_PRIVATE_KEY", os.environ)
        self.assertFalse((self.root / "out").exists())

    @unittest.skipUnless(sys.platform == "darwin" and os.environ.get("SPARKLE_DIR"), "requires Sparkle SDK")
    def test_sparkle_repairs_partial_cache(self):
        sdk = Path(os.environ["SPARKLE_DIR"])
        archive = sdk.with_name(sdk.name.replace("sdk-", "Sparkle-") + ".tar.xz")
        if not archive.is_file():
            self.skipTest("requires the cached Sparkle archive")
        cache = self.root / "sparkle"
        cache.mkdir()
        shutil.copyfile(archive, cache / archive.name)

        def install():
            result = subprocess.run([release.ROOT / "scripts/sparkle.sh"], check=True, capture_output=True,
                                    text=True, env={**os.environ, "CARGO_TARGET_DIR": str(self.root)})
            return Path(result.stdout.strip())

        installed = install()
        self.assertEqual(installed.resolve(), (cache / sdk.name).resolve())
        framework = installed / "Sparkle.framework"
        for path in (installed / "bin/sign_update", framework / "Headers/Sparkle.h", framework / "Headers/SUAppcast.h",
                     framework / "Updater.app/Contents/MacOS/Updater", framework / "XPCServices/Installer.xpc/Contents/MacOS/Installer"):
            with self.subTest(path=path):
                original = path.read_bytes()
                path.unlink()
                self.assertEqual(install(), installed)
                self.assertEqual(path.read_bytes(), original)
        self.assertTrue(os.access(installed / "bin/sign_update", os.X_OK))
        subprocess.run(["clang", "-fsyntax-only", "-fobjc-arc", "-fblocks", "-F", installed,
                        release.ROOT / "src/updates/sparkle.m"], check=True)

    @unittest.skipUnless(sys.platform == "darwin" and os.environ.get("SPARKLE_DIR"), "requires Sparkle SDK")
    def test_signed_feeds_and_archive_integrity(self):
        from sparkle_feed import Signer
        keys = subprocess.run(["swift", "-e", """
import Foundation
import CryptoKit
let key = Curve25519.Signing.PrivateKey()
print(key.rawRepresentation.base64EncodedString(), key.publicKey.rawRepresentation.base64EncodedString())
"""], capture_output=True, text=True, check=True).stdout.split()
        output = self.root / "signed"
        items = release.inventory(self.packages + self.dmgs(), self.version)
        release.prepare(items, output)
        with patch.dict(os.environ, {"SPARKLE_PUBLIC_KEY": keys[1]}):
            signer = Signer(keys[0])
        with patch.dict(os.environ, {"SPARKLE_PUBLIC_KEY": "wrong"}):
            with self.assertRaisesRegex(ValueError, "does not match"):
                Signer(keys[0])
        signer.feeds(items, output)
        self.assertEqual(len(list(output.iterdir())), 14)
        signer.feeds(items, output, verify_only=True)
        feed = output / "appcast-macos-arm64.xml"
        original = feed.read_bytes()
        self.assertIn(items["macos-arm64"]["url"].encode(), original)
        feed.write_bytes(original.replace(b"com.iuxt.otter", b"com.iuxt.other"))
        with self.assertRaisesRegex(ValueError, "--verify"):
            signer.feeds(items, output, verify_only=True)
        feed.write_bytes(original)
        (output / items["macos-x86_64"]["path"].name).write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "--verify"):
            signer.feeds(items, output, verify_only=True)

    def test_bad_checksum_is_rejected(self):
        Path(str(self.packages[0]) + ".sha256").write_text("wrong checksum\n")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            release.inventory(self.packages, self.version)

    def test_publish_cli_accepts_optional_notes(self):
        notes = self.root / "notes.md"
        notes.write_text("Release notes")
        output = self.root / "prepared"
        for selected, create_tag, checks_passed in [(None, False, False), (notes, True, True)]:
            command = ["publish-github-release.py", "--publish", str(output), "--draft"]
            if selected is not None:
                command.extend(["--notes", str(selected)])
            if create_tag:
                command.append("--create-tag")
            if checks_passed:
                command.append("--checks-passed")
            command.extend(map(str, self.packages))
            with patch.object(sys, "argv", command), patch.dict(os.environ, {"RELEASE_TAG_TOKEN": "tag-token"}), \
                    patch.object(release, "prepare", return_value=[]) as prepare, \
                    patch.object(release, "publish") as publish:
                release.main()
                self.assertNotIn("RELEASE_TAG_TOKEN", os.environ)
            prepare.assert_called_once()
            publish.assert_called_once_with(output.resolve(), [], self.version,
                                            selected.resolve() if selected is not None else None,
                                            draft=True, create_tag=create_tag, checks_passed=checks_passed, tag_token="tag-token", signer=None)

    def test_remote_tag_resolves_annotated_tag(self):
        tag = f"v{self.version}"
        ref = f"refs/tags/{tag}"
        with patch.object(release, "run", return_value=f"tag-object\t{ref}\nrelease-commit\t{ref}^{{}}") as run:
            self.assertEqual(release.remote_tag_commit(tag), "release-commit")
        run.assert_called_once_with("git", "ls-remote", "--tags", f"https://github.com/{release.REPO}.git",
                                    ref, ref + "^{}", capture=True)

    def test_changelog_uses_tags_from_published_stable_releases(self):
        with patch.object(release, "run", return_value="v1.9.1\nv1.9.0") as run, \
                patch("changelog.generate", return_value=CHANGELOG) as generate:
            self.assertEqual(release.changelog(self.version), CHANGELOG)
        run.assert_called_once_with("gh", "api", "--paginate", f"repos/{release.REPO}/releases?per_page=100", "--jq",
                                    ".[] | select(.draft == false and .prerelease == false) | .tag_name", capture=True)
        generate.assert_called_once_with(release.ROOT, release.REPO, self.version, {"v1.9.0", "v1.9.1"})

    @patch.object(release, "changelog", lambda _: CHANGELOG)
    def test_automatic_tag_creation_checks_the_commit_and_reuses_a_matching_tag(self):
        tag = f"v{self.version}"
        commit = "release-commit"
        output = self.root / "assets"
        assets = release.prepare(release.inventory(self.packages, self.version), output)
        for remote_commit, after_create in [(None, commit), (None, "different-commit"), (commit, None), ("different-commit", None)]:
            commands = []

            def run(*args, capture=False, stdin=None):
                commands.append(args)
                if args == ("git", "rev-parse", "HEAD"):
                    return commit
                if args[:3] == ("gh", "release", "create"):
                    self.assertEqual(stdin, f"{CHANGELOG}\n\n{release.INSTALL_NOTICE}")

            def create_tag(*args):
                commands.append(("create tag", *args))

            commits = [remote_commit, after_create] if remote_commit is None else [remote_commit]
            with patch.object(release, "run", side_effect=run), patch.object(release.shutil, "which", return_value="gh"), \
                    patch.object(release, "remote_tag_commit", side_effect=commits), \
                    patch.object(release, "create_remote_tag", side_effect=create_tag), \
                    patch.object(release, "release_state", side_effect=[None, self.release_state(assets)]):
                if "different-commit" in commits:
                    with self.assertRaisesRegex(ValueError, "remote release tag"):
                        release.publish(output, assets, self.version, draft=True, create_tag=True, tag_token="tag-token")
                    self.assertFalse(any(command[0] == "gh" for command in commands))
                    continue
                release.publish(output, assets, self.version, draft=True, create_tag=True, tag_token="tag-token")
            create = next(command for command in commands if command[:3] == ("gh", "release", "create"))
            self.assertIn("--verify-tag", create)
            tag_writes = [command for command in commands if command[0] == "create tag"]
            if remote_commit is None:
                self.assertEqual(tag_writes, [("create tag", tag, commit, "tag-token")])
                self.assertLess(commands.index((sys.executable, release.ROOT / "scripts/check.py")), commands.index(tag_writes[0]))
                self.assertLess(commands.index(tag_writes[0]), commands.index(create))
            else:
                self.assertEqual(tag_writes, [])

    def test_tag_api_uses_the_configured_token_only_for_the_ref_write(self):
        tag = f"v{self.version}"
        commit = "release-commit"
        error = "gh: Resource not accessible by integration (HTTP 403)\n"
        args = ["gh", "api", "--method", "POST", f"repos/{release.REPO}/git/refs", "--silent",
                "--raw-field", f"ref=refs/tags/{tag}", "--raw-field", f"sha={commit}"]
        with patch.dict(os.environ, {"GH_TOKEN": "actions-token"}):
            for token, status, message in [(None, 1, "rerun the failed job"), ("tag-token", 1, "Workflows write"),
                                           (None, 0, None), ("tag-token", 0, None)]:
                result = subprocess.CompletedProcess(args, status, stderr=error if status else "")
                with patch.object(release.subprocess, "run", return_value=result) as api:
                    if message is None:
                        release.create_remote_tag(tag, commit, token)
                    else:
                        with self.assertRaisesRegex(ValueError, f"{tag} at {commit}.*{message}"):
                            release.create_remote_tag(tag, commit, token)
                api.assert_called_once_with(args, cwd=release.ROOT, env={**os.environ, "GH_TOKEN": token} if token else None,
                                            encoding="utf-8", capture_output=True)
                self.assertEqual(os.environ["GH_TOKEN"], "actions-token")

    @patch.object(release, "changelog", lambda _: CHANGELOG)
    def test_missing_or_corrupt_uploaded_asset_keeps_release_draft(self):
        output = self.root / "assets"
        output.mkdir()
        asset = output / "package.zip"
        asset.write_text("expected package")
        correct = self.release_state([asset])["assets"][0]
        for metadata in [[], [{**correct, "digest": "sha256:wrong"}], [{**correct, "size": 0}],
                         [{**correct, "digest": None}], [{**correct, "state": "starter"}], [correct, correct]]:
            commands = []

            def run(*args, capture=False, stdin=None):
                commands.append(tuple(map(str, args)))
                if args[:3] == ("git", "status", "--porcelain"):
                    return ""
                if capture:
                    return "release-commit"
            state = {**self.release_state([asset]), "assets": metadata}
            with patch.object(release, "run", side_effect=run), patch.object(release.shutil, "which", return_value="gh"), \
                    patch.object(release, "remote_tag_commit", return_value="release-commit"), \
                    patch.object(release, "release_state", side_effect=[None, state]):
                with self.assertRaisesRegex(ValueError, "Uploaded"):
                    release.publish(output, [asset], self.version)
            self.assertTrue(any(c[:3] == ("gh", "release", "create") and "--draft" in c for c in commands))
            self.assertFalse(any(c[:3] == ("gh", "release", "edit") for c in commands))

    def test_resume_uploads_only_missing_assets_and_repairs_empty_upload_placeholder(self):
        output = self.root / "resume"
        assets = release.prepare(release.inventory(self.packages, self.version), output)
        uploaded = assets[:1]
        starter = {"name": assets[1].name, "state": "starter", "size": 0, "id": "RA_test",
                   "apiUrl": f"https://api.github.com/repos/{release.REPO}/releases/assets/12"}
        commands = []

        def state(_):
            current = self.release_state(uploaded)
            if starter:
                current["assets"].append(dict(starter))
            return current

        def run(*args, capture=False):
            commands.append(args)
            if args == ("git", "rev-parse", "HEAD"):
                return "release-commit"
            if args[:3] == ("gh", "release", "upload"):
                self.assertEqual(list(args[6:]), assets[1:])
                self.assertFalse(starter)
                uploaded.extend(args[6:])
            if args[:4] == ("gh", "api", "--method", "DELETE"):
                self.assertTrue(args[4].endswith("/12"))
                starter.clear()

        with patch.object(release, "run", side_effect=run), patch.object(release.shutil, "which", return_value="gh"), \
                patch.object(release, "remote_tag_commit", return_value="release-commit"), patch.object(release, "release_state", side_effect=state):
            release.publish(output, assets, self.version, draft=True, create_tag=True)
        self.assertEqual(uploaded, assets)
        self.assertEqual([c[2] for c in commands if c[:2] == ("gh", "release")], ["upload"])

    def test_complete_draft_is_promoted_with_its_original_packages(self):
        original = self.root / "original"
        packages = self.packages + self.dmgs()
        old_assets = release.prepare(release.inventory(packages, self.version), original)
        packages[-1].write_bytes(b"different rebuild")
        output = self.root / "rebuilt"
        assets = release.prepare(release.inventory(packages, self.version), output)
        state = self.release_state(old_assets)
        commands = []

        def run(*args, capture=False):
            commands.append(args)
            if args == ("git", "rev-parse", "HEAD"):
                return "release-commit"
            if args[:3] == ("gh", "api", "--paginate"):
                return ""
            if args[:3] == ("gh", "release", "download"):
                shutil.copytree(original, Path(args[args.index("--dir") + 1]), dirs_exist_ok=True)
            if args[:3] == ("gh", "release", "edit"):
                state["isDraft"] = False

        with patch.object(release, "run", side_effect=run), patch.object(release.shutil, "which", return_value="gh"), \
                patch.object(release, "remote_tag_commit", return_value="release-commit"), patch.object(release, "release_state", return_value=state):
            release.publish(output, assets, self.version, create_tag=True)
            for asset in assets:
                self.assertEqual(asset.read_bytes(), (original / asset.name).read_bytes())
            self.assertEqual([c[2] for c in commands if c[:2] == ("gh", "release")], ["download", "edit"])
            commands.clear()
            state["isDraft"] = True
            release.publish(output, assets, self.version, create_tag=True)
            self.assertEqual([c[2] for c in commands if c[:2] == ("gh", "release")], ["edit"])
            commands.clear()
            with self.assertRaisesRegex(ValueError, "must be a stable draft"):
                release.publish(output, assets, self.version, create_tag=True)
            self.assertFalse(any(c[0] == "gh" for c in commands))

            (original / packages[-1].name).write_bytes(b"bad image with the old checksum")
            state.update(self.release_state(old_assets))
            with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
                release.publish(output, assets, self.version, create_tag=True)
            self.assertEqual([c[2] for c in commands if c[:2] == ("gh", "release")], ["download"])

    def test_retrying_an_older_draft_does_not_move_latest_backwards(self):
        self.version = "2.0.9"
        output = self.root / "retry"
        packages = [path.rename(self.root / pattern.format(version=self.version))
                    for path, pattern in zip(self.packages, release.PLATFORMS.values())]
        assets = release.prepare(release.inventory(packages, self.version), output)
        for published, expected in [("", "true"), ("v2.0.8\nv2.1.0-rc.1", "true"),
                                    ("v2.0.10\nv2.0.8", "false"), ("2.1.0", "false")]:
            commands = []

            def run(*args, capture=False):
                commands.append(args)
                if args == ("git", "rev-parse", "HEAD"):
                    return "release-commit"
                if args[:3] == ("gh", "api", "--paginate"):
                    return published

            states = [self.release_state(assets), self.release_state(assets), self.release_state(assets, draft=False)]
            with self.subTest(published=published), patch.object(release, "run", side_effect=run), \
                    patch.object(release.shutil, "which", return_value="gh"), \
                    patch.object(release, "remote_tag_commit", return_value="release-commit"), \
                    patch.object(release, "release_state", side_effect=states):
                release.publish(output, assets, self.version, create_tag=True, checks_passed=True)
                self.assertEqual(commands[-2][:3], ("gh", "api", "--paginate"))
                self.assertEqual(commands[-1][:3], ("gh", "release", "edit"))
                self.assertIn(f"--latest={expected}", commands[-1])

    def test_unsigned_cli_prepares_only_packages_and_checksums(self):
        packages = []
        for platform, pattern in release.PLATFORMS.items():
            path = self.root / pattern.format(version=self.version)
            path.write_bytes(platform.encode())
            packages.append(path)
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        command = [sys.executable, release.__file__]
        plan = subprocess.run([*command, "--dry-run", *map(str, packages)], check=True, capture_output=True, text=True)
        self.assertEqual(set(json.loads(plan.stdout)), set(release.PLATFORMS))
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})
        output = self.root / "test-assets"
        subprocess.run([*command, "--prepare", str(output), *map(str, packages)], check=True, capture_output=True, text=True,
                       env={**os.environ, "PYTHONIOENCODING": "cp1252"})
        self.assertEqual({p.name for p in output.iterdir()}, {name for p in packages for name in (p.name, p.name + ".sha256")})
        for package in packages:
            self.assertEqual((output / package.name).read_bytes(), package.read_bytes())
            self.assertEqual((output / (package.name + ".sha256")).read_text(), f"{release.digest(package)}  {package.name}\n")
        with self.assertRaisesRegex(ValueError, "All four"):
            release.inventory(packages[:-1], self.version)
        Path(str(packages[0]) + ".sha256").write_text("wrong checksum")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            release.inventory(packages, self.version)

    @patch.object(release, "changelog", lambda _: CHANGELOG)
    def test_publish_verifies_assets_before_making_stable_release_public(self):
        packages = []
        for platform, pattern in release.PLATFORMS.items():
            path = self.root / pattern.format(version=self.version)
            path.write_bytes(platform.encode())
            packages.append(path)
        output = self.root / "test-assets"
        assets = release.prepare(release.inventory(packages, self.version), output)
        notes = self.root / "notes.md"
        notes.write_text("补充说明", encoding="utf-8")
        for draft, checks_passed in [(True, True), (False, True), (False, False)]:
            commands = []

            def run(*args, capture=False, stdin=None):
                commands.append(tuple(map(str, args)))
                if args[:3] == ("gh", "release", "create"):
                    self.assertEqual(stdin, f"{CHANGELOG}\n\n补充说明\n\n{release.INSTALL_NOTICE}")
                if args[:3] == ("git", "status", "--porcelain"):
                    return ""
                if capture:
                    return "release-commit"

            states = [None, self.release_state(assets)]
            if not draft:
                states.append(self.release_state(assets, draft=False))
            with patch.object(release, "run", side_effect=run), patch.object(release.shutil, "which", return_value="gh"), \
                    patch.object(release, "remote_tag_commit", return_value="release-commit"), \
                    patch.object(release, "release_state", side_effect=states) as release_state:
                release.publish(output, assets, self.version, notes, draft=draft, checks_passed=checks_passed)
            self.assertEqual(release_state.call_count, len(states))
            self.assertEqual((sys.executable, str(release.ROOT / "scripts/check.py")) in commands, not checks_passed)
            create = next(c for c in commands if c[:3] == ("gh", "release", "create"))
            self.assertIn("--prerelease=false", create)
            self.assertIn("--latest=false", create)
            self.assertEqual(create[create.index("--title") + 1], f"v{self.version}")
            self.assertEqual(create[create.index("--notes-file") + 1], "-")
            self.assertNotIn("--generate-notes", create)
            edits = [c for c in commands if c[:3] == ("gh", "release", "edit")]
            self.assertEqual(len(edits), int(not draft))
            if edits:
                self.assertIn("--prerelease=false", edits[0])
                self.assertIn("--latest=true", edits[0])
            actions = [c[2] for c in commands if c[:2] == ("gh", "release")]
            self.assertEqual(actions, ["create", "upload"] if draft else ["create", "upload", "edit"])
        with self.assertRaises(FileExistsError):
            release.prepare(release.inventory(packages, self.version), output)

    @patch.object(release, "changelog", lambda _: CHANGELOG)
    def test_publish_rejects_draft_or_prerelease_metadata(self):
        output = self.root / "assets"
        assets = release.prepare(release.inventory(self.packages, self.version), output)
        for field, value, message in [("isDraft", True, "public and not a prerelease"),
                                      ("isPrerelease", True, "public and not a prerelease"),
                                      ("tagName", "v0.0.0", "public and not a prerelease"), ("assets", [], "incomplete")]:
            state = {**self.release_state(assets, draft=False), field: value}

            def run(*args, capture=False, stdin=None):
                if args[:3] == ("git", "status", "--porcelain"):
                    return ""
                if capture:
                    return "release-commit"

            with patch.object(release, "run", side_effect=run), patch.object(release.shutil, "which", return_value="gh"), \
                    patch.object(release, "remote_tag_commit", return_value="release-commit"), \
                    patch.object(release, "release_state", side_effect=[None, self.release_state(assets), state]):
                with self.assertRaisesRegex(ValueError, message):
                    release.publish(output, assets, self.version)


if __name__ == "__main__":
    unittest.main()
