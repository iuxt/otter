#!/usr/bin/env python3
"""Sign Otter with an Apple Development identity, locally or on a release runner."""
import os
from pathlib import Path
import re
import subprocess
import sys


def signing_identity():
    requested = os.environ.get("MACOS_SIGN_IDENTITY", "").strip()
    keychain = os.environ.get("MACOS_SIGN_KEYCHAIN")
    if requested == "-":
        if keychain:
            raise RuntimeError("Ad hoc signing is disabled with a release keychain.")
        return "-"
    command = ["security", "find-identity", "-v", "-p", "codesigning"]
    if keychain:
        command.append(keychain)
    identities = subprocess.check_output(command, text=True)
    matches = set()
    for line in identities.splitlines():
        match = re.fullmatch(r'\s*\d+\)\s+([0-9a-fA-F]{40})\s+"(Apple Development: [^"]+)"\s*', line)
        if match:
            fingerprint, name = match.groups()
            if not requested or requested == name or requested.upper() == fingerprint.upper():
                matches.add(fingerprint.upper())
    if len(matches) != 1:
        reason = "Multiple matching" if matches else "No matching"
        if keychain:
            raise RuntimeError(f"{reason} valid Apple Development identities in the release keychain. Check the P12.")
        raise RuntimeError(f"{reason} valid Apple Development identities. Run 'security find-identity -v -p codesigning' "
                           "and set MACOS_SIGN_IDENTITY to one fingerprint. Use MACOS_SIGN_IDENTITY=- only for ad hoc signing.")
    return matches.pop()


def sign(app, identity):
    command = ["codesign", "--force", "--timestamp=none", "--sign", identity]
    keychain = os.environ.get("MACOS_SIGN_KEYCHAIN")
    if keychain:
        command.extend(["--keychain", keychain])
    framework = app / "Contents/Frameworks/Sparkle.framework"
    if framework.exists():
        for part in ("XPCServices/Downloader.xpc", "XPCServices/Installer.xpc", "Autoupdate", "Updater.app"):
            subprocess.run([*command, "--options", "runtime", "--preserve-metadata=identifier,entitlements",
                            framework / "Versions/B" / part], check=True)
        subprocess.run([*command, "--options", "runtime", framework], check=True)
    subprocess.run([*command, app], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", "--verbose=2", app], check=True)
    # Keep certificate names and team IDs out of public workflow logs.
    subprocess.run(["codesign", "-dv", "--verbose=4", app], check=True, capture_output=bool(keychain))
    result = subprocess.check_output(["codesign", "-dr", "-", app], stderr=subprocess.STDOUT, text=True)
    if not keychain:
        print(result, end="")
    requirement = result.partition("designated => ")[2]
    if identity != "-" and ("certificate" not in requirement or "cdhash" in requirement):
        raise RuntimeError("Expected a certificate-based designated requirement independent of the build hash.")


if __name__ == "__main__":
    if sys.platform != "darwin" or len(sys.argv) != 2:
        sys.exit("Usage (macOS only): sign-local-macos.py <app> | --check-identity | --print-identity")
    try:
        identity = signing_identity()
        if sys.argv[1] == "--print-identity":
            print(identity)
        elif sys.argv[1] != "--check-identity":
            sign(Path(sys.argv[1]).resolve(), identity)
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"local signing: {error}")
