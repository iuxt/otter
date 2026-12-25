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
if [[ ! -x "$sdk/bin/sign_update" || ! -d "$sdk/Sparkle.framework" || ! -f "$sdk/LICENSE" ]]; then
  stage=$(mktemp -d "$PWD/sdk.XXXXXXXX")
  trap 'rm -rf "$stage"' EXIT
  tar -xf "$archive" -C "$stage" ./Sparkle.framework ./bin ./LICENSE
  mv "$stage" "$sdk"
fi
printf '%s\n' "$sdk"
