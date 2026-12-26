#!/bin/bash
# Packs the app that `tauri build --bundles app` made into target/release/MacSweep-AI-<version>-arm64.dmg.
# assets/dmg.DS_Store holds the window size and the places of the icons, so this needs no Finder.
set -euo pipefail
cd "$(dirname "$0")/.."
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
app="target/release/bundle/macos/MacSweep AI.app"
dmg="target/release/MacSweep-AI-$version-arm64.dmg"

work="$(mktemp -d)"
volume="$work/volume"
mkdir "$volume"
trap 'hdiutil detach "$volume" -quiet 2>/dev/null || true; rm -rf "$work"' EXIT

hdiutil create "$work/rw.dmg" -size 100m -fs HFS+ -volname "MacSweep AI" -quiet
hdiutil attach "$work/rw.dmg" -nobrowse -noautoopen -quiet -mountpoint "$volume"
ditto "$app" "$volume/MacSweep AI.app"
ln -s /Applications "$volume/Applications"
cp LICENSE "$volume/LICENSE"
cp assets/dmg.DS_Store "$volume/.DS_Store"
cp icons/icon.icns "$volume/.VolumeIcon.icns"
xcrun SetFile -a C "$volume" # use .VolumeIcon.icns
hdiutil detach "$volume" -quiet
hdiutil convert "$work/rw.dmg" -format UDZO -imagekey zlib-level=9 -ov -o "$dmg" -quiet

# What a user gets out of it.
hdiutil verify "$dmg" -quiet
hdiutil attach "$dmg" -readonly -nobrowse -noautoopen -quiet -mountpoint "$volume"
codesign --verify --deep --strict "$volume/MacSweep AI.app"
[ "$(plutil -extract CFBundleShortVersionString raw "$volume/MacSweep AI.app/Contents/Info.plist")" = "$version" ]
[ "$(lipo -archs "$volume/MacSweep AI.app/Contents/MacOS/macsweep-rs")" = arm64 ]
cmp LICENSE "$volume/LICENSE"
shasum -a 256 "$dmg"
