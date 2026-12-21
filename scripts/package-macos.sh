#!/bin/bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
    echo "Build the Rowlark macOS installer on Apple Silicon." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --locked --release --target-dir "$root/target"
version="$(sed -nE 's/^version = "([^"]+)"$/\1/p' Cargo.toml)"
bundle="$root/target/release/bundle"
staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
app="$staging/Rowlark.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$bundle/dmg" "$bundle/macos"
install -m 755 target/release/rowlark "$app/Contents/MacOS/rowlark"
cp assets/Rowlark.icns "$app/Contents/Resources/"
cp assets/LUCIDE-LICENSE "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Rowlark</string>
  <key>CFBundleDisplayName</key><string>Rowlark</string>
  <key>CFBundleIdentifier</key><string>dev.rowlark.desktop</string>
  <key>CFBundleExecutable</key><string>rowlark</string>
  <key>CFBundleIconFile</key><string>Rowlark.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign "${APPLE_SIGNING_IDENTITY:--}" "$app"
codesign --verify --strict "$app"
ln -s /Applications "$staging/Applications"
dmg="$bundle/dmg/Rowlark_${version}_aarch64.dmg"
image="$staging/../$(basename "$staging").dmg"
trap 'rm -f "$image"; rm -rf "$staging"' EXIT
hdiutil create -quiet -volname Rowlark -srcfolder "$staging" -format UDZO "$image"
hdiutil verify "$image"
mv -f "$image" "$dmg"
ditto "$app" "$bundle/macos/Rowlark.app"
echo "$dmg"
