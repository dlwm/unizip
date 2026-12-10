# 从源码构建


[English](build.md) · [简体中文 README](readme/README.zh-CN.md)
以下命令均从仓库根目录执行。UniZip 使用 Rust 和 Tauri，前端位于 `ui/`，原生接口位于 `native/`，系统集成资源位于 `packaging/`。

## macOS

安装 Rust、Xcode Command Line Tools、Python 3 和构建工具，然后生成当前 Mac 架构的应用与 DMG。

```sh
brew install cmake ninja xz zstd lz4 sevenzip
scripts/prepare-engines.sh
scripts/package-macos.sh
```

成品位于 `dist/`。首次构建会下载并校验压缩引擎源码，后续构建复用 `.engine/`。

## Windows

在 Mac 上交叉构建 x64 安装器，需要已启动的 Docker Desktop、Rust、Node.js、Python 3，以及 Homebrew 的 `llvm`、`lld`、`nsis` 和 `sevenzip`。

```sh
bash scripts/package-windows-cross.sh
```

输出位于 `dist/windows-x64/`。已安装 xbuild 时，也可以运行 `xbuild package . --target windows`。macOS 对应的目标是 `macos`。

在 Windows 上原生构建时，使用 Visual Studio Developer PowerShell、Rust、CMake、Python 3、Node.js、7-Zip 和 vcpkg。以下命令用于 x64。

```powershell
& "$env:VCPKG_ROOT/vcpkg.exe" install --triplet x64-windows-static-md zlib bzip2 liblzma zstd lz4 libxml2
./scripts/package-windows.ps1 -VcpkgRoot $env:VCPKG_ROOT
```

安装器位于 `target/release/bundle/nsis/`。Windows 11 菜单使用随包签名的 MSIX。测试证书可在「设置 → 右键菜单」中查看。扩展和公钥证书位于 `packaging/windows/`，是安装器的构建输入。

## Linux

使用 Docker Buildx 构建 Debian 软件包。镜像构建期间会安装成品并运行冒烟测试。

```sh
docker buildx build --platform linux/amd64 --target artifact --output type=local,dest=dist/linux .
```

ARM64 使用 `--platform linux/arm64`。

## 测试

准备引擎后运行 Rust 测试。macOS 上可再用打包后的应用检查创建、列出、校验和解压流程。

```sh
cargo test --locked
python3 tests/smoke.py dist/UniZip.app/Contents/MacOS/unizip
```


## 翻译

界面、安装时的右键菜单授权提示和访达快速操作共用 `ui/locales/catalog.js`。Windows 安装器提示跟随 Windows 显示语言，访达快速操作跟随 macOS 语言。升级时，UniZip 为已授权的快速操作添加 `ServicesMenu.strings`，保留原来的操作名称标识和工作流路径。

修改译文后运行 `node tests/locales.mjs`，检查语言覆盖范围、占位符以及 README 链接。
