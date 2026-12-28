#!/usr/bin/env python3
"""Prepare packages, checksums and optional signed appcasts, or publish a verified release.

Dry-run is read-only. --prepare writes assets into a new directory.
Supply both macOS DMGs alongside the four update packages to include installers.
--publish additionally uploads and verifies a draft, then publishes it unless
--draft is selected. gh supplies publishing credentials.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
REPO = "iuxt/otter"
BASE = f"https://github.com/{REPO}/releases"
PLATFORMS = {
    "macos-arm64": "otter-{version}-macos-arm64-unsigned.zip",
    "macos-x86_64": "otter-{version}-macos-x86_64-unsigned.zip",
    "windows-x64": "otter-{version}-windows-x64-setup.exe",
    "linux-x86_64": "otter-{version}-x86_64.AppImage",
}
DMGS = {
    "macos-arm64-dmg": "otter-{version}-macos-arm64-unsigned.dmg",
    "macos-x86_64-dmg": "otter-{version}-macos-x86_64-unsigned.dmg",
}
INSTALL_NOTICE = """**安装说明 / Installation**

macOS 应用未经 Apple 公证，Windows 安装包未签名。系统可能提示安全警告。
macOS 可在「设置 → 关于」检查更新。手动安装时可使用随包的 SHA-256 文件核对。

