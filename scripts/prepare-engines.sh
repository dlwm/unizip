#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
engine="$PWD/.engine"
cache="${UNIZIP_SOURCE_CACHE:-$engine/downloads}"
jobs="${UNIZIP_JOBS:-8}"
mkdir -p "$cache" "$engine/runtime/licenses" "$engine/source" "$engine/7zip"

download() {
  local name="$1" url="$2" digest="$3" output="$cache/$1"
  printf '::xbuild-progress:: 准备 %s\n' "$name"
  if [[ ! -f "$output" ]]; then
    printf '下载 %s · 单次超时 180 秒，最多重试 3 次\n' "$name"
    curl -fL --retry 3 --max-time 180 "$url" -o "$output.partial" 2>&1 |
      python3 -uc '
import sys, time
sys.stdin.reconfigure(newline=None)
last = -10
for line in sys.stdin:
    fields = line.split()
    if not fields:
        continue
    if len(fields) >= 12 and fields[0].isdigit() and fields[2].isdigit():
        now = time.monotonic()
        if now - last >= 5 or fields[2] == "100":
            progress = "[" + fields[2] + "%] " if fields[1] != "0" else ""
            print(progress + "下载 " + sys.argv[1] + " · 已接收 " + fields[3] + "B")
            last = now
    elif fields[0] not in ("%", "Dload"):
        print(line.rstrip())
' "$name"
    mv "$output.partial" "$output"
  fi
  printf '校验 %s\n' "$name"
  local actual
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$output" | cut -d ' ' -f 1)"
  else
    actual="$(shasum -a 256 "$output" | cut -d ' ' -f 1)"
  fi
  if [[ "$actual" != "$digest" ]]; then
    echo "Checksum mismatch: $name" >&2
    exit 1
  fi
}

download libarchive-3.8.11.tar.gz \
  https://codeload.github.com/libarchive/libarchive/tar.gz/refs/tags/v3.8.11 \
  6e9560b2e0659ff688c5efb7717a68bb06b28ef65a69addcd6c424eaf9c319b1
download 7zip-26.06.tar.gz \
  https://codeload.github.com/ip7z/7zip/tar.gz/refs/tags/26.06 \
  63bbf0ede83e4286ec8a2905ed732a12acc36dd4771984d870b054240ce761fa

echo '::xbuild-progress:: 解包并修补源码'
if [[ ! -f "$engine/source/.unizip-3.8.11" ]]; then
  tar -xf "$cache/libarchive-3.8.11.tar.gz" --strip-components 1 -C "$engine/source"
  touch "$engine/source/.unizip-3.8.11"
fi
if [[ ! -f "$engine/7zip/.unizip-26.06" ]]; then
  tar -xf "$cache/7zip-26.06.tar.gz" --strip-components 1 -C "$engine/7zip"
  touch "$engine/7zip/.unizip-26.06"
fi
python3 scripts/patch-engine.py "$engine/source"
python3 scripts/seven-makefile.py "$engine/7zip"

