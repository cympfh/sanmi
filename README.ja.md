# sanmi

三位一体IME

日本語・中国語・英語を、モードを切り替えずに混ぜて書くための Windows 11 用 IME です。Rust で書いた TSF のテキストサービスとして動きます。

English: [README.md](README.md)

## 現状

マイルストーン 2 の段階です。Mozc の OSS 辞書を使った日本語のかな漢字変換ができます。打ったキーをかなテーブルでかなにし、Space で変換します。かなになっていないキーや子音だけの入力は、その行のどれかとして変換します（gogyo の `hh` から「書く」「聞く」など）。マイルストーン 4 で、声調なしピンインからの中国語変換を足しました。左 Alt（か Ctrl+Space）で変換し、簡略ピンインも使えます（`nh` で「你好」、`zgr` で「中国人」）。辞書は jieba の単語表です。英語の変換はまだありません。

**x64（64ビット）専用**です。

sanmi が選ばれているあいだ、ラテン文字はアプリにそのまま入らず、合成文字列に入ります。Shift+Enter で打ったキーのまま確定します。Shift を押しているあいだは、その確定結果のプレビューを表示します（設定で消せます。初期値はオンです）。

| キー（初期値） | 合成中の動作 |
|---|---|
| Space・右 Alt | 変換する。もう一度押すと、注目している文節の次の候補 |
| ↓ / ↑・Shift+Space | 注目している文節の次の候補 / 前の候補 |
| ← / → | 変換中: 前 / 次の文節に移る |
| Shift+← / Shift+→ | 変換中: 注目している文節を縮める / 伸ばす |
| 1〜9 | 変換中: 候補ウィンドウから選ぶ（次の文節に移る。最後の文節なら全部確定） |
| PageUp / PageDown | 変換中: 候補の前 / 次のページ |
| Ctrl+I | 全角カタカナにして確定する（変換中は注目している文節だけカタカナにする） |
| Enter | 確定する（かな、または全部の文節） |
| Shift+Enter | 打ったキーのまま英語で確定する |
| Shift（押し続け） | 打ったキーのままのプレビュー（離すと、かな、または選んでいる候補に戻る）。Shift+Space は前の候補のまま。 |
| Backspace | 最後に打ったキーを一つ消す。変換中はかなに戻す |
| Esc | 取り消す。変換中はかなに戻す |
| 左 Alt / Ctrl+Space | 中国語として変換する（ピンイン・簡略ピンイン）。もう一度押すと次の候補 |

変換すると文節に分かれます。注目している文節は太い下線、ほかの文節は細い下線で、その下に候補ウィンドウが出ます。変換中に文字を打つと、そこまでを確定して次の入力を始めます。

キーの割り当ては、すべて `config.toml` で変えられます。

## 予定

- 日本語・中国語・英語の候補をまとめて並べ、文節ごとに言語を混ぜられる変換
- 英語のスペル補正（候補を足すだけ。打ったままの綴りがいつも英語候補の先頭）

## 設計

- モードは持ちません（変換が付いたあと、打ったキーを毎回三つの言語として読みます）。
- 合成中の状態は打ったキーの列だけです。各言語はそれぞれのキー配置でこの列を読みます。日本語はかなテーブルを使い、初期値は gogyo で、同梱の標準ローマ字テーブル（Google 日本語入力・MS-IME 互換）も選べます。中国語と英語の初期値は素の QWERTY です。
- キーの割り当てとキー配置は、すべて TOML の設定ファイルに書きます。

詳しくは [docs/design.md](docs/design.md) を読んでください。

## ビルド

```sh
cargo test --workspace                       # エンジンのテスト（OS を問わない）
cargo build -p sanmi-tsf --release           # Windows (MSVC) で target/release/sanmi.dll を作る
cargo build -p sanmi-tsf --release --target x86_64-pc-windows-gnu   # Linux から mingw-w64 でクロスビルドする
```

CI は `windows-latest` で DLL をビルドし、DLL・スクリプト・初期設定をまとめて `sanmi-windows-x64` という成果物 (artifact) にします。

## インストール (Windows, x64)

TSF のテキストサービスの登録には、最初の一回だけ管理者権限が必要です。ユーザー単位だけで完結する登録方法はありません（[docs/registration.md](docs/registration.md)）。入力方式の一覧への追加はユーザー単位で、管理者権限は要りません。

1. CI の実行結果から `sanmi-windows-x64` をダウンロードして展開します（自分でビルドしてもかまいません）。
2. 展開したフォルダで次を実行します。

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\install.ps1
   ```

   UAC の確認が一回出ます。DLL は `%ProgramFiles%\sanmi` に、設定は `%APPDATA%\sanmi\config.toml` に置かれます。
3. Win+Space で sanmi（日本語の下にあります）を選びます。すでに開いていたアプリは再起動してください。

アンインストールは `.\uninstall.ps1` です。`-Purge`（`-p`）を付けると `%APPDATA%\sanmi` も消します。

## 設定

設定ファイルは `%APPDATA%\sanmi\config.toml` です。普通のローマ字で日本語を打つ場合は、次のように書き換えます。

```toml
[layout.japanese]
table = "romaji.txt"
```

Shift を押しているあいだもかな表示のままにする場合は、次のようにします。

```toml
shift_preview_raw = false
```

かなテーブルは Google 日本語入力のローマ字テーブル形式（`入力<TAB>出力[<TAB>次の入力]`）です。

## ライセンス

MIT です。同梱物とその由来は [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) にあります。