The macOS apps are not notarized by Apple. The Windows installer
is unsigned. Your system may show security warnings. On macOS, check for updates in Settings → About.
For manual installations, use the SHA-256 files below.
"""


def run(*args, capture=False, stdin=None):
    result = subprocess.run([str(a) for a in args], check=True, cwd=ROOT,
                            stdout=subprocess.PIPE if capture else None, input=stdin, encoding="utf-8")
    return result.stdout.strip() if capture else None


def version():
    versions = []
    for name in ("Cargo.toml", "crates/core/Cargo.toml"):
        match = re.search(r'^version = "([^"]+)"$', (ROOT / name).read_text(), re.M)
        if not match or not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", match[1]):
            raise ValueError(f"Invalid release version: {name}")
        versions.append(match[1])
    if versions[0] != versions[1]:
        raise ValueError("Both Cargo.toml versions must match")
    return versions[0]


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def package_names(release):
    return {pattern.format(version=release): key for key, pattern in {**PLATFORMS, **DMGS}.items()}


def verify_macos_signatures(items, release, certificate):
    if not re.fullmatch(r"[A-Fa-f0-9]{40}", certificate):
        raise ValueError("Invalid macOS release certificate fingerprint")
    from dmg import mounted
    requirement = f'=identifier "com.iuxt.otter" and anchor apple generic and certificate leaf = H"{certificate}"'
    for platform, item in items.items():
        if not platform.startswith("macos-"):
            continue
        package = item["path"]
        if package.suffix == ".dmg":
            with mounted(package, f"Otter {release}", readonly=True) as root:
                run("codesign", "--verify", "--deep", "--strict", "-R", requirement, root / "Otter.app")
        else:
            with tempfile.TemporaryDirectory(prefix="otter-verify-") as temp:
                run("ditto", "-x", "-k", package, temp)
                run("codesign", "--verify", "--deep", "--strict", "-R", requirement, Path(temp) / "Otter.app")


def inventory(packages, release):
    expected = package_names(release)
    found = {}
    for path in packages:
        path = path.resolve(strict=True)
        platform = expected.get(path.name)
        if platform is None or platform in found:
            raise ValueError(f"Unexpected or duplicate package: {path.name}")
        size = path.stat().st_size
        if not path.is_file() or not 0 < size <= 1 << 30:
            raise ValueError(f"Invalid package size: {path}")
        checksum = digest(path)
        sidecar = Path(str(path) + ".sha256")
        if sidecar.exists() and (not sidecar.read_text().split() or sidecar.read_text().split()[0].lower() != checksum):
            raise ValueError(f"Checksum mismatch: {path}")
        found[platform] = {"path": path, "version": release, "size": size, "sha256": checksum,
                           "url": f"{BASE}/download/v{release}/{path.name}"}
    missing = PLATFORMS.keys() - found.keys()
    if missing:
        raise ValueError(f"All four platforms are required; missing: {', '.join(sorted(missing))}")
    if len(DMGS.keys() & found.keys()) == 1:
        raise ValueError("Include both macOS DMGs or neither")
    # A resumed draft may retain packages from an earlier run.
    if "MACOS_RELEASE_CERT_SHA1" in os.environ:
        verify_macos_signatures(found, release, os.environ["MACOS_RELEASE_CERT_SHA1"])
    return found


def prepare(items, output):
    output.mkdir(parents=True, exist_ok=False)
    for item in items.values():
        source = item["path"]
        package = output / source.name
        shutil.copyfile(source, package)
        if digest(package) != item["sha256"]:
            raise ValueError(f"Package changed while preparing: {source}")
        (output / (source.name + ".sha256")).write_text(f'{item["sha256"]}  {source.name}\n')
    return sorted(output.iterdir())


def asset_fingerprints(paths):
    return {path.name: (path.stat().st_size, f"sha256:{digest(path)}") for path in paths}


def matches_asset(item, fingerprint):
    checksum = item.get("digest")
    if item["state"] == "uploaded" and not checksum:
        raise ValueError(f"Uploaded asset is missing a GitHub SHA-256 digest: {item['name']}")
    return item["state"] == "uploaded" and (item["size"], checksum) == fingerprint


def verify_assets(expected, assets):
    if len(assets) != len(expected) or {item["name"] for item in assets} != expected.keys():
        raise ValueError("Uploaded release assets are incomplete or contain unexpected files")
    for item in assets:
        name = item["name"]
        if not matches_asset(item, expected[name]):
            raise ValueError(f"Uploaded asset differs: {name}")


def remote_tag_commit(tag):
    ref = f"refs/tags/{tag}"
    listing = run("git", "ls-remote", "--tags", f"https://github.com/{REPO}.git", ref, ref + "^{}", capture=True)
    refs = {}
    for line in listing.splitlines():
        sha, name = line.split()
        refs[name] = sha
    return refs.get(ref + "^{}", refs.get(ref))


def create_remote_tag(tag, commit, token):
    args = ["gh", "api", "--method", "POST", f"repos/{REPO}/git/refs", "--silent",
            "--raw-field", f"ref=refs/tags/{tag}", "--raw-field", f"sha={commit}"]
    env = {**os.environ, "GH_TOKEN": token} if token else None
    result = subprocess.run(args, cwd=ROOT, env=env, encoding="utf-8", capture_output=True)
    if result.returncode == 0:
        return
    detail = result.stderr.strip() or f"gh exited with status {result.returncode}"
    if "(HTTP 403)" in detail:
        detail += (". Check RELEASE_TAG_TOKEN repository access, Contents and Workflows write permissions, and tag rules."
                   if token else ". Configure RELEASE_TAG_TOKEN or push the tag at this exact commit and rerun the failed job.")
    raise ValueError(f"Could not create tag {tag} at {commit}: {detail}")


def release_state(tag):
    args = ["gh", "release", "view", tag, "--repo", REPO, "--json", "tagName,isDraft,isPrerelease,assets"]
    result = subprocess.run(args, cwd=ROOT, encoding="utf-8", capture_output=True)
    if result.returncode == 0:
        return json.loads(result.stdout)
    if result.stderr.strip() == "release not found":
        return None
    raise ValueError(f"Could not read release {tag}: {result.stderr.strip()}")


def require_draft(state, tag):
    if state is None or state.get("tagName") != tag or state.get("isDraft") is not True or state.get("isPrerelease") is not False:
        raise ValueError(f"Release {tag} must be a stable draft to resume")


def published_tags():
    tags = run("gh", "api", "--paginate", f"repos/{REPO}/releases?per_page=100", "--jq",
               ".[] | select(.draft == false and .prerelease == false) | .tag_name", capture=True)
    return set(tags.splitlines())


def changelog(release):
    sys.dont_write_bytecode = True
    from changelog import generate
    return generate(ROOT, REPO, release, published_tags())


def make_latest(release):
    # An older failed workflow can be retried after a later version went public.
    sys.dont_write_bytecode = True
    from changelog import VERSION
    current = tuple(map(int, release.split(".")))
    for tag in published_tags():
        match = re.fullmatch(rf"v?({VERSION})", tag)
        if match and tuple(map(int, match[1].split("."))) > current:
            return False
    return True


def resume_assets(state, tag, output, assets, expected, release, signer):
    uploaded = {}
    seen = set()
    interrupted = []
    for item in state["assets"]:
        name = item["name"]
        if name not in expected or name in seen:
            raise ValueError(f"Unexpected or duplicate draft asset: {name}")
        seen.add(name)
        if item["state"] == "uploaded":
            uploaded[name] = item
            continue
        # gh exports a GraphQL node ID. The asset API URL carries the REST ID.
        asset_id = re.fullmatch(rf"https://api\.github\.com/repos/{REPO}/releases/assets/([0-9]+)", item.get("apiUrl") or "")
        if item["state"] != "starter" or item["size"] != 0 or asset_id is None:
            raise ValueError(f"Unexpected state for draft asset: {name}")
        interrupted.append(asset_id[1])

    different = [name for name, item in uploaded.items() if not matches_asset(item, expected[name])]
    if different:
        if uploaded.keys() != expected.keys():
            raise ValueError(f"Draft asset differs from this build: {different[0]}. Retry with the original packages.")
        # A complete draft can be promoted from a new build. Retain its original assets.
        with tempfile.TemporaryDirectory(prefix="otter-draft-check-") as temp:
            downloaded = Path(temp)
            run("gh", "release", "download", tag, "--repo", REPO, "--dir", downloaded)
            original = asset_fingerprints(downloaded.iterdir())
            verify_assets(original, state["assets"])
            packages = [downloaded / name for name in package_names(release) if name in expected]
            items = inventory(packages, release)
            if signer:
                signer.feeds(items, downloaded, verify_only=True)
            for name in original:
                shutil.copyfile(downloaded / name, output / name)
            expected.update(original)

    if interrupted:
        current = release_state(tag)
        require_draft(current, tag)
        if current["assets"] != state["assets"]:
            raise ValueError("Draft assets changed while checking the previous upload")
        for asset_id in interrupted:
            # GitHub can leave an empty placeholder if the upload fails.
            run("gh", "api", "--method", "DELETE", f"repos/{REPO}/releases/assets/{asset_id}", "--silent")
    return [asset for asset in assets if asset.name not in uploaded]


def publish(output, assets, release, notes=None, draft=False, create_tag=False, checks_passed=False, tag_token=None, signer=None):
    if shutil.which("gh") is None:
        raise ValueError("Install and authenticate gh before publishing")
    if run("git", "status", "--porcelain", capture=True):
        raise ValueError("Publish from a clean checkout of the release commit")
    tag = f"v{release}"
    commit = run("git", "rev-parse", "HEAD", capture=True)
    if not create_tag and run("git", "rev-list", "-n", "1", f"refs/tags/{tag}", capture=True) != commit:
        raise ValueError("The release tag must already exist and point at HEAD")
    state = release_state(tag)
    if state is not None:
        require_draft(state, tag)
    if not checks_passed:
        run(sys.executable, ROOT / "scripts/check.py")
    expected = asset_fingerprints(assets)
    # Generate once, before creating the tag. A resumed draft keeps its reviewed body.
    if state is None:
        extra = notes.read_text(encoding="utf-8").strip() if notes is not None else ""
        body = "\n\n".join(filter(None, (changelog(release), extra, INSTALL_NOTICE)))
    flags = ["--prerelease=false", "--latest=false"]
    tagged_commit = remote_tag_commit(tag)
    if tagged_commit is None and create_tag and state is None:
        create_remote_tag(tag, commit, tag_token)
        tagged_commit = remote_tag_commit(tag)
    if tagged_commit != commit:
        raise ValueError("The remote release tag must also point at HEAD")
    if state is None:
        run("gh", "release", "create", tag, "--repo", REPO, "--verify-tag", "--draft", "--title", tag,
            *flags, "--notes-file", "-", stdin=body)
        missing = assets
    else:
        missing = resume_assets(state, tag, output, assets, expected, release, signer)
        if missing:
            require_draft(release_state(tag), tag)
    if missing:
        run("gh", "release", "upload", tag, "--repo", REPO, *missing)
    state = release_state(tag)
    require_draft(state, tag)
    verify_assets(expected, state["assets"])
    if draft:
        print(f"Verified draft: {BASE}/tag/{tag}")
        return
    # Everything is present and verified before the release becomes public.
    if remote_tag_commit(tag) != commit:
        raise ValueError("The remote release tag must also point at HEAD")
    flags = ["--prerelease=false", "--latest=true" if make_latest(release) else "--latest=false"]
    run("gh", "release", "edit", tag, "--repo", REPO, "--draft=false", *flags)
    state = release_state(tag)
    if state is None or state.get("tagName") != tag or state.get("isDraft") is not False or state.get("isPrerelease") is not False:
        raise ValueError("The published release must be public and not a prerelease")
    verify_assets(expected, state["assets"])
    print(f"Published and verified: {BASE}/tag/{tag}")


def main():
    sys.dont_write_bytecode = True
    private = os.environ.pop("SPARKLE_PRIVATE_KEY", "")
    tag_token = os.environ.pop("RELEASE_TAG_TOKEN", None)
    # Windows redirected stdout may use a legacy code page; paths can be Unicode.
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(errors="backslashreplace")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", nargs="+", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--dry-run", action="store_true", help="Inspect local packages; no writes or network")
    mode.add_argument("--prepare", type=Path, metavar="NEW_DIRECTORY", help="Prepare assets locally without uploading")
    mode.add_argument("--publish", type=Path, metavar="NEW_DIRECTORY", help="Prepare assets, upload a verified draft, then publish")
    parser.add_argument("--sparkle", action="store_true", help="Sign and verify both macOS feeds")
    parser.add_argument("--draft", action="store_true", help="With --publish, leave the verified release as a draft")
    parser.add_argument("--create-tag", action="store_true", help="With --publish, create the release tag at HEAD if missing")
    parser.add_argument("--checks-passed", action="store_true", help="With --publish, reuse checks already run for this commit")
    parser.add_argument("--notes", type=Path, help="Optional Markdown to include after the generated changelog")
    args = parser.parse_args()
    if args.draft and not args.publish:
        raise ValueError("--draft requires --publish")
    if args.create_tag and not args.publish:
        raise ValueError("--create-tag requires --publish")
    if args.checks_passed and not args.publish:
        raise ValueError("--checks-passed requires --publish")
    release = version()
    items = inventory(args.packages, release)
    if args.dry_run:
        print(json.dumps({p: {k: str(v) if isinstance(v, Path) else v for k, v in item.items()} for p, item in items.items()}, indent=2))
        return
    if args.publish and args.notes is not None and not args.notes.is_file():
        raise ValueError("--notes must point to a release-notes file")
    output = (args.publish or args.prepare).resolve()
    signer = None
    if args.sparkle:
        from sparkle_feed import Signer
        signer = Signer(private)
    assets = prepare(items, output)
    if signer:
        signer.feeds(items, output)
        assets = sorted(output.iterdir())
    print(f"Prepared {len(assets)} assets in {output}")
    if args.publish:
        publish(output, assets, release, args.notes.resolve() if args.notes is not None else None,
                draft=args.draft, create_tag=args.create_tag, checks_passed=args.checks_passed, tag_token=tag_token, signer=signer)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Release stopped: {error}")
