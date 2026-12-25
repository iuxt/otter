#!/bin/bash
# Build, sign, notarize and package this checkout; never launches the app.
# MACOS_TARGET=x86_64-apple-darwin cross-compiles Intel on Apple Silicon.
# SIGNING_IDENTITY=- creates an ad-hoc signed, unnotarized test package.
# SIGNING_IDENTITY=local reuses a private local identity, without notarization.
# RELEASE_OUT lets scripts/build.sh select the package directory before building.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${SIGNING_IDENTITY:?Set SIGNING_IDENTITY to your Developer ID Application identity}"
case "$SIGNING_IDENTITY" in
  -|local) ;;
  *) : "${NOTARY_PROFILE:?Set NOTARY_PROFILE to a notarytool keychain profile}" ;;
esac
export MACOSX_DEPLOYMENT_TARGET=13.0
target=${MACOS_TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
case "$target" in
  aarch64-apple-darwin) arch=arm64 ;;
  x86_64-apple-darwin) arch=x86_64 ;;
  *) echo "Unsupported macOS target: $target" >&2; exit 1 ;;
esac
unset OTTER_SPARKLE_DIR
SPARKLE_PUBLIC_KEY="${SPARKLE_PUBLIC_KEY-$(cat scripts/packaging/macos/sparkle.pub)}"
if [ -n "$SPARKLE_PUBLIC_KEY" ]; then
  OTTER_SPARKLE_DIR="${SPARKLE_DIR:-$(scripts/sparkle.sh)}"
  export OTTER_SPARKLE_DIR
  [[ "$SPARKLE_PUBLIC_KEY" =~ ^[A-Za-z0-9+/]{43}=$ ]] || { echo 'Invalid Sparkle public key' >&2; exit 1; }
fi
# The dist profile (Cargo.toml): LTO, no symbols, line tables in a dSYM.
binary="${CARGO_TARGET_DIR:-target}/dist/otter"
if [ -n "${MACOS_TARGET:-}" ]; then
  cargo build --profile dist --locked --target "$target"
  binary="${CARGO_TARGET_DIR:-target}/$target/dist/otter"
else
  cargo build --profile dist --locked
fi
lipo "$binary" -verify_arch "$arch"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=${RELEASE_OUT:-$PWD/dist-release}
mkdir -p "$out"
app="$out/Otter.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/"
# Kept beside the package, not in it: resolves the addresses a panic logs
# (`atos -o <dSYM> -l <base> <addresses>`) and crash reports, matched by UUID.
ditto -c -k --keepParent "$binary.dSYM/" "$out/dSYM-otter-$version-macos-$arch.zip"
cp LICENSE THIRD_PARTY.md "$app/Contents/Resources/"
cp -R assets/licenses "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Otter</string>
<key>CFBundleDisplayName</key><string>Otter</string>
<key>CFBundleIdentifier</key><string>com.iuxt.otter</string>
<key>CFBundleExecutable</key><string>otter</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSDocumentsFolderUsageDescription</key><string>Otter 将笔记保存在文稿中的 Otter 文件夹。</string>
</dict></plist>
PLIST
if [ -n "${OTTER_SPARKLE_DIR:-}" ]; then
  plist="$app/Contents/Info.plist"
  plutil -insert SUFeedURL -string "https://github.com/iuxt/otter/releases/latest/download/appcast-macos-$arch.xml" "$plist"
  plutil -insert SUPublicEDKey -string "$SPARKLE_PUBLIC_KEY" "$plist"
  for key in SUEnableAutomaticChecks SUAutomaticallyUpdate SUAllowsPackageUpdates SUSendProfileInfo; do
    plutil -insert "$key" -bool NO "$plist"
  done
  for key in SUVerifyUpdateBeforeExtraction SURequireSignedFeed SURequireFeedBundleIdentifier; do
    plutil -insert "$key" -bool YES "$plist"
  done
  plutil -insert SUSignedFeedFailureExpirationInterval -integer 0 "$plist"
  mkdir -p "$app/Contents/Frameworks"
  framework="$app/Contents/Frameworks/Sparkle.framework"
  ditto "$OTTER_SPARKLE_DIR/Sparkle.framework" "$framework"
  cp "$OTTER_SPARKLE_DIR/LICENSE" "$app/Contents/Resources/Sparkle-LICENSE"
  if [[ "$SIGNING_IDENTITY" != - && "$SIGNING_IDENTITY" != local ]]; then
    for part in XPCServices/Downloader.xpc XPCServices/Installer.xpc Autoupdate Updater.app; do
      codesign --force --options runtime --timestamp --preserve-metadata=entitlements --sign "$SIGNING_IDENTITY" "$framework/Versions/B/$part"
    done
    codesign --force --options runtime --timestamp --sign "$SIGNING_IDENTITY" "$framework"
  fi
  codesign --verify --deep --strict "$framework"
fi
scripts/macos-icon.sh "$app"
plutil -lint "$app/Contents/Info.plist"
case "$SIGNING_IDENTITY" in
  local) python3 scripts/sign-local-macos.py "$app" ;;
  -) codesign --force --sign - "$app" ;;
  *) codesign --force --options runtime --timestamp --sign "$SIGNING_IDENTITY" "$app" ;;
esac
codesign --verify --deep --strict --verbose=2 "$app"
suffix=
if [ "$SIGNING_IDENTITY" = - ] || [ "$SIGNING_IDENTITY" = local ]; then
  suffix=-unsigned
  echo "Unnotarized package: macOS may display a security warning."
else
  ditto -c -k --keepParent "$app" "$out/notarization.zip"
  notary_args=(--keychain-profile "$NOTARY_PROFILE")
  [ -z "${NOTARY_KEYCHAIN:-}" ] || notary_args+=(--keychain "$NOTARY_KEYCHAIN")
  xcrun notarytool submit "$out/notarization.zip" "${notary_args[@]}" --wait --output-format json > "$out/notarization.json"
  python3 - "$out/notarization.json" <<'PYTHON'
import json, sys
result = json.load(open(sys.argv[1]))
if result.get("status") != "Accepted":
    raise SystemExit("Notarization was not accepted; see " + sys.argv[1])
print("Notarization accepted:", result["id"])
PYTHON
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
  spctl --assess --type execute --verbose=2 "$app"
fi
archive="$out/otter-$version-macos-$arch$suffix.zip"
ditto -c -k --keepParent "$app" "$archive"
(cd "$out" && shasum -a 256 "$(basename "$archive")" > "$(basename "$archive").sha256")
printf 'Release artifact: %s\nDebug symbols (keep, do not publish): %s\n' "$archive" "$out/dSYM-otter-$version-macos-$arch.zip"
