# 開発・検証ガイド

現行のRP2040基板で、31個のスイッチから二段圧縮・Tap/Holdによる通常入力、内蔵メジロ式、外部Plover HIDを使えます。比較元はJEEBIS27/qmk_firmwareの `981f1d9afb3a4f19c89d110939a165da630d22de` のJP・EN工場出荷設定です。JP版は英語Graphite、日本語QWERTY、内蔵メジロ式で起動します。EN版は英語QWERTY、親指に `!` と `?`、外部Ploverが初期値です。どちらもPC側の配列はUSが初期値です。設定スタジオには、同じ言語プロファイルから書き出したJSONを読み込めます。JPとENはフラッシュの別々の領域に設定を保持します。

## 速記の使い方

中央の親指キーをタップすると速記モードに入り、もう一度タップすると通常入力に戻ります。中央キーの長押しは従来どおりNUMBERレイヤーです。

| 操作 | 動作 |
|---|---|
| 中央キーを保持して左端上段をタップ | 内蔵メジロ式と外部Ploverを切り替える。初期値はJPが内蔵、ENが外部。選択は電源を抜いても保持される |
| 内蔵を選んで速記に入る | JP版は日本語IMEをオンにし、EN版は現在のIMEのまま入力する。両方ともストロークをローマ字や編集キーとして出力する |
| 外部を選んで速記に入る | Ploverで「Plover HID」をMachineに選ぶ。日本語メジロ式はPlover側でも対応するSystemと辞書を選ぶ |
| 速記から通常入力へ戻る | 速記に入る前の言語プロファイルを復元する。JPの内蔵速記でIMEを切り替えた場合はホストにも復元を送る。外部モードでキーを保持していた場合はPloverに全解放を送る |

## 設定スタジオ

隣の `Mejiro31` ディレクトリで `npm run dev` を実行し、表示されたローカルURLをWebHID対応ブラウザーで開きます。「キーボードを接続」でMejiro31を選び、ロック解除を開始して最上段の両端を約5秒間保持します。キーマップ、Tap/Hold、各判定時間、辞書（最大96件）を編集して「キーボードに保存」を押すと、サイトが本体から設定を読み戻します。

「メジロ式の入力」でFirst Upをオンにすると最初のキーを離した時、オフにすると全キーを離した時に確定します。「ダブルタップでリピート」をオンにすると、直前と同じストロークを再度押し続けたときに内蔵メジロ式が繰り返します。前の打鍵からの時間制限はありません。初期値はオフ、開始200 ms（1〜5000 ms）、間隔30 ms（1〜1000 ms）です。外部Ploverには従来の物理キーレポートを送ります。

標準UF2の初期値はFirst Upです。`mejiro31-rmk-all-up.uf2` は初期値がAll Upです。保存済みの設定はどちらのUF2でも優先します。

## 配布バージョン

正式版の番号はCargo.tomlとCargo.lockのパッケージバージョンに揃えます。タグは `v0.2.1`、リリース名は `Mejiro31 RMK v0.2.1` の形式にします。タグを作成した後、スタジオのリポジトリで `python3 scripts/check-rmk-release.py --candidate v0.2.1` に公開予定のタグを渡し、スタジオの配布内容と照合します。

## ビルドとテスト

Rust 1.98.1、`thumbv6m-none-eabi` ターゲット、Arm GNU Toolchain、elf2uf2-rs、Makeを使います。差分テストでは比較元のQMKコミットをチェックアウトした作業コピーを使います。差分テストにはPython 3、ホストのCコンパイラ、隣の `../qmk_firmware`、および `../Mejiro_Engine` のGit作業コピーが必要です。

```sh
make build build-en build-all-up
make test
```

NixOSでの実行例です。`rustup` はプロジェクトの `rust-toolchain.toml` に従います。

```sh
nix-shell -p rustup gcc-arm-embedded elf2uf2-rs gnumake python3 --run 'make build build-en build-all-up test'
```

作業ディレクトリ直下の `mejiro31-rmk.uf2` がJP版、`mejiro31-rmk-en.uf2` がEN版です。設定スタジオの「ショートカットのOS設定」でWindows / LinuxまたはmacOS / iPadOSを選んで保存します。Macでは左右のCtrl・GUI（Command）を入れ替え、Home・EndをCommand＋方向キーに変換します。「ファームウェアの既定」は配布UF2でWindows / Linux、次の `mac-host` ビルドではMacとして動作します。

```sh
CC_thumbv6m_none_eabi=arm-none-eabi-gcc cargo build --locked --release --features mac-host
elf2uf2-rs target/thumbv6m-none-eabi/release/mejiro31-rmk mejiro31-rmk-mac.uf2
```

このRMK版を書き込んだ基板は、最上段の左端キーを押しながらUSBを接続すると、保存設定を保持したままUSBブートローダーに入ります。表示された `RPI-RP2` にUF2をコピーします。初回書き込みには基板のBOOTボタンも使えます。QMKに戻す場合も同じ方法で元のUF2を書き込めます。

## 入力処理

