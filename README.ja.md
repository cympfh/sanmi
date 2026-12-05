# sanmi

三位一体IME

日本語・中国語・英語を、モードを切り替えずに混ぜて書くための Windows 11 用 IME です。Rust で書いた TSF のテキストサービスとして動きます。

English: [README.md](README.md)

## 現状

IME がないときと同じように打てて、変換は明示的にします。日本語のかな漢字変換は Mozc の OSS 辞書を使います。打ったキーはかなテーブルで読み、かなになっていないキーや子音だけの入力は、その行のどれかとして変換します（gogyo の `hh` から「書く」「聞く」など）。中国語は声調なしピンインから変換し、簡略ピンインも使えます（`nh` で「你好」、`zgr` で「中国人」）。辞書は jieba の単語表で、並び順は Common Voice（CC0）と Tatoeba（CC BY 2.0 FR）の文から数えた単語バイグラムで決めます。英語の変換はまだありません。

**x64（64ビット）専用**です。

## 打ち方

- 打った文字はそのまま表示します。英語は普通に打てます（`hello world foo` はそのとおりに入ります）。未確定のあいだは、小さな窓で第1候補を見せます。上に中国語（Ctrl+K）、下に日本語（Ctrl+J）です（vim の k / j と同じ向き）。表示だけで、確定はされません。`[display] hint` で日本語だけ・中国語だけ・かな読み・オフにもできます。
- `'` は音節の区切りです（`syllable_separator` で変更できます）。日本語の `b'in` は「ぼ＋いん」で、「びん」にはなりません。中国語の `xi'an` は「西安」で、「先」にはなりません。この文字自体はかなや変換結果には出ません。
- Space はただの空白です。変換はしません。打ったキーのまま、または変換した結果を残し、その後ろに空白を入れます。
- Enter は打ったキーのまま（または変換した結果）を確定します。
- 変換キーで変換するのは、最後の空白のあとに打った語です。
- Shift を押しているあいだは、かなの読みを表示します（`display_default = "raw"` / `"kana"`、`shift_preview = true` で変えられます）。

| キー（初期値） | 合成中の動作 |
|---|---|
| Ctrl+J | 日本語として変換する。もう一度押すと次の候補 |
| Ctrl+K | 中国語として変換する（ピンイン・簡略ピンイン）。もう一度押すと次の候補 |
| Ctrl+E | 英語として変換する: 打ったキーのままに戻す（変換も取り消す。いずれ綴りの候補も出し、打ったままの綴りが先頭）。確定は Enter |
| Ctrl+I | 全角カタカナに変換する（変換中は注目している文節だけ） |
| Ctrl+O | 半角カタカナに変換する（同上） |
| Space | 空白を入れる（表示しているものはそのまま） |
| Enter | 表示しているものを確定する |
| Shift+Enter | 打ったキーのまま確定する（Ctrl+E のあと Enter と同じ） |
| Shift（押し続け） | かなの読みを表示する（表示だけ） |
| ↓・Tab / ↑・Shift+Tab | 変換中: 注目している文節の次の候補 / 前の候補 |
| ← / → | 変換中: 前 / 次の文節に移る |
| Shift+← / Shift+→ | 変換中: 注目している文節を縮める / 伸ばす |
| 1〜9 | 変換中: 候補ウィンドウから選ぶ（次の文節に移る。最後の文節なら全部確定） |
| PageUp / PageDown | 変換中: 候補の前 / 次のページ |
| Backspace | 最後に打ったキーを一つ消す。変換中は打ったキーに戻す |
| Esc | 取り消す。変換中は打ったキーに戻す |

日本語は変換すると文節に分かれます。注目している文節は太い下線、ほかの文節は細い下線で、その下に候補ウィンドウが出ます。変換中に文字を打つと、変換を確定して次の語を始めます。Alt キーには初期値で何も割り当てず、いつもアプリに渡します。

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
cargo test --workspace                       # エンジンのテストと、TSF の層のキー操作のテスト（モックの文書。OS を問わない）
cargo build -p sanmi-tsf --release           # Windows (MSVC) で target/release/sanmi.dll を作る
cargo build -p sanmi-tsf --release --target x86_64-pc-windows-gnu   # Linux から mingw-w64 でクロスビルドする
cargo build -p sanmi-settings --release      # Windows で設定画面 target/release/sanmi-settings.exe を作る
```

CI は `windows-latest` で DLL と設定画面 `sanmi-settings.exe` をビルドし、それらとスクリプト・初期設定をまとめて `sanmi-windows-x64` という成果物 (artifact) にします。

テストは [docs/testing.md](docs/testing.md) に書いてあります。プルリクエストごとに、`crates/sanmi-tsf/src/flow_tests.rs` がキー操作を TSF の層のロジックに流し、モックの文書で結果を確かめます。インストールの直後には、`tools/smoke/smoke.ps1` が実機の新しいウィンドウに打ち込んで確かめます。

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

テスト用の PC では、成果物の `launch-install.cmd` を使うと、インストールのあとにスモークテストを走らせます（数秒、テスト用のウィンドウに打ち込みます）。失敗したら、前のビルドを入れ直します。スモークテストを飛ばすには `launch-install.cmd -NoSmoke` とします。詳しくは [docs/testing.md](docs/testing.md) を読んでください。

## 設定

タスクバーの sanmi のアイコン（時計の横の入力方式の表示）を右クリックして「設定...」を選ぶと、設定画面 (`sanmi-settings.exe`) が開きます。キーの割り当て（キーを押して記録）、言語ごとのかなテーブルとキーの置き換え、表示を変えられます。保存すると、変えた項目だけが `%APPDATA%\sanmi\config.toml` に書き込まれます（コメントは残り、前の内容は `config.toml.bak` に残ります）。IME はファイルが変わると次の入力を始めるときに読み直すので、アプリを再起動する必要はありません。

設定ファイルを直接書き換えることもできます。設定ファイルは `%APPDATA%\sanmi\config.toml` です。普通のローマ字で日本語を打つ場合は、次のように書き換えます。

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
