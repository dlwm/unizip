# Build UniZip from source

[简体中文](build.zh-CN.md) · [README](../README.md)

Run the commands below from the repository root. The desktop app uses Rust and Tauri. The interface is in `ui/`, native bindings are in `native/`, and system integration resources are in `packaging/`.

## macOS

Install Rust, the Xcode Command Line Tools, and Python 3. These commands build the app and DMG for the current Mac architecture.

```sh
brew install cmake ninja xz zstd lz4 sevenzip
scripts/prepare-engines.sh
scripts/package-macos.sh
```

Builds are written to `dist/`. The first build downloads and checks the archive engine sources. Later builds reuse `.engine/`.

## Windows

To cross-build the x64 installer on a Mac, start Docker Desktop. Install Rust, Node.js, Python 3, and the Homebrew packages `llvm`, `lld`, `nsis`, and `sevenzip`.

```sh
bash scripts/package-windows-cross.sh
```

The installer is written to `dist/windows-x64/`. If you have xbuild, you can also run `xbuild package . --target windows`. The corresponding macOS target is `macos`.

To build on Windows, use Visual Studio Developer PowerShell, Rust, CMake, Python 3, Node.js, 7-Zip, and vcpkg.

```powershell
& "$env:VCPKG_ROOT/vcpkg.exe" install --triplet x64-windows-static-md zlib bzip2 liblzma zstd lz4 libxml2
./scripts/package-windows.ps1 -VcpkgRoot $env:VCPKG_ROOT
```

The installer is written to `target/release/bundle/nsis/`. The Windows 11 context menu uses the signed MSIX included in the installer. The extension and its public certificate are under `packaging/windows/`.

## Linux

Use Docker Buildx to build the Debian package. The build installs the package and runs a smoke test in the image.

```sh
docker buildx build --platform linux/amd64 --target artifact --output type=local,dest=dist/linux .
```

For ARM64, use `--platform linux/arm64`.

## Tests

After preparing the engines, run the Rust tests. On macOS, the smoke test uses the packaged app to create, list, test, and extract archives.

```sh
cargo test --locked
python3 tests/smoke.py dist/UniZip.app/Contents/MacOS/unizip
node tests/locales.mjs
```

## Translations

The app and native dialogs share `ui/locales/catalog.js`. English is the fallback for entries missing in another translation. Simplified Chinese is the source locale. Wrap new dynamic interface text in `t()` and keep placeholders such as `{0}` intact in each translation. Add the English entry when introducing new interface text. For native dialogs, use `localization::text_for()` or `localization::text()`. Readme translations are in `docs/readme/`.

The context-menu consent shown by NSIS and MSI uses the Windows display language. Finder Quick Actions use the macOS language. UniZip writes each translated title to the workflow's `ServicesMenu.strings` while keeping its original name and service key, so existing registrations can be updated in place.

To check the interface, select a language under **Settings → Appearance → Language** and open an archive with a non-ASCII filename. Also check a narrow window and the right-to-left layout when changing Arabic strings.
