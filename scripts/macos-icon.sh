#!/bin/bash
# Run after writing Info.plist and before signing the app.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
app=$(cd "${1:?expected a macOS application bundle}" && pwd)
resources="$app/Contents/Resources"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The macOS 26 SDK added Icon Composer documents. actool also emits the
# backwards-compatible ICNS and catalog renditions for our macOS 13 target.
sdk=$(xcrun --sdk macosx --show-sdk-version)
if [[ "${sdk%%.*}" -ge 26 ]] && xcrun --find actool >/dev/null 2>&1; then
  xcrun actool "$root/tools/branding/AppIcon.icon" --compile "$resources" \
    --platform macosx --target-device mac --minimum-deployment-target 13.0 \
    --app-icon AppIcon --output-partial-info-plist "$tmp/icon.plist" \
    --output-format human-readable-text --warnings --errors
  plutil -insert CFBundleIconName -string AppIcon "$app/Contents/Info.plist"
else
  # Older Xcode or Command Line Tools only. Keep the regular macOS icon.
  icons="$tmp/AppIcon.iconset"
  mkdir -p "$icons"
  for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z "$size" "$size" "$root/assets/branding/app-icon.png" --out "$icons/icon_${size}x${size}.png" >/dev/null
    sips -z "$double" "$double" "$root/assets/branding/app-icon.png" --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$icons" -o "$resources/AppIcon.icns"
fi
