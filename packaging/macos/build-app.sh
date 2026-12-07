#!/usr/bin/env bash
# Builds "Ember Code.app" (and, with --dmg, a disk image) from a release binary.
#
#   packaging/macos/build-app.sh target/release/ember dist [--dmg]
#
# Runs on macOS (needs iconutil, plutil, codesign and, for --dmg, hdiutil).
# The app is signed ad hoc (`codesign -s -`), which Apple Silicon requires to run
# it at all. It is not notarised: until it is signed with a Developer ID,
# Gatekeeper asks before the first launch (right-click → Open).
set -euo pipefail

exe=${1:?usage: build-app.sh <ember binary> <out dir> [--dmg]}
out=${2:?usage: build-app.sh <ember binary> <out dir> [--dmg]}
dmg=${3:-}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)

app="$out/Ember Code.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$exe" "$app/Contents/MacOS/ember"
chmod +x "$app/Contents/MacOS/ember"
sed "s/__VERSION__/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

# The icon: an .iconset of the rendered PNGs, packed by iconutil.
iconset=$(mktemp -d)/ember.iconset
mkdir -p "$iconset"
png="$root/packaging/icons/png"
for size in 16 32 128 256 512; do
  cp "$png/ember-$size.png" "$iconset/icon_${size}x${size}.png"
  cp "$png/ember-$((size * 2)).png" "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/ember.icns"

codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "$app"

if [ "$dmg" = "--dmg" ]; then
  image="$out/Ember-Code-$version-macos-$(uname -m).dmg"
  rm -f "$image"
  stage=$(mktemp -d)
  cp -R "$app" "$stage/"
  ln -s /Applications "$stage/Applications"
  hdiutil create -volname "Ember Code" -srcfolder "$stage" -ov -format UDZO "$image" >/dev/null
  echo "$image"
fi
