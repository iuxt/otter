#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -s) == Linux ]] || { echo 'Build this package on Linux.' >&2; exit 1; }
if command -v magick >/dev/null 2>&1; then resize=magick
elif command -v convert >/dev/null 2>&1; then resize=convert
else echo 'Install ImageMagick to generate the Linux icon.' >&2; exit 1
fi
cargo build --profile dist --locked
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
name="otter-$version-linux-$(uname -m)"
mkdir -p dist/linux
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name/bin" "$stage/$name/share/applications" "$stage/$name/share/icons/hicolor/512x512/apps"
install -m755 "${CARGO_TARGET_DIR:-target}/dist/otter" "$stage/$name/bin/otter"
install -m644 scripts/packaging/linux/com.iuxt.otter.desktop "$stage/$name/share/applications/"
"$resize" assets/branding/app-icon.png -resize 512x512 "$stage/$name/share/icons/hicolor/512x512/apps/com.iuxt.otter.png"
install -m644 LICENSE THIRD_PARTY.md "$stage/$name/"
cp -R assets/licenses "$stage/$name/"
ldd "$stage/$name/bin/otter" > "$stage/$name/runtime-libraries.txt"
if grep -q 'not found' "$stage/$name/runtime-libraries.txt"; then cat "$stage/$name/runtime-libraries.txt" >&2; exit 1; fi
tar -C "$stage" -czf "dist/linux/$name.tar.gz" "$name"
(cd dist/linux && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
printf '%s\n' "dist/linux/$name.tar.gz"
