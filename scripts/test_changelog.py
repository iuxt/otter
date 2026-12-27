#!/usr/bin/env python3
"""Check release notes against a local, disposable Git history."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
import changelog


class ChangelogTests(unittest.TestCase):
    def test_range_includes_merged_work_but_no_merges_or_version_bumps(self):
        with tempfile.TemporaryDirectory(prefix="otter changelog 中文 ") as tmp:
            root = Path(tmp)

            def git(*args):
                subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, encoding="utf-8")

            def commit(title):
                git("commit", "--allow-empty", "-m", title)

            git("init", "--template=", "-b", "main")
            for key, value in [("user.name", "Changelog test"), ("user.email", "test@example.invalid"),
                               ("commit.gpgSign", "false"), ("tag.gpgSign", "false"),
                               ("core.hooksPath", str(root / ".git/no-hooks"))]:
                git("config", key, value)
            commit("Old work")
            git("tag", "v1.9.9")
            git("checkout", "-b", "other")
            commit("Unrelated release")
            git("tag", "v1.12.0")
            git("checkout", "main")
            commit("Earlier fix")
            git("tag", "-a", "v1.10.0", "-m", "Stable")
            stable = {"v1.0.0", "v1.9.9", "v1.10.0", "v1.12.0", "v2.0.0", "v3.0.0"}
            git("checkout", "-b", "feature")
            commit("改进编辑器\n\nBody is omitted")
            git("checkout", "main")
            git("merge", "--no-ff", "feature", "-m", "Merge feature")
            git("tag", "v1.11.0")  # Only a draft on GitHub.
            commit("Bump version to 1.11.1")
            git("tag", "v1.13.0-rc.1")
            commit("Release 2.0.0 with new installers")
            git("tag", "v2.0.0")
            git("tag", "v3.0.0")
            self.assertEqual(changelog.generate(root, "iuxt/otter", "2.0.0", stable),
                             "## 更新日志 / Changelog\n\n- Release 2.0.0 with new installers\n- 改进编辑器\n\n"
                             "[完整提交记录 / Full changelog](https://github.com/iuxt/otter/compare/v1.10.0...v2.0.0)")
            self.assertIn("/compare/v1.11.0...v2.0.0", changelog.generate(root, "iuxt/otter", "2.0.0"))
            first = changelog.generate(root, "iuxt/otter", "2.0.0", set())
            self.assertIn("- Old work", first)
            self.assertIn("/commits/v2.0.0", first)
            with self.assertRaisesRegex(ValueError, "Missing release tag v1.11.2"):
                changelog.generate(root, "iuxt/otter", "2.0.0", stable | {"v1.11.2"})

    def test_only_version_titles_removed_before_limit(self):
        versions = ["Bump version to 3.0.4", "chore(release): 3.0.4", "Release version 3.0.4",
                    "Prepare v3.0.4 release for the Otter repository", "v3.0.4", "3.0.4"]
        entries = ["Fix search and bump version to 3.0.4", *(f"Change {n}" for n in range(100))]
        for changes in ([], entries):
            with patch.object(changelog, "git", side_effect=["false", "3.0.3\n", "\0".join(versions + changes)]):
                notes = changelog.generate(Path(), "iuxt/otter", "3.0.4")
            self.assertIn("/compare/3.0.3...v3.0.4", notes)
            items = [line[2:] for line in notes.splitlines() if line.startswith("- ")]
            self.assertEqual(items, changes[:100])

    def test_titles_stay_plain_text(self):
        self.assertEqual(changelog.escape_title(r"[fix](test) *file* <img> @user \foo"),
                         r"\[fix\](test) \*file\* \<img\> \@user \\foo")
        self.assertEqual(changelog.escape_title("1. First"), r"1\. First")
        self.assertEqual(changelog.escape_title("改" * 600), "改" * 511 + "…")

    def test_shallow_history_fails_closed(self):
        with patch.object(changelog, "git", return_value="true\n"):
            with self.assertRaisesRegex(ValueError, "complete checkout"):
                changelog.generate(Path(), "iuxt/otter", "2.0.0")


if __name__ == "__main__":
    unittest.main()
