# Mejiro31-Firmware

Mejiro31の有線ファームウェアです。RP2040搭載の31キー基板で、二段圧縮とTap/Holdによる通常入力、内蔵メジロ式、外部Plover HIDを使えます。

RMKの初回正式版は [v0.1.1](https://github.com/JEEBIS27/Mejiro31-Firmware/releases/tag/v0.1.1) です。[Mejiro31 設定スタジオ](https://jeebis27.github.io/Mejiro31/#firmware)では、表示言語に対応したUF2をダウンロードできます。

## 各言語の初期設定

| プロファイル | 英数入力の初期配列 | 親指キーのタップ | 速記の初期設定 |
|---|---|---|---|
| JP | Graphite | 英数・かな | 内蔵メジロ式 |
| EN | QWERTY | `!`・`?` | 外部Plover HID |

どちらも中央の親指キーをタップすると通常入力と速記が切り替わります。配列・キーマップ・Tap/Hold・辞書・First Up／All Upは設定スタジオで変更できます。

## 書き込みと設定の引き継ぎ

1. 現在の設定を引き継ぐ場合は、更新前に設定スタジオで本体の設定を読み込み、JSONに書き出します。
2. 基板のBOOTボタンを押しながらUSBを接続し、表示された `RPI-RP2` にダウンロードしたUF2をコピーします。このファームウェアへの更新後は、最上段の左端キーを押しながら接続しても書き込みモードに入れます。
3. 再起動したら設定スタジオで接続します。JSONを戻すときは同じプロファイルのものを読み込み、スタジオでロック解除を開始して最上段の両端を約5秒押し、「キーボードに保存」を選びます。

## 開発

RustとRMKを使用しています。`make build` でJP用の `mejiro31-rmk.uf2`、`make build-en` でEN用の `mejiro31-rmk-en.uf2` を生成します。必要なツールと検証手順は[開発・検証ガイド](docs/development.md)にまとめています。

配布したUF2は、リポジトリ直下で `sha256sum -c SHA256SUMS` を実行して確認できます。[配布版のチェックサム](SHA256SUMS)

ライセンスは [GPL-3.0-or-later](COPYING) です。
