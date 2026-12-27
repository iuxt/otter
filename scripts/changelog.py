#!/usr/bin/env python3
"""Preview the release changelog using local Git tags and the checked-out commit."""
import argparse
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
VERSION = r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"
VERSION_ONLY = re.compile(
    rf"(?:chore(?:\((?:release|version)\))?:\s*)?"
    rf"(?:(?:bump|update|release|prepare)\s+)?(?:(?:otter|quiet\.md)\s+)?"
    rf"(?:version\s+)?(?:to\s+)?v?{VERSION}"
    rf"(?:\s+(?:bugfix\s+)?release(?: for the Otter repository)?)?\.?", re.I)


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, check=True, stdout=subprocess.PIPE,
                          encoding="utf-8", errors="replace").stdout


def previous_tag(root, version, stable_tags):
    if git(root, "rev-parse", "--is-shallow-repository").strip() == "true":
        raise ValueError("Changelog requires a complete checkout with tags")
    if not re.fullmatch(VERSION, version):
        raise ValueError("Expected a MAJOR.MINOR.PATCH release version")
    current = tuple(map(int, version.split(".")))
    merged = set(git(root, "tag", "--merged", "HEAD", "--format=%(refname:strip=2)").splitlines())
    candidates = []
    for tag in merged if stable_tags is None else stable_tags:
        match = re.fullmatch(rf"v?({VERSION})", tag)
        if match:
            numbers = tuple(map(int, match[1].split(".")))
            if numbers < current:
                candidates.append((numbers, tag))
    # A published but unfetched tag must not silently expand the changelog.
    local = None
    for _, tag in sorted(candidates, reverse=True):
        if tag in merged:
            return tag
        if local is None:
            local = set(git(root, "tag", "--list", "--format=%(refname:strip=2)").splitlines())
        if tag not in local:
            raise ValueError(f"Missing release tag {tag}. Run git fetch --tags before publishing")
    return None


def escape_title(title):
    # Keep each subject a single plain-text Markdown list item, even around HTML or mentions.
    escaped = re.sub(r"([\\`*_\[\]<>#|~@&$]|^[-+]|(?<=\d)[.)](?=\s))", r"\\\1", title)
    # Leave room for the full history link, installation instructions and extra notes.
    if len(escaped) > 512:
        escaped = escaped[:511].rstrip("\\") + "…"
    return escaped


def generate(root: Path, repo: str, version: str, stable_tags=None) -> str:
    previous = previous_tag(root, version, stable_tags)
    commits = f"refs/tags/{previous}..HEAD" if previous else "HEAD"
    titles = git(root, "log", "--no-merges", "--no-notes", "--no-show-signature",
                 "--encoding=UTF-8", "-z", "--format=%s", commits, "--")
    items = []
    for title in titles.split("\0"):
        title = re.sub(r"[\x00-\x1f\x7f-\x9f\u2028\u2029]", " ", title).strip()
        if not title or VERSION_ONLY.fullmatch(title):
            continue
        items.append("- " + escape_title(title))
        if len(items) == 100:
            break
    target = f"compare/{previous}...v{version}" if previous else f"commits/v{version}"
    link = f"[完整提交记录 / Full changelog](https://github.com/{repo}/{target})"
    return "\n\n".join(part for part in ("## 更新日志 / Changelog", "\n".join(items), link) if part)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?", help="MAJOR.MINOR.PATCH (default: VERSION)")
    args = parser.parse_args()
    try:
        version = args.version or (ROOT / "VERSION").read_text(encoding="utf-8").strip()
        sys.stdout.reconfigure(encoding="utf-8")
        print(generate(ROOT, "iuxt/otter", version))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"changelog: {error}\n")