- **基板** — RMK 0.9.0のMatrixで4行×12列を走査します。行をLowにして列をプルアップで読み、QMKと同じ順序でイベントを処理します。全体の状態が5 ms安定すると打鍵が確定します。
- **二段圧縮とTap/Hold** — `core/mejiro_input.{c,h}` と `core/mejiro_layout.{c,h}` は比較元のポータブル実装です。同じ打鍵をRMK標準のコンボ処理へ二重に渡すと判定が変わるため、このエンジンが入力を一度だけ解決します。コンボ判定100 ms、片側を離した後の継続50 ms、長押し500 msです。
- **USB出力** — 修飾キーと同時押しをNKROビットマップで送り、音量などの操作にも対応します。メディア割り当てはミュート、音量上下、前曲・次曲、再生／一時停止、輝度上下の8種類です。USBは通常のOS向けレポートプロトコルを使います。現行のRP2040用USBドライバー（embassy-rp 0.10.0）の remote_wakeup は Unsupported を返すため、USBサスペンド中にキーでPCを復帰させる機能は未対応です。
- **内蔵メジロ式** — QMKのリリース用ビルドと同じ `Mejiro_Engine` の `v0.3.2` を使用します。ストロークの収集、変換結果の出力、かな単位のUndo、Repeat、F6～F8の文字種変換を実装しています。
- **外部Plover HID** — 専用のHIDインターフェースを通常キーボードと同時に公開します。Usage Pageは `0xFF50`、Usageは `0x4C56`。入力レポートはID `0x50` と8バイトのキー状態です。
- **保存** — スタジオの保存先は16 KiBずつの2領域です。未使用側を検証してから新しい世代のヘッダーを書きます。本体のショートカットで切り替えた設定は同じ世代に紐付けた小さなレコードで保存します。

## 比較試験

`tests/differential.py` は比較元QMKのJP/Vialキーマップ・入力処理をホスト上でコンパイルし、RMK版のC入力処理・Rust接続層・USBレポート生成と突き合わせます。同じ時刻に同じ物理位置の押下・解放を与え、ホストに見えるキー、修飾、メディア出力の変化とその順序・時刻を比較します。別のQMK作業コピーは `python3 tests/differential.py --qmk-root /path/to/qmk_firmware` で指定できます。

比較元の版では197通りの打鍵列と2,020件のHID状態変化が一致しました。全31位置、26組の候補の両押下順、縦横の競合、判定期限の前後、7キー同時保持、時刻カウンターの周回、Mac向け修飾を含みます。未配線の17位置も検査します。デバウンスは `src/debounce.rs` のホストテストで別に確認します。

ローマ字入力で「っ」が保留されているときにJISかな入力へ変更し、ローマ字入力へ戻す試験を行います。設定変更時は入力履歴と保留状態を初期化します。設定スタジオからの更新と出力方式だけを変更する処理の両方で、切り替え後の「か」がそれぞれの方式で入力できることを確認します。

速記は比較元QMKの `chord.c`、`engine.c`、Rustラッパー、Plover HID送信処理までリンクして比較します。QMKのビルドが固定しているエンジンをGitから一時展開するので、隣の辞書の編集中の変更は比較に混ざりません。70通り・5,626件のHID状態変化で出力内容・順序・判定時刻が一致しました。全30速記キー、First Up／All Up、キーを保持したロール、内蔵・外部の往復、保持中のモード離脱、ショートカット、片手モード、文字種変換とUndo、活用の後付けによる末尾の差し替えと復元を含みます。

## UF2の起動試験

次のコマンドは配布用UF2そのものをRP2040のデュアルコアエミュレータで実行します。テストスクリプトがPython依存の版を固定しています。

```sh
uv run --script tests/uf2_smoke.py mejiro31-rmk.uf2
uv run --script tests/uf2_smoke.py --all-up mejiro31-rmk-all-up.uf2
uv run --script tests/uf2_persistence.py mejiro31-rmk.uf2
```

仮想USBホストでのHID列挙、4行の走査、全31スイッチの押下・解放を確認します。日本語QWERTYを選んだ状態で、物理E+Cの同時押しがDになり、Spaceを保持して同じ操作をするとShift+Dになるところまで、USBエンドポイントのレポートを照合します。

JPのFirst UpとAll Upの両方で、`TKIntk-K/TUntk-KN/TNIA-*` が「引き継ぎできる」に対応する `hikitsugidekiru` を、削除キーを挟まず出力することも確認します。また、`KAtk-` の保留中の「っ」を含めて `#-` で「っか」を繰り返し、取り消すたびに2文字ずつ削除できることを確認します。

同じUF2で、内蔵の `KA` が `k`、`a` として出るタイミング、外部の各押下・解放の9バイトレポート、保持中の速記終了、二度の電源再投入を検査します。保存試験ではRP2040エミュレータのコア1割り込み許可が誤ったバンクに現れる場合だけ試験器で補正しています。実際のファームウェアがフラッシュに書き込んだ内容を次の仮想起動へ引き継ぎます。実基板での打鍵とUSB接続は未検証です。

実機試験の対象は [SHA256SUMS](../SHA256SUMS) に記録したUF2です。

設定スタジオからの保存と電源断に関する試験は、隣のサイトをChromium（Electron）で開き、WebHIDをエミュレータのUSBエンドポイントにつないで実行します。

```sh
uv run --script tests/uf2_studio.py mejiro31-rmk.uf2 --electron /path/to/electron
uv run --script tests/uf2_studio.py mejiro31-rmk-en.uf2 --profile en --electron /path/to/electron
uv run --script tests/uf2_bootmagic.py mejiro31-rmk.uf2 mejiro31-rmk-en.uf2
```
