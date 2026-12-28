#!/bin/zsh
# Replace the running hand-test build (dist-preview) with target/release. It
# runs as dist-preview/Otter Preview.app (so it is never mistaken for the installed app) on the
# saved preview library, or ~/Documents/Otter.
# Only this checkout's own binaries are stopped:
# pkill matches this checkout's absolute path. Log: /tmp/otter-preview.log
set -e
cd "$(dirname "$0")/.."
preview_library="${OTTER_HOME:-$(cat dist-preview/otter-library-path 2>/dev/null || printf '%s' "$HOME/Documents/Otter")}"
# An empty path would put the library in the current directory.
[ -n "$preview_library" ] || { echo "preview.sh: no preview library" >&2; exit 1; }
export OTTER_HOME="$preview_library"
python3 scripts/sign-local-macos.py --check-identity
app="$PWD/dist-preview/Otter Preview.app"
bin="$app/Contents/MacOS/otter"
pkill -f "^$bin" || true
sleep 1
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp -R assets/licenses "$app/Contents/Resources/"
cp assets/branding/app-icon-dev.png "$app/Contents/Resources/app-icon.png"
icon_tmp=$(mktemp -d)
iconset="$icon_tmp/app-icon.iconset"
mkdir -p "$iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/branding/app-icon-dev.png --out "$iconset/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/branding/app-icon-dev.png --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/app-icon.icns"
rm -rf "$icon_tmp"
rm -f "$bin.bin" # Old previews used a shell launcher and a separate binary.
cp target/release/otter "$bin"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Otter Preview</string>
  <key>CFBundleDisplayName</key><string>Otter Preview</string>
  <key>CFBundleIdentifier</key><string>com.iuxt.otter.preview</string>
  <key>CFBundleExecutable</key><string>otter</string>
  <key>CFBundleIconFile</key><string>app-icon.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSDocumentsFolderUsageDescription</key><string>Otter 把文档库放在「文稿」里的 Otter 文件夹。</string>
</dict></plist>
PLIST
# Finder launches must use the same library, with the signed Mach-O as the main executable.
plutil -insert LSEnvironment -dictionary "$app/Contents/Info.plist"
plutil -insert LSEnvironment.OTTER_HOME -string "$preview_library" "$app/Contents/Info.plist"
python3 scripts/sign-local-macos.py "$app"
# The Dock and Finder cache a bundle's icon by path: tell them it changed.
touch "$app"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app" 2>/dev/null || true
(OTTER_HOME="$OTTER_HOME" nohup "$bin" >/tmp/otter-preview.log 2>&1 &)
sleep 2; pgrep -fl "^$bin"
