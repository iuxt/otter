#!/bin/zsh
# Build, sign, notarize and package Otter as a .dmg for distribution.
#
#   scripts/package.sh [expected-version]
#
# Needs a "Developer ID Application" certificate in the keychain and a
# notarytool keychain profile. Create the profile once:
#
#   xcrun notarytool store-credentials otter \
#     --apple-id <你的 Apple ID> --team-id <Team ID> --password <App 专用密码>
#
# Environment:
#   CODESIGN_ID    证书名，默认自动取钥匙串里的第一个 "Developer ID Application"
#   NOTARY_PROFILE notarytool 的 profile 名，默认 otter
#   BUNDLE_ID      bundle identifier，默认 com.iuxt.otter（发布前改成你自己的反向域名）
set -e
cd "$(dirname "$0")/.."
bundle_id=${BUNDLE_ID:-com.iuxt.otter}
profile=${NOTARY_PROFILE:-otter}
sign_id=${CODESIGN_ID:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application:.*\)"/\1/p' | head -1)}
[ -n "$sign_id" ] || {
  echo "package.sh: 钥匙串里没有 Developer ID Application 证书。" >&2
  echo "  Apple Developer Program 会员可以在 developer.apple.com 申请，导入后用 security find-identity 确认。" >&2
  exit 1
}

echo "== 编译"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
version=$(python3 scripts/package_binary.py "$stage" --expect "${1:-}")
out=dist
app="$out/Otter.app"
dmg="$out/Otter-$version.dmg"

echo "== 组装 $app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp LICENSE THIRD_PARTY.md "$app/Contents/Resources/"
cp -R assets/licenses "$app/Contents/Resources/"
cp "$stage/otter" "$app/Contents/MacOS/otter"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Otter</string>
  <key>CFBundleDisplayName</key><string>Otter</string>
  <key>CFBundleIdentifier</key><string>$bundle_id</string>
  <key>CFBundleExecutable</key><string>otter</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSDocumentsFolderUsageDescription</key><string>Otter 把文档库放在「文稿」里的 Otter 文件夹。</string>
</dict></plist>
PLIST
scripts/macos-icon.sh "$app"

echo "== 签名（hardened runtime + 时间戳）"
codesign --force --options runtime --timestamp --sign "$sign_id" "$app"
codesign --verify --strict --verbose=2 "$app"

echo "== 打包 $dmg"
SIGNING_IDENTITY="$sign_id" NOTARY_PROFILE="$profile" python3 scripts/dmg.py "$app" "$dmg" "$version"

echo "== 验收"
spctl -a -vvv -t install "$dmg" || true
codesign -dv --verbose=4 "$app" 2>&1 | grep -E "Identifier|Authority|TeamIdentifier|flags"
echo
echo "好了：$dmg（$(du -h "$dmg" | cut -f1)）"
