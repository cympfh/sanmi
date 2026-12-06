# sanmi

三位一体IME

日本語・中国語・英語を、モードを切り替えずに混ぜて書くための Windows 11 用 IME です。Rust で書いた TSF のテキストサービスとして動きます。

English: [README.md](README.md)

## 現状

IME がないときと同じように打てて、変換は明示的にします。日本語のかな漢字変換は Mozc の OSS 辞書を使います。打ったキーはかなテーブルで読み、かなになっていないキーや子音だけの入力は、その行のどれかとして変換します（gogyo の `hh` から「書く」「聞く」など）。中国語は声調なしピンインから変換し、簡略ピンインも使えます（`nh` で「你好」、`zgr` で「中国人」）。辞書は jieba の単語表で、並び順は Common Voice（CC0）と Tatoeba（CC BY 2.0 FR）の文から数えた単語バイグラムで決めます。英語は Ctrl+E で、打った綴りを先頭に残したままつづり補正の候補を出します。

**x64（64ビット）専用**です。

## 打ち方

- 打った文字はそのまま表示します。英語は普通に打てます（`hello world foo` はそのとおりに入ります）。未確定のあいだは、小さな窓で第1候補を見せます。上に中国語（Ctrl+K）、下に日本語（Ctrl+J）です（vim の k / j と同じ向き）。表示だけで、確定はされません。`[display] hint` で日本語だけ・中国語だけ・かな読み・オフにもできます。
- `'` は音節の区切りです（`syllable_separator` で変更できます）。日本語の `b'in` は「ぼ＋いん」で、「びん」にはなりません。中国語の `xi'an` は「西安」で、「先」にはなりません。この文字自体はかなや変換結果には出ません。
- Space はただの空白です。変換はしません。打ったキーのまま、または変換した結果を残し、その後ろに空白を入れます。
- Enter は打ったキーのまま（または変換した結果）を確定します。
- 変換キーで変換するのは、最後の空白のあとに打った語です。
- 算用数字の列は合成に入ります。数字から合成を始めても構いません。Ctrl+J / Ctrl+K で漢数字の候補が出て、先頭は打った数字のままです。日本語は `123`、`百二十三`、`一二三`、`１２３`、`壱百弐拾参`、中国語は `123`、`一百二十三`、`一二三`、`壹佰贰拾叁` の順です。文の途中では数字のまま残り（`3` と「がつ」なら「3月」）、その文節の候補で漢数字に変えられます。浮き候補には、位置の漢数字（`百二十三` / `一百二十三`）を出します。京（日本語）や兆（中国語）を超える長さの数と、`0` 以外の先頭の 0 は、桁ごとの漢数字と（日本語では）全角だけです。小数点とカンマはそのまま残します。
- Shift を押しているあいだは、かなの読みを表示します（`display_default = "raw"` / `"kana"`、`shift_preview = true` で変えられます）。

| キー（初期値） | 合成中の動作 |
|---|---|
| Ctrl+J | 日本語として変換する。もう一度押すと次の候補 |
| Ctrl+K | 中国語として変換する（ピンイン・簡略ピンイン）。もう一度押すと次の候補 |
| Ctrl+E | 英語として変換する: 打ったキーのままに戻す（変換も取り消す）。もう一度押すと綴りの補正候補（打ったままの綴りがいつも先頭）。確定は Enter |
| Ctrl+I | 全角カタカナに変換する（変換中は注目している文節だけ） |
| Ctrl+O | 半角カタカナに変換する（同上） |
| Space | 空白を入れる（表示しているものはそのまま） |
| Enter | 表示しているものを確定する |
| Shift+Enter | 打ったキーのまま確定する（Ctrl+E のあと Enter と同じ） |
| Shift（押し続け） | かなの読みを表示する（表示だけ） |
| ↓・Tab・Ctrl+N / ↑・Shift+Tab・Ctrl+P | 変換中: 注目している文節の次の候補 / 前の候補（端まで行くと反対の端に戻る） |
| ← / → | 変換中: 前 / 次の文節に移る |
| Shift+← / Shift+→ | 変換中: 注目している文節を縮める / 伸ばす |
| 1〜9 | 変換中: 候補ウィンドウから選ぶ（次の文節に移る。最後の文節なら全部確定） |
| PageUp / PageDown | 変換中: 候補の前 / 次のページ |
| Backspace | 最後に打ったキーを一つ消す。変換中は打ったキーに戻す |
| Esc | 取り消す。変換中は打ったキーに戻す |
| Ctrl+R | 打っている語をユーザー辞書に登録する（下を参照） |

日本語は変換すると文節に分かれます。注目している文節は太い下線、ほかの文節は細い下線で、その下に候補ウィンドウが出ます。変換中に文字を打つと、変換を確定して次の語を始めます。Alt キーには初期値で何も割り当てず、いつもアプリに渡します。

キーの割り当ては、すべて `config.toml` で変えられます。

### 学習

