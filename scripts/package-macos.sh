#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

for library in libarchive.dylib unizip7.dylib; do
  if [[ ! -f ".engine/runtime/$library" ]]; then
    echo "Run scripts/prepare-engines.sh first." >&2
    exit 1
  fi
done
echo "::xbuild-progress:: 编译桌面程序"
cargo build --locked --release --features custom-protocol "$@"
echo "::xbuild-progress:: 组装 App"
binary="${CARGO_TARGET_DIR:-target}/release/unizip"
[[ -x "$binary" ]]
destination="${UNIZIP_DIST_DIR:-$PWD/dist}"
mkdir -p "$destination"
build="$(mktemp -d "$destination/.build.XXXXXX")"
trap 'rm -rf "$build"' EXIT
image_root="$build/image"
bundle="$image_root/UniZip.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$binary" "$bundle/Contents/MacOS/unizip"
cp .engine/runtime/{libarchive,unizip7}.dylib "$bundle/Contents/Resources/"
cp -R .engine/runtime/licenses "$bundle/Contents/Resources/"
cp LICENSE "$bundle/Contents/Resources/licenses/UniZip.txt"
cp icons/icon.icns "$bundle/Contents/Resources/"
version="$(python3 - "$bundle/Contents/Info.plist" <<'PY'
import json
import plistlib
import sys
from pathlib import Path

cfg = json.loads(Path("tauri.conf.json").read_text())
contents = {
    "CFBundleIdentifier": cfg["identifier"], "CFBundleName": "UniZip",
    "CFBundleDisplayName": "UniZip", "CFBundleExecutable": "unizip",
    "CFBundlePackageType": "APPL", "CFBundleShortVersionString": cfg["version"],
    "CFBundleVersion": cfg["version"], "CFBundleIconFile": "icon.icns",
    "LSApplicationCategoryType": "public.app-category.utilities",
    "NSHighResolutionCapable": True,
}
# Share Finder document types with the Tauri bundler.
with open("Info.plist", "rb") as metadata:
    contents.update(plistlib.load(metadata))
with open(sys.argv[1], "wb") as output:
    plistlib.dump(contents, output)
print(cfg["version"])
PY
)"
echo "::xbuild-progress:: 签名并核验 App"
for library in "$bundle/Contents/Resources/"*.dylib; do
  codesign --force --sign - "$library"
done
codesign --force --sign - "$bundle"
codesign --verify --deep --strict "$bundle"

ln -s /Applications "$image_root/Applications"
dmg="UniZip-${version}-macOS-$(uname -m).dmg"
echo "::xbuild-progress:: 制作 DMG"
hdiutil create -quiet -volname UniZip -fs HFS+ -format UDZO -srcfolder "$image_root" "$build/$dmg"
echo "::xbuild-progress:: 校验磁盘镜像"
hdiutil verify "$build/$dmg"
python3 scripts/verify-package-engines.py "macos-$(uname -m)" "$build/$dmg" "$bundle/Contents/Resources"

if [[ -e "$destination/UniZip.app" ]]; then
  backup="$(mktemp -d "$destination/.previous.XXXXXX")"
  mv "$destination/UniZip.app" "$backup/"
  if ! mv "$bundle" "$destination/UniZip.app"; then
    mv "$backup/UniZip.app" "$destination/UniZip.app"
    exit 1
  fi
  rm -rf "$backup"
else
  mv "$bundle" "$destination/UniZip.app"
fi
mv -f "$build/$dmg" "$destination/$dmg"
mkdir -p "$destination/current"
ln "$destination/$dmg" "$build/current.dmg" || cp "$destination/$dmg" "$build/current.dmg"
mv -f "$build/current.dmg" "$destination/current/UniZip-macOS.dmg"
printf '%s\n' "$destination/$dmg"
