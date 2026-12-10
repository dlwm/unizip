# UniZip

[English · その他の言語](../../README.md)

UniZipはデスクトップ向けのアーカイブ管理ツールです。アーカイブの内容を確認し、選んだファイルだけを展開したり、複数のファイルやフォルダーを一つにまとめたりできます。

**[最新版をダウンロード](https://github.com/dlwm/unizip/releases/latest)**

macOS（Apple Silicon）とWindows（x64）向けのインストーラーを配布しています。LinuxではソースからDebianパッケージをビルドできます。

## 主な機能

- ZIP、RAR、7z、TARなどを開けます。古いアーカイブでファイル名が文字化けしたら、文字コードを切り替えられます。
- 選択したファイルをFinderやWindowsのエクスプローラーに直接ドラッグできます。
- ZIP、7z、TAR、TAR.GZを作成できます。ZIPと7zはパスワード保護と分割に対応しています。
- 既存のフォルダーに展開する際、同名ファイルのスキップ、上書き、新しいファイルの自動改名を選べます。
- 複数のアーカイブをまとめて展開、検証、変換できます。

## 設定

画面の表示言語はシステムに従います。「設定 → 外観 → 言語」で変更できます。ファイル名の文字コードはアーカイブのツールバーで設定します。

コンテキストメニューの項目は設定から有効化・無効化できます。

[ソースからのビルドとテスト](../../docs/build.md) · [展開時の安全対策](../../SECURITY.md)

## ライセンス

UniZipのコードとドキュメントはMITライセンスで配布されます。libarchiveと7-Zipにはそれぞれのライセンスが適用されます。

[MIT](../../LICENSE) · [libarchive](https://github.com/libarchive/libarchive/blob/master/COPYING) · [7-Zip](https://www.7-zip.org/license.txt)
