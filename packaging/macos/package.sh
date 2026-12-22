#!/usr/bin/env bash
# Packages thunderdb for macOS: a universal .app (Apple Silicon and Intel) inside a .dmg.
# Used by the release workflow, and can be run by hand on a Mac:
#
#   packaging/macos/package.sh <arm64 binary> <x86_64 binary> dist
#
# The app is signed "ad hoc": Apple Silicon refuses to run unsigned code, and this is enough for
# it, but Gatekeeper still warns because it isn't notarized (that needs an Apple Developer
# account). With one, set CODESIGN_IDENTITY to the "Developer ID Application" certificate.
set -euo pipefail

app=ThunderDB
bin=thunderdb
category=public.app-category.developer-tools

arm=${1:?usage: package.sh <arm64 binary> <x86_64 binary> [out dir]}
intel=${2:?missing x86_64 binary}
out=${3:-dist}
identity=${CODESIGN_IDENTITY:--}

root=$(cd "$(dirname "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

bundle="$stage/dmg/$app.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
lipo -create "$arm" "$intel" -output "$bundle/Contents/MacOS/$bin"
chmod 755 "$bundle/Contents/MacOS/$bin"
cp "$root/assets/brand/icon.icns" "$bundle/Contents/Resources/icon.icns"
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$bundle/Contents/Resources/"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$app</string>
  <key>CFBundleDisplayName</key><string>$app</string>
  <key>CFBundleIdentifier</key><string>es.thundercode.$bin</string>
  <key>CFBundleExecutable</key><string>$bin</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>$category</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Copyright (c) 2026 Thundercode. MIT OR Apache-2.0</string>
</dict>
</plist>
PLIST
plutil -lint "$bundle/Contents/Info.plist"
options=(--force --sign "$identity")
[ "$identity" != - ] && options+=(--options runtime --timestamp)
codesign "${options[@]}" "$bundle"
codesign --verify --strict --verbose=2 "$bundle"

ln -s /Applications "$stage/dmg/Applications"
hdiutil create -quiet -volname "$app" -srcfolder "$stage/dmg" -fs HFS+ -format UDZO -ov "$out/$app-macos-universal.dmg"
ls -lh "$out/$app-macos-universal.dmg"