変換して確定した内容を、文節ごと・読みごと・言語ごと（日本語と中国語。英語は打ったまま）に覚えます。選んだ候補は次から先頭に出ます（回数が多いほど、最近使ったほど上）。選んだ文節は辞書の単語としても働くので、文全体の変換や文節の切り方にも効きます。履歴は `%APPDATA%\sanmi\history`（TSV、最大 10,000 件、古いものから捨てる）に置かれ、全アプリで共有されます。保存はロックファイルのもとで統合し、他のプロセスはファイルが変わると読み直します。パスワード欄では覚えません。`[learning] enabled = false` で学習をやめられます（履歴は残ります）。設定画面にスイッチと履歴の消去ボタンがあります。

### ユーザー辞書

SKK のように、その場で単語を登録できます。読みを打って Ctrl+R を押し、続けて単語を sanmi で打ちます。変換キーはどれも使え、登録の中で Ctrl+R を押すと、さらに別の単語を登録できます（`[[登録]]`）。登録中の合成には `[登録] よみ：単語` と出ます（中国語は `[登録 中]`、英語は `[登録 英]`）。`：` のあとに、これまでに確定した単語が並び、いま打っている部分や変換中の候補には下線が付きます。打っている途中や変換中の Enter は、その部分を単語に入れるだけで、登録は終わりません。何も打っていない状態でもう一度 Enter を押すと、単語を登録して文書に確定します。単語が空のまま Enter を押すと、Ctrl+R を押す前の合成に戻ります。Shift+Enter は、打っている英語を単語に入れるだけで、登録はしません。Esc を押すと、Ctrl+R を押す前の合成に戻ります。`[登録]` の行は文書に入りません。登録中にフォーカスが外れたときは、Ctrl+R を押す前に出ていた文字を残します。

- 登録先の言語は、その合成で最後に使った変換キーで決まります（Ctrl+J は日本語、Ctrl+K は中国語、Ctrl+E は英語）。変換していなければ日本語です。読みは、日本語ならかな、中国語なら声調なしのピンインの文字、英語なら打った綴りです。
- 英語の登録は、打った綴りを単語に入れた状態で始まります。Ctrl+E、Ctrl+R、Enter と押すと、その綴りを補正しない単語として登録できます（人名など）。別の単語（`btw` → `by the way`）を登録すると、Ctrl+E の候補で打った綴りの次に出ます。
- 登録した単語は、その読みで変換するといつも最初の候補になります。日本語と中国語では、長い入力の一部としても使われます。古くなって消えることはなく、学習をオフにしても使われます。Ctrl+J（または Ctrl+K）でかな（または打った文字）しか候補がないときは、合成の上の小窓に「Ctrl+R で登録」と出ます。
- 何も打っていないときの Ctrl+R はアプリに渡します（ブラウザの再読み込みはそのまま使えます）。
- 単語は `%APPDATA%\sanmi\user_dict.tsv`（`言語 TAB 読み TAB 単語 TAB 登録時刻`）に置かれ、全アプリで共有されます。書き込みは学習履歴と同じく、ロックファイルのもとで統合します。設定画面の「ユーザー辞書」で一覧・検索・追加・削除ができます。

### 追加辞書（SudachiDict）

