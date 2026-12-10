FROM debian:trixie-slim AS cross
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git cmake ninja-build make g++ pkg-config python3 \
    tar zip unzip xz-utils g++-mingw-w64-x86-64-posix \
    && rm -rf /var/lib/apt/lists/*

ENV VCPKG_ROOT=/opt/vcpkg VCPKG_FORCE_SYSTEM_BINARIES=1
RUN git init "$VCPKG_ROOT" \
    && git -C "$VCPKG_ROOT" fetch --depth=1 https://github.com/microsoft/vcpkg.git bbce5bf199a8c7d91822219515cb6c937ad98e39 \
    && git -C "$VCPKG_ROOT" checkout --detach FETCH_HEAD \
    && "$VCPKG_ROOT/bootstrap-vcpkg.sh" -disableMetrics
RUN --mount=type=cache,target=/opt/vcpkg/downloads \
    "$VCPKG_ROOT/vcpkg" install --triplet x64-mingw-static zlib bzip2 liblzma zstd lz4 libxml2

WORKDIR /work
COPY native/ native/
COPY scripts/patch-engine.py scripts/seven-makefile.py scripts/prepare-engines.sh scripts/
RUN --mount=type=bind,from=engine-downloads,target=/source-cache \
    --mount=type=cache,target=/engine-cache \
    for archive in /source-cache/*.tar.gz; do \
      if [ -f "$archive" ]; then cp -n "$archive" /engine-cache/; fi; \
    done \
    && UNIZIP_SOURCE_CACHE=/engine-cache UNIZIP_ENGINE_PLATFORM=WindowsCross bash scripts/prepare-engines.sh

COPY packaging/windows/explorer.cpp packaging/windows/explorer-locales.inc packaging/windows/extensions.txt packaging/windows/
COPY scripts/explorer-package.py scripts/
RUN python3 scripts/explorer-package.py --extension-header packaging/windows/archive_extensions.inc
RUN x86_64-w64-mingw32-g++ -std=c++17 -O2 -shared -static -s packaging/windows/explorer.cpp -o .engine/runtime/UniZipExplorer.dll -lshlwapi -lshell32 -lole32 -luuid

FROM scratch
COPY --from=cross /work/.engine/runtime/ /
