# UniZip

[English · 其他语言](../../README.md)

UniZip 是一款桌面压缩工具，可以浏览压缩包、解压所选文件，也可以把多个文件或文件夹打成一个包。

**[下载最新版本](https://github.com/dlwm/unizip/releases/latest)** · macOS（Apple Silicon）和 Windows（x64）。Linux 用户可从源码构建 Debian 软件包。

## 常用功能

- 打开 ZIP、RAR、7z、TAR 等归档。遇到旧压缩包文件名乱码时，可以切换编码。
- 在文件列表中框选多个项目，直接拖到访达或 Windows 资源管理器。Windows 可在「设置 → 解压」更换拖出暂存位置。
- 创建 ZIP、7z、TAR 和 TAR.GZ。ZIP 和 7z 支持密码保护和分卷。「源码交付」预设会跳过项目中的 `.git`、`node_modules` 和 `target` 子目录。
- 解压到已有目录时，可跳过同名文件、覆盖或给新文件自动编号。
- 批量解压、校验或转换归档。在 Windows 11 上也可右键选择「UniZip → 压缩到…」，把整个选区加入一个压缩包。

界面默认跟随系统语言。也可在「设置 → 外观 → 界面语言」手动切换。归档文件名编码通过归档工具栏单独选择。

右键菜单在安装时或首次启动时询问，可在「设置 → 右键菜单」随时开关。

[从源码构建与测试](../build.zh-CN.md) · [解压安全说明](../security.zh-CN.md)

## 许可证

UniZip 原创代码和文档使用 [MIT 许可证](../../LICENSE)。安装包随附 UniZip 与第三方组件的许可证。

[libarchive](https://github.com/libarchive/libarchive/blob/master/COPYING) 和 [7-Zip](https://www.7-zip.org/license.txt) 沿用各自的授权条款。引擎源码版本、校验值和补丁可在[构建脚本](../../scripts/prepare-engines.sh)中找到。
