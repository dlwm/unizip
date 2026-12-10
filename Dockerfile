# Debian 12 keeps the build on glibc 2.36 and WebKitGTK 4.1.
FROM rust:1.100-slim-bookworm AS build
ARG UNIZIP_JOBS=4
ENV CARGO_BUILD_JOBS=$UNIZIP_JOBS UNIZIP_JOBS=$UNIZIP_JOBS CARGO_PROFILE_RELEASE_DEBUG=0

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential ca-certificates cmake curl ninja-build nodejs npm pkg-config python3 \
    zlib1g-dev libbz2-dev liblzma-dev libzstd-dev liblz4-dev libssl-dev libxml2-dev libacl1-dev \
    libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libayatana-appindicator3-dev librsvg2-dev \
    libdbus-1-dev \
    && rm -rf /var/lib/apt/lists/*

RUN npm install --global --no-audit --no-fund @tauri-apps/cli@2.12.6 \
    && npm cache clean --force

WORKDIR /work
COPY native/ native/
COPY scripts/ scripts/
RUN scripts/prepare-engines.sh

COPY LICENSE Cargo.toml Cargo.lock build.rs tauri.conf.json tauri.linux.conf.json ./
COPY capabilities/ capabilities/
COPY icons/ icons/
COPY packaging/ packaging/
COPY src/ src/
COPY ui/ ui/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/work/target \
    tauri build --bundles deb -- --locked \
    && mkdir -p /artifact/fixtures \
    && version="$(node -p 'require("./tauri.conf.json").version')" \
    && cp "target/release/bundle/deb/UniZip_${version}_$(dpkg --print-architecture).deb" /artifact/ \
    && cp .engine/source/libarchive/test/test_read_format_rar?_encrypted_filenames.rar.uu \
          .engine/source/libarchive/test/test_read_format_rar5_multiarchive.part*.rar.uu /artifact/fixtures/

FROM debian:bookworm-slim AS installed-test
COPY --from=build /artifact/*.deb /artifact/
COPY --from=build /artifact/fixtures/ /verify/.engine/source/libarchive/test/
COPY tests/smoke.py /verify/tests/smoke.py
RUN apt-get update \
    && apt-get install -y --no-install-recommends /artifact/*.deb python3 p7zip-full desktop-file-utils shared-mime-info libglib2.0-bin \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home unizip-test \
    && package="$(dpkg-deb --field /artifact/*.deb Package)" \
    && desktop_file="$(dpkg -L "$package" | sed -n '/^\/usr\/share\/applications\/.*\.desktop$/p')" \
    && desktop-file-validate "$desktop_file" \
    && grep -q '^Exec=unizip %f$' "$desktop_file" \
    && ! grep -q '^MimeType=' "$desktop_file" \
    && test ! -e /usr/share/applications/unizip-extract.desktop
USER unizip-test
RUN ! gio mime application/zip | grep -iq unizip \
    && python3 /verify/tests/smoke.py /usr/bin/unizip

FROM scratch AS artifact
COPY --from=installed-test /artifact/*.deb /
