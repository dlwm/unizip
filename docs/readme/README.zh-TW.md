# UniZip

[English · 其他語言](../../README.md)

UniZip 是一款桌面壓縮工具，可以瀏覽壓縮檔、解壓所選檔案，也可以把多個檔案或資料夾封裝成一個壓縮檔。

**[下載最新版本](https://github.com/dlwm/unizip/releases/latest)** · macOS（Apple Silicon）和 Windows（x64）。Linux 使用者可從原始碼建置 Debian 套件。

## 常用功能

- 開啟 ZIP、RAR、7z、TAR 等歸檔。遇到舊壓縮檔檔名亂碼時，可以切換編碼。
- 在檔案列表中框選多個專案，直接拖到訪達或 Windows 資源管理器。Windows 可在「設定 → 解壓」更換拖出暫存位置。
- 建立 ZIP、7z、TAR 和 TAR.GZ。ZIP 和 7z 支援密碼保護和分卷。「原始碼交付」預設會跳過專案中的 `.git`、`node_modules` 和 `target` 子目錄。
- 解壓縮至已有目錄時，可跳過同名檔案、覆蓋或給新檔案自動編號。
- 批次解壓、校驗或轉換歸檔。在 Windows 11 上也可右鍵選擇「UniZip → 壓縮到…」，把整個選區加入一個壓縮檔。

介面預設跟隨系統語言。也可在「設定 → 外觀 → 介面語言」手動切換。歸檔檔名編碼透過歸檔工具欄單獨選擇。

右鍵選單在安裝時或首次啟動時詢問，可在「設定 → 右鍵選單」隨時開關。

[從原始碼建置與測試](../build.zh-CN.md) · [解壓安全說明](../security.zh-CN.md)

## 許可證

UniZip 原創程式碼和文件使用 [MIT 許可證](../../LICENSE)。安裝包隨附 UniZip 與第三方元件的許可證。

[libarchive](https://github.com/libarchive/libarchive/blob/master/COPYING) 和 [7-Zip](https://www.7-zip.org/license.txt) 沿用各自的授權條款。引擎原始碼版本、校驗值和補丁可在[構建指令碼](../../scripts/prepare-engines.sh)中找到。