`sanmi-ja-extra.dict` は、Mozc の辞書にない語を [SudachiDict](https://github.com/WorksApplications/SudachiDict)（Apache-2.0）から約 26 万 5 千語足す辞書です。新しい言葉、作品名、商品名、組織名、地名などが入ります。たとえば `きめつのやいば` は「鬼滅の刃」に、`もくしょく` は「黙食」に、`ようきゃ` は「陽キャ」に、`せいせいえーあい` は「生成AI」に変換できます。追加辞書の語のコストは Mozc の語より少し高くしてあるので、Mozc にない語を補うだけで、今までの変換はほとんど変わりません。

- `tools/build_ja_extra_dict.sh` が、`tools/sudachi_version.txt` に固定した SudachiDict の版から作ります。使うのは full 版（small・core・notcore の三つの語彙ファイル）です。残すのは名詞だけで、表記の揺れ、記号、数字、住所、珍しい人名、Mozc にある語、Mozc だけで同じ変換になる語は落とします。ファイルの先頭に SudachiDict の版を書きます。
- GitHub Actions のワークフロー（`.github/workflows/ja-extra-dict.yml`）が月に一度 SudachiDict の新しい版を確かめ、新しければ版の固定を進めるプルリクエストを作ります。main に入った辞書は [`ja-extra-dict` リリース](https://github.com/cympfh/sanmi/releases/tag/ja-extra-dict) に置かれます。
- 設定画面の「追加辞書」に、使っている辞書の版が出ます。「辞書を更新」を押すと、公開されている辞書を `%APPDATA%\sanmi` にダウンロードし、SHA-256 とヘッダーを確かめてから置き換えます。IME は、そのファイルがインストールした辞書より新しければそちらを使います。開いているアプリも数秒で新しい辞書を使い始めるので、再起動は要りません。

## 予定

- 日本語・中国語・英語の候補をまとめて並べ、文節ごとに言語を混ぜられる変換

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
tools/build_dict.sh                          # Mozc の OSS 辞書を取ってきて target/dict/sanmi.dict（約 49 MB）を作る
tools/build_ja_extra_dict.sh                 # SudachiDict を取ってきて target/dict/sanmi-ja-extra.dict（約 10 MB）を作る
cargo run --release -p sanmi-engine --example ja_eval -- target/dict/sanmi.dict tests/ja_eval.tsv -x target/dict/sanmi-ja-extra.dict
```

`vX.Y.Z` のタグを付けると、同じ一式が [GitHub Releases](https://github.com/cympfh/sanmi/releases) に `sanmi-X.Y.Z-windows-x64.zip`（SHA-256 付き）として載ります。手順は [docs/release.md](docs/release.md) にあります。CI は main への push のたびに、`sanmi-windows-x64` という成果物 (artifact) にもまとめます。

テストは [docs/testing.md](docs/testing.md) に書いてあります。プルリクエストごとに、`crates/sanmi-tsf/src/flow_tests.rs` がキー操作を TSF の層のロジックに流し、モックの文書で結果を確かめます。インストールの直後には、`tools/smoke/smoke.ps1` が実機の新しいウィンドウに打ち込んで確かめます。

## インストール (Windows, x64)

TSF のテキストサービスの登録には、最初の一回だけ管理者権限が必要です。ユーザー単位だけで完結する登録方法はありません（[docs/registration.md](docs/registration.md)）。入力方式の一覧への追加はユーザー単位で、管理者権限は要りません。

1. [Releases](https://github.com/cympfh/sanmi/releases) から `sanmi-*-windows-x64.zip` をダウンロードして展開します（自分でビルドしてもかまいません）。CI の実行結果にある `sanmi-windows-x64` も同じ内容ですが、バージョン番号は付いていません。
2. 展開したフォルダで次を実行します。

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\install.ps1
   ```

   UAC の確認が一回出ます。DLL は `%ProgramFiles%\sanmi` に、設定は `%APPDATA%\sanmi\config.toml` に置かれます。
3. Win+Space で sanmi（日本語の下にあります）を選びます。すでに開いていたアプリは再起動してください。

アンインストールは `.\uninstall.ps1` です。`-Purge`（`-p`）を付けると `%APPDATA%\sanmi` も消します。

テスト用の PC では、成果物の `launch-install.cmd` を使うと、インストールのあとにスモークテストを走らせます（数秒、テスト用のウィンドウに打ち込みます）。失敗したら、前のビルドを入れ直します。スモークテストを飛ばすには `launch-install.cmd -NoSmoke` とします。詳しくは [docs/testing.md](docs/testing.md) を読んでください。

## 設定

タスクバーの sanmi のアイコン（時計の横の入力方式の表示）を右クリックして「設定...」を選ぶと、設定画面 (`sanmi-settings.exe`) が開きます。キーの割り当て（キーを押して記録）、言語ごとのかなテーブルとキーの置き換え、表示、句読点（言語ごとの定番と、キーごとの上書き）を変えられます。保存すると、変えた項目だけが `%APPDATA%\sanmi\config.toml` に書き込まれます（コメントは残り、前の内容は `config.toml.bak` に残ります）。IME はファイルが変わると次の入力を始めるときに読み直すので、アプリを再起動する必要はありません。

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

句読点は言語ごとに設定します。打った句読点は、変換キーの言語の設定で書き換わります。Ctrl+J は `[punctuation.ja]`、Ctrl+K は `[punctuation.zh]`、Ctrl+E は半角のままです。日本語の設定は、かな表示にも使います。浮き候補も同じ対応を使います。何も書かなければ、これまでの初期値のままです（日本語は `、。`「」〜、中国語は `，。？！：；（）` と `\` → `、`）。

```toml
[punctuation.ja]
preset = "comma-maru"          # ten-maru（初期値）| comma-maru | comma-dot | halfwidth

[punctuation.ja.custom]
"," = "，"                     # 定番の上に上書きする

[punctuation.zh]
preset = "fullwidth"           # fullwidth（初期値）| halfwidth | quotes
```

日本語の定番は次のとおりです。`ten-maru` は `、。`「」〜（かなテーブルと同じ初期値）、`comma-maru` は論文・公用文の `，。` に全角の `！？・：；（）` を足したもの、`comma-dot` は `，．` で、ほかは `comma-maru` と同じ、`halfwidth` は `, . [ ]` などの記号を半角のままにします。中国語の `fullwidth` はこれまでの変換と同じです。`halfwidth` は同じキーを半角のままにし、`quotes` は `[ ]` を `“”` に、`< >` を `《》` にします。

## ライセンス

MIT です。同梱物とその由来は [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) にあります。
