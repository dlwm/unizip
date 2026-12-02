#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "$(uname -s)" != Darwin ]]; then
  echo "Use this cross-build script on macOS." >&2
  exit 1
fi
export PATH="$(brew --prefix llvm)/bin:$(brew --prefix lld)/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/windows-cross}"
tools="${XBUILD_CACHE_DIR:-$CARGO_TARGET_DIR}/tools"
export PATH="$tools/bin:$PATH"
for tool in docker cargo node npm llvm-rc lld-link makensis python3; do
  if ! command -v "$tool" >/dev/null; then
    echo "Missing Windows cross-build tool: $tool" >&2
    exit 1
  fi
done

target=x86_64-pc-windows-msvc
rustup target add "$target"
if ! command -v cargo-xwin >/dev/null; then
  cargo install --locked --version 0.23.1 --root "$tools" cargo-xwin
fi
legacy_cache="${XBUILD_CACHE_DIR:-$CARGO_TARGET_DIR}/xwin"
if [[ -z "${XWIN_CACHE_DIR:-}" && -f "$legacy_cache/windows-msvc-sysroot/DONE" ]]; then
  export XWIN_CACHE_DIR="$legacy_cache"
else
  export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/Library/Caches/unizip-xwin}"
fi
if [[ -z "${XWIN_MSVC_SYSROOT_DOWNLOAD_URL:-}" ]]; then
  python3 scripts/prepare-xwin-cache.py "$XWIN_CACHE_DIR"
fi
export XWIN_CROSS_COMPILER=clang
export CARGO_INCREMENTAL=0

download_cache="${UNIZIP_SOURCE_CACHE:-$PWD/.engine/downloads}"
destination="${UNIZIP_DIST_DIR:-$PWD/dist/windows-x64}"
mkdir -p "$download_cache" .engine/runtime/licenses "$destination"
staging="$(mktemp -d "$PWD/.engine/.windows.XXXXXXXX")"
trap 'rm -rf "$staging"' EXIT
docker buildx build --file packaging/windows/Dockerfile --build-context "engine-downloads=$download_cache" \
  --output "type=local,dest=$staging" .
copy_if_changed() {
  if ! cmp -s "$1" "$2"; then cp "$1" "$2"; fi
}
for library in archive.dll unizip7.dll UniZipExplorer.dll; do
  file -b "$staging/$library" | grep -Eq 'PE32\+ .*x86-64.*Windows'
  copy_if_changed "$staging/$library" ".engine/runtime/$library"
done
for license in "$staging/licenses/"*.txt; do
  copy_if_changed "$license" ".engine/runtime/licenses/${license##*/}"
done

python3 scripts/explorer-package.py x64
npm exec --yes --package=@tauri-apps/cli@2.12.6 -- tauri build --ci --runner cargo-xwin \
  --target "$target" --bundles nsis --config '{"bundle":{"windows":{"bundleVCRuntime":false}}}' -- --locked
version="$(node -p "require('./tauri.conf.json').version")"
installer="UniZip_${version}_x64-setup.exe"
cp "$CARGO_TARGET_DIR/$target/release/bundle/nsis/$installer" "$staging/$installer"
python3 scripts/verify-package-engines.py windows-x64 "$staging/$installer" .engine/runtime
mv -f "$staging/$installer" "$destination/$installer"
mkdir -p "$destination/current"
current_stage="$(mktemp -d "$destination/current/.publish.XXXXXXXX")"
trap 'rm -rf "$staging" "$current_stage"' EXIT
ln "$destination/$installer" "$current_stage/setup.exe" || cp "$destination/$installer" "$current_stage/setup.exe"
mv -f "$current_stage/setup.exe" "$destination/current/UniZip_x64-setup.exe"
printf '%s\n' "$destination/$installer"