archive_options=(
  -DCMAKE_BUILD_TYPE=Release -DENABLE_TEST=OFF -DENABLE_TAR=OFF
  -DENABLE_CPIO=OFF -DENABLE_CAT=OFF -DENABLE_UNZIP=OFF -DENABLE_LZO=OFF
  -DENABLE_LIBB2=OFF -DENABLE_PCREPOSIX=OFF -DENABLE_ZLIB=ON -DENABLE_BZip2=ON
  -DENABLE_LZMA=ON -DENABLE_ZSTD=ON -DENABLE_LZ4=ON
)
platform="${UNIZIP_ENGINE_PLATFORM:-$(uname -s)}"
build_arch="$(uname -m)"
case "$platform" in
  Darwin)
    xz="$(brew --prefix xz)"
    zstd="$(brew --prefix zstd)"
    lz4="$(brew --prefix lz4)"
    archive_options+=(
      -DENABLE_OPENSSL=OFF "-DLIBLZMA_LIBRARY_RELEASE=$xz/lib/liblzma.a"
      "-DLIBLZMA_INCLUDE_DIR=$xz/include" "-DZSTD_LIBRARY=$zstd/lib/libzstd.a"
      "-DZSTD_INCLUDE_DIR=$zstd/include" "-DLZ4_LIBRARY=$lz4/lib/liblz4.a"
      "-DLZ4_INCLUDE_DIR=$lz4/include"
    )
    archive_library=libarchive.dylib
    seven_library=unizip7.dylib
    compilers=(CC=clang CXX=clang++ USE_CLANG=1)
    ;;
  Linux)
    archive_options+=(-DENABLE_OPENSSL=ON)
    archive_library=libarchive.so.13
    seven_library=unizip7.so
    compilers=(CC=cc CXX=c++)
    ;;
  WindowsCross)
    # Some upstream CMake files name Windows import libraries using MSVC spellings.
    imports="$engine/mingw-imports"
    mkdir -p "$imports"
    ln -sf "$(x86_64-w64-mingw32-gcc -print-file-name=libbcrypt.a)" "$imports/libBcrypt.a"
    ln -sf "$(x86_64-w64-mingw32-gcc -print-file-name=libws2_32.a)" "$imports/libws2_32.lib.a"
    archive_options+=(
      "-DCMAKE_TOOLCHAIN_FILE=${VCPKG_ROOT:?}/scripts/buildsystems/vcpkg.cmake"
      -DVCPKG_TARGET_TRIPLET=x64-mingw-static
      "-DVCPKG_INSTALLED_DIR=$VCPKG_ROOT/installed"
      -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=x86_64
      -DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc
      -DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++
      -DCMAKE_RC_COMPILER=x86_64-w64-mingw32-windres
      "-DCMAKE_RUNTIME_OUTPUT_DIRECTORY=$engine/windows"
      "-DCMAKE_SHARED_LINKER_FLAGS=-static -L$imports"
      "-DCMAKE_EXE_LINKER_FLAGS=-L$imports"
      -DVCPKG_APPLOCAL_DEPS=OFF
      -DENABLE_OPENSSL=OFF -DENABLE_CNG=ON
    )
    archive_library=archive.dll
    seven_library=unizip7.dll
    build_arch=x86_64
    compilers=(
      CC=x86_64-w64-mingw32-gcc CXX=x86_64-w64-mingw32-g++
      IS_MINGW=1 MSYSTEM=MINGW64 SYS_OBJS=
      'LDFLAGS=-shared ../../Archive/Archive2.def -static'
    )
    ;;
  *)
    echo "Use scripts/prepare-engines.ps1 on Windows." >&2
    exit 1
    ;;
esac
case "$build_arch" in
  arm64|aarch64) arch=IS_ARM64=1 ;;
  x86_64|amd64) arch=IS_X64=1 ;;
  *) echo "Only 64-bit ARM and x86 builds are configured." >&2; exit 1 ;;
esac

echo '::xbuild-progress:: 配置 libarchive'
cmake -S "$engine/source" -B "$engine/build" -G Ninja "${archive_options[@]}"
echo '::xbuild-progress:: 编译 libarchive'
cmake --build "$engine/build" --target archive --parallel "$jobs"
bundle="$engine/7zip/CPP/7zip/Bundles/Format7zF"
echo '::xbuild-progress:: 编译 7-Zip 引擎'
make -C "$bundle" -f unizip.gcc -j "$jobs" UNIZIP_BRIDGE="$PWD/native" \
  "${compilers[@]}" "$arch" 'CFLAGS_WARN_WALL=-Wall -Wextra'
echo '::xbuild-progress:: 整理引擎与许可证'
if [[ "$platform" == WindowsCross ]]; then
  dlls=("$engine/windows/"libarchive*.dll)
  [[ ${#dlls[@]} == 1 && -f "${dlls[0]}" ]]
  cp "${dlls[0]}" "$engine/runtime/$archive_library"
  cp "$bundle/_o/7z.dll" "$engine/runtime/$seven_library"
  for license in "$VCPKG_ROOT/installed/x64-mingw-static/share/"*/copyright; do
    dependency="$(basename "$(dirname "$license")")"
    cp "$license" "$engine/runtime/licenses/$dependency.txt"
  done
else
  cp -L "$engine/build/libarchive/$archive_library" "$engine/runtime/$archive_library"
  cp "$bundle/_o/7z.so" "$engine/runtime/$seven_library"
fi
cp "$engine/source/COPYING" "$engine/runtime/licenses/libarchive.txt"
cp "$engine/7zip/DOC/License.txt" "$engine/runtime/licenses/7zip.txt"
cp "$engine/7zip/DOC/copying.txt" "$engine/runtime/licenses/LGPL-2.1.txt"
cp "$engine/7zip/DOC/unRarLicense.txt" "$engine/runtime/licenses/unRAR.txt"
