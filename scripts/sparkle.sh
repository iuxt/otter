#!/bin/bash
# Fetch the pinned binary distribution once. Only the SDK path goes to stdout.
set -euo pipefail
version=2.11.1
sha=d1ab0b72bb04127d1bc3c530a65521a69399149c772d18937e4b5a18a73ade98
root="${CARGO_TARGET_DIR:-target}/sparkle"
mkdir -p "$root"
cd "$root"
archive="Sparkle-$version.tar.xz"
if ! echo "$sha  $archive" | shasum -a 256 -c - >/dev/null 2>&1; then
  curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 "https://github.com/sparkle-project/Sparkle/releases/download/$version/$archive" -o "$archive"
fi
echo "$sha  $archive" | shasum -a 256 -c - >&2
# Keep the SDK path stable so repeated builds can reuse Cargo's LTO output.
sdk="$PWD/sdk-$version"
sdk_ready() {
  local framework="$1/Sparkle.framework" part
  [[ -f "$1/bin/sign_update" && -x "$1/bin/sign_update" && -f "$1/LICENSE" && -s "$1/LICENSE" && -f "$framework/Headers/Sparkle.h" ]] || return 1
  for part in Sparkle Autoupdate Updater.app/Contents/MacOS/Updater \
      XPCServices/Downloader.xpc/Contents/MacOS/Downloader XPCServices/Installer.xpc/Contents/MacOS/Installer; do
    [[ -f "$framework/$part" && -x "$framework/$part" ]] || return 1
  done
  # Check the remaining headers, resources and nested bundles before reusing the cache.
  codesign --verify --deep --strict "$1/bin/sign_update" "$framework"
}
if ! sdk_ready "$sdk"; then
  stage=$(mktemp -d "$PWD/sdk.XXXXXXXX")
  trap 'rm -rf "$stage"' EXIT
  tar -xf "$archive" -C "$stage" ./Sparkle.framework ./bin ./LICENSE
  sdk_ready "$stage" || { echo "Incomplete Sparkle SDK in $archive" >&2; exit 1; }
  # A partial cache would make mv nest the new SDK inside the old one.
  rm -rf "$sdk"
  mv "$stage" "$sdk"
fi
printf '%s\n' "$sdk"
