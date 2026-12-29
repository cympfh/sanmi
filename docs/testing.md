# テスト

sanmi のテストは二段ある。

- **A: キー操作のテスト（CI）。** プルリクエストごとに Linux と Windows で走る。TSF の層のロジックを、偽物の文書（モック）を相手に動かす。
- **B: 実機のスモークテスト。** テスト用の PC で、インストールのあと、必要なときに自分で走らせる。本物の Windows に本物のキー入力を送り、入った文字を読み取る。インストールからは自動では走らない。

A は速く、どの OS でも走るが、TSF の API そのもの（`ITfRange` の扱い、アプリごとの癖）は試せない。B はそこを試すが、テスト用の PC と数秒のフォーカスが要る。2026-12-05 の PR #13 の不具合（打つたびに `a (あ / 啊)` が括弧ごと確定された）は、A でも B でも見つかる。

## A: キー操作のテスト

`crates/sanmi-tsf/src/flow.rs` に、TSF に依存しない部分を置いている。

- `flow::key_edit`: キーを一つ受けて、エンジンを動かし、文書への編集 (`Edit`) を返す。`None` はアプリに渡すキーである。
- `flow::apply_edit`: 編集を `Document` トレイトの操作（合成の開始・文字の置き換え・終了など）に分けて実行する。

`service.rs` は `Document` を TSF の上に実装し (`TsfDocument`)、テストはモックの上に実装する。どちらも同じ `key_edit` と `apply_edit` を通る。

テストは `crates/sanmi-tsf/src/flow_tests.rs` にある。`Ime` が TSF の役をする。`OnTestKeyDown`（`Engine::test_key`）、`OnKeyDown`（`flow::key_edit`）、編集セッション（`flow::apply_edit`）の順に呼ぶのは、`service.rs` と同じである。`App` がアプリの役をする。文字・キャレット・合成の範囲を持ち、IME が食べなかったキーを受け取る。Ctrl の組み合わせは「ショートカット」として記録する（メモ帳の Ctrl+O にあたる）。

キーを一つ押すたびに、次のことを確かめる。

- 合成に出ている文字が、エンジンの表示と同じであること。ヒント（第1候補）が文書に入ったら、ここで落ちる。
- エンジンと文書で、合成中かどうかが一致していること。
- `test_key` と `handle_key` の答えが一致していること。食い違うと、キーが空振りするか、アプリに漏れる。
- 合成中に変換キー（Ctrl+J/K/E/I/O）と Ctrl+R/N/P がアプリに届かないこと。

場面ごとのテストは、打ち続けても合成が一つのままであること、Enter で打った文字だけが確定すること、変換キーは変換するだけで確定しないこと、Shift+Enter、次の入力での確定、Space のスマート変換（英語なら Ctrl+E と同じ変換で、空白は次のキーで決まる＝英字・数字・開き括弧なら空白つき、ほかの記号なら空白なし、Enter・Shift+Space・Esc・フォーカス喪失、変換中は次の候補、何も打っていなければアプリへ）と Shift+Space が確定して空白を入れること、英単語の候補一覧で単語を選んだあとの Space が次の単語に移ること、日本語と中国語の文節の移動と伸び縮み、Backspace、Esc、フォーカスが外れたとき、アプリが合成を終わらせたとき、学習（選んだ候補が次から先頭に出る）、ユーザー辞書の登録（Ctrl+R で登録する、変換中の Enter は単語に入れるだけで登録しない、何も打っていない Enter で登録して確定する、Esc で元の合成に戻る、何も打っていない Ctrl+R はアプリに渡す、登録中はどのキーもアプリに届かない、登録中にフォーカスが外れると Ctrl+R の前の文字が残る、中国語と英語の登録、「Ctrl+R で登録」のヒント）、Ctrl+N / Ctrl+P での候補の移動（登録の中でも使える）、算用数字の漢数字変換（先頭は打った数字、文の途中では数字のまま残る）を扱う。`App::strict_caret` を立てると、メモ帳のように「キャレットが合成の末尾にないと、アプリが合成を終わらせる」動きになる。

辞書は小さなものをテストの中で作る。本物の辞書は要らない。

```sh
cargo test -p sanmi-tsf
```

PR #13 の動き（ヒントを合成の文字列に書き込む）を `flow.rs` に戻すと、ほとんどのテストが落ちる（書いた時点で 23 のうち 22）。

キーの扱いを変えるときは、ここに場面を足す。`Ime` の `typ`・`ctrl`・`key`・`shift_key`・`focus_lost` で打ち、`assert_doc(確定した文字, 合成中の文字)` で確かめる。

## B: 実機のスモークテスト

`tools/smoke/smoke.ps1` が、インストールした sanmi を実際に打って確かめる。CI の成果物では、`install.ps1` と同じフォルダに入る。

1. 新しいプロセスでテスト用のウィンドウを開く。すでに開いていたアプリは古い DLL を持ったままなので、新しいプロセスでないと意味がない。
   - `richedit`（初期値）: 子の PowerShell が、RichEdit（msftedit、TSF を有効にしたもの）のウィンドウを開く。メモ帳と同じ系統の編集部品である。
   - `notepad`: Windows 11 のメモ帳。メモ帳が一つも動いていないときだけ使う。メモ帳が開いていると、`notepad.exe` は新しいプロセスを作らず、そのウィンドウにタブを足す。古い DLL で動き、利用者のタブの隣で打つことになる。
   - `-Target auto`（初期値）は、メモ帳が動いていなければ `notepad`、動いていれば `richedit` を選ぶ。
2. そのウィンドウ（そのプロセスだけ）で sanmi を有効にする。セッション全体の入力方式が変わったら、終わったあとに元へ戻す。
3. `SendInput` で本物のキーを送り、文字を読み取る（RichEdit は `WM_GETTEXT`、メモ帳は Ctrl+S で一時ファイルに保存して読む）。
4. ウィンドウを閉じ、一時ファイルを消し、結果を JSON で出す。

打つのは次の場面である。キーの割り当てと日本語のかなテーブルは `%APPDATA%\sanmi\config.toml` から読む。打てない割り当て（Alt や記号）の場面は飛ばす。

スモークテストのプロセスと、それが開くテスト用のウィンドウだけ、環境変数 `SANMI_HISTORY=none` と `SANMI_USER_DICT=none` を付ける。そうすると、そのプロセスの sanmi は `%APPDATA%\sanmi\history` と `user_dict.tsv` を読まず、書かない。テストで登録した単語は、テスト用のウィンドウのメモリの中にだけある。利用者の設定ファイルは触らない。ほかのプロセスの学習履歴とユーザー辞書もそのままである。

| 場面 | 打つもの | 期待 |
|---|---|---|
| 英語 | `hello world nihao` Enter | `hello world nihao` |
| 合成中の表示 | `hgnlsksma`（打ちかけで読む） | `hgnlsksma` だけ（括弧などが付かない） |
| 日本語 | `hgnlsksma` Ctrl+J Enter | かな・漢字だけ |
| 追加辞書の語 | `hsklfkdlgqsoa` Ctrl+J Enter | `鬼滅の刃`（`sanmi-ja-extra.dict` がなければ飛ばす） |
| 中国語 | `nihao` Ctrl+K Enter | 漢字二文字 |
| 半角カタカナ | `hgnlsksma` Ctrl+O Enter | `ｺﾝﾆﾁﾜ` |
| カタカナから英語 | `hgnlsksma` Ctrl+I Ctrl+E Enter | 打ちかけで `コンニチワ`、確定は `hgnlsksma` |
| 英語のつづり補正 | `teh` Ctrl+E Enter、`teh` Ctrl+E Ctrl+E Enter | `teh`（打った綴りが既定）と `the`（2回目の Ctrl+E で補正候補） |
| Shift+Enter | `hgnlsksma` Shift+Enter（`shift_preview` の各値） | Shift のプレビューが表示していたもの（`convert` なら変換結果、`kana` ならかな、`raw` ・`off` なら打ったキー） |
| Backspace と Esc | `abcd` BS BS `x` Enter、`zzz` Esc `ok` Enter | `abx` と `ok` |
| 単語の登録 | `hgnlsksma` Ctrl+R `abc` Enter Enter | 打ちかけで `[登録]` から始まる行、1回目の Enter のあとも登録中、確定は `abc` だけ |
| 登録した単語 | `hgnlsksma` Ctrl+J Enter | `abc`（いま登録した単語が第1候補） |
| 登録の取り消し | `qwer` Ctrl+R `x` Esc Enter | `qwer` |
| Ctrl+N | `teh` Ctrl+E Ctrl+N Enter | `the`（次の候補） |

ローマ字のテーブルなら `hgnlsksma` の代わりに `konnnichiwa` を、`hsklfkdlgqsoa` の代わりに `kimetunoyaiba` を打つ。変換の結果は学習で変わるので、日本語と中国語は文字の種類だけを見る。テスト用のウィンドウは、合成中に変換キーや Ctrl+R/N が届いたら記録する（食べ損ねの検出）。Ctrl+N の場面は、`next_candidate` に Ctrl+N が入っていないと飛ばす。メモ帳では、ほかのウィンドウ（Ctrl+O の「開く」など）が出ていないかを見る。

結果は三通りである。

- `PASS`: 全部期待どおり。
- `FAIL`: sanmi が違う文字を出したか、キーがアプリに漏れた。ビルドが壊れている。
- `ERROR`: テストを走らせられなかった（フォアグラウンドを取れない、sanmi が読み込まれない、など）。ビルドの良し悪しはわからない。

終了コードは PASS が 0、FAIL が 1、ERROR が 2 である。所要時間はおよそ 10 秒で、そのうち打っているのは数秒である。そのあいだキーボードのフォーカスを取るので、テスト用のウィンドウから外れたら、すぐに打つのをやめて ERROR にする（ほかのウィンドウに打ち込まない）。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\smoke.ps1             # 結果は標準出力
powershell -NoProfile -ExecutionPolicy Bypass -File .\smoke.ps1 -Target richedit -OutFile smoke.json
```

### インストール・スモーク・巻き戻し（別々に行う）

`scripts/run-install.ps1` と `scripts/launch-install.cmd` がインストールを行う。どちらも CI の成果物に入る。成果物を展開したフォルダで `launch-install.cmd` を実行すると、見えるウィンドウで次の順に動く。

1. 今入っているビルド（`%ProgramFiles%\sanmi`）を `previous\` に写す。
2. `install.ps1` でインストールする（UAC が一回）。

スモークテストも自動の巻き戻しも、ここでは走らない（キーボードを取って、打っている最中の入力とぶつかるため）。

インストールのあとに確かめるときは、キーボードが空いているタイミングで `smoke.cmd`（中身は `smoke.ps1`）を実行する。管理者権限は不要で、同じフォルダに `smoke.json` を書く。終了コードは PASS が 0、FAIL が 1、ERROR が 2 である。

新しいビルドをやめたいときは、同じフォルダで `rollback.cmd` を実行する。`previous\` を `install.ps1 -Source previous`（名前付き引数）で入れ直す（UAC が一回）。配列の展開（`@('-Source', $previous)`）は、Windows PowerShell 5.1 では位置指定の引数になり、`install.ps1` が受け取らない。CI の `tools/smoke/test-run-install.ps1` が、この呼び方を UAC なしで確かめている（`install.ps1 -CheckSource` と `run-rollback.ps1 -CheckSource`）。`tools/smoke/test-old-cleanup.ps1` は、残した `*.old-<日時>` をファイルごとに一つ前の世代だけ残し、それより古いものを消す処理を、一時フォルダで UAC なしで確かめている。

`install.log`（巻き戻しでは `rollback.log`）は UTF-8 で書く。Windows PowerShell 5.1 の `Tee-Object` は UTF-16 で追記するので使わない。昇格した `install.ps1` の出力も、同じファイルに追記する（UAC の窓にだけ出て消えないようにするため）。

書き出すファイルは次のとおりである。

- `install.log`: インストールの全部の出力。
- `install.result.json`: まとめ（`source`、`install_exit`、`previous` など）。
- `installed.txt`: いま入っているビルドの `SOURCE.txt`。次のインストールで `previous\SOURCE.txt` になる。
- `install.exit`: 最後に書く。0 はインストール済み、1 はインストールの失敗。
- `smoke.json`: スモークテストを走らせたときの結果（インストールでは作らない）。
- `rollback.log` / `rollback.result.json` / `rollback.exit`: `rollback.cmd` を走らせたとき。0 は巻き戻し済み、1 は失敗（`previous\` がない、または入れ直しの失敗）。

### 自動でインストールする人へ

テスト用の PC（mouse5080）にビルドを入れるときは、次のようにする。

1. 成果物の zip をステージングのフォルダ（`C:\Users\cympf\Downloads\Tools\sanmi\`）に置いて展開し、`SOURCE.txt` に出どころ（例: `main 1234abc run 123456`）を書く。
2. ほかのインストールが走っていないことを確かめる（`install.ps1` を含むコマンドラインの `powershell.exe` がないこと）。
3. 人が用意できてから `launch-install.cmd` を実行し、`install.exit` ができるまで待つ。UAC は人がクリックする。インストールからはスモークテストを走らせない。
4. `install.result.json` を読む。`exit` が 0 ならインストール済みである。
5. スモークテストは、キーボードが空いているときに人が `smoke.cmd` を実行して行う。`smoke.json` の `result` が `FAIL` なら、`cases`（`actual` に入った文字）と `leaked` を見て直す。戻したいときは `rollback.cmd` を実行する（UAC が一回）。`ERROR` なら `error` を見る。たいていはフォアグラウンドを取れなかったときで、ビルドのせいではない。

## C: 変換の評価

`sanmi-eval ja` が、ひらがなの読みを実際の変換経路で変換し、第 1 候補・上位 K 候補の一致、文字単位の正確率、MRR、1 文あたりの時間を出す。`--compare-learn` は学習なしと、メモリ上の逐次学習を並べる。各文は採点してから正解を覚える。1 周目は文をまたいだ効き、2 周目は覚えているかを見る。`-l` の履歴ファイルは読むだけで、書き換えない。隣に `history.context`（`-l` のパスに `.context` を足したファイル）があれば、それも読む。改善（学習なしでは外れ、比較側では当たった）と悪化、外れた文の例も出す。`-j` は JSON。

```sh
tools/build_dict.sh
cargo run --release -p sanmi-engine --bin sanmi-eval -- ja -d target/dict/sanmi.dict -c tests/ja_corpus.tsv --compare-learn
cargo run --release -p sanmi-engine --bin sanmi-eval -- ja -d target/dict/sanmi.dict -c tests/ja_eval.tsv -l /path/to/history --compare-learn -j
```

- `tests/ja_corpus.tsv`: 日常会話、技術、ビジネス、ニュース、同音異義語などを含む約 400 文。読みはひらがなと `ー`。
- `tools/build_ja_eval_corpus.py`: 日本語の文（1 行 1 文、または TSV）を SudachiPy で読みにし、同じ TSV にする。
- 単体テストは `eval.rs` で、TSV の読み取り、レーベンシュタイン距離と文字正確率、MRR、学習の 1 周目と 2 周目、履歴の読み取り専用、改善と悪化、JSON、コーパスの形式を確かめる。

`crates/sanmi-engine/examples/ja_eval.rs` が、ひらがなの読みを `sanmi.dict` で変換し、第 1 候補と上位 5 候補の正解率を出す。`-x` で追加辞書を足すと、追加辞書があるときとないときで第 1 候補が変わった文を `CHANGED` として全部出す。`-v` は外れた文を出す。

```sh
tools/build_dict.sh && tools/build_ja_extra_dict.sh
cargo run --release -p sanmi-engine --example ja_eval -- target/dict/sanmi.dict tests/ja_eval.tsv -x target/dict/sanmi-ja-extra.dict -v
cargo run --release -p sanmi-engine --example ja_eval -- target/dict/sanmi.dict tests/ja_extra_eval.tsv -x target/dict/sanmi-ja-extra.dict -v
```

- `tests/ja_eval.tsv`: ふだんの文 70 件。追加辞書で第 1 候補が変わらないこと（`changed by extra 0`）を見る。2026-12-06 の時点で、第 1 候補の正解は 67 件（追加辞書があってもなくても同じ）。
- `tests/ja_extra_eval.tsv`: Mozc になく、SudachiDict にある語 7 件（`鬼滅の刃`、`黙食`、`陽キャ`、`生成AI` など）。追加辞書なしでは第 1 候補の正解が 0 件、ありでは 6 件、上位 5 候補には 7 件とも入る。
- CI（Windows）は両方を毎回走らせ、結果をログに出す。月に一度の更新のプルリクエストにも同じ結果が載る。
- 大きな文の集まりでの確認: Tatoeba の日本語文（CC BY 2.0 FR）から 6〜20 文字の文を 3,000 件選び、SudachiPy で読みを付けて同じ例で数えた。データはリポジトリに入れていない。2026-10-15 版の追加辞書で第 1 候補が変わったのは 11 文で、どれも直る方向だった。コストや絞り込みの規則を変えたら、この数を見直す。

単体テストは、追加辞書の形式（往復、壊れたファイルの検出、版の比べ方、使用中のファイルの置き換え）を `jaextra.rs` で、ラティスへの組み込み（Mozc にない語だけを補う、品詞 ID が合わない辞書は使わない）を `convert.rs` で、絞り込みの規則を `sanmi-dictgen` の `ja_extra.rs` で、「辞書を更新」の流れ（チェックサム、新しいときだけ置く）を `sanmi-settings` で確かめる。

設定画面の「キーの置き換え」は、編集の規則（入れ替え、書き換え、元に戻す、`config.toml` への保存）を `sanmi-settings` の `keyboard.rs` で確かめる。キーのドラッグは、`kbd_ui.rs` が画面なしの egui にポインターの動きを流して確かめる（Windows の CI で走る）。

スマート変換（Space）の言語の判定は `smart_tests.rs` で、実際の辞書で測った特徴量を使って確かめる（`nihao` は最後に使った言語に従う、`zhongguo` は日本語のあとでも中国語、`konnichiha` は中国語のあとでも日本語、`hello` はいつも英語、など）。実際の辞書での判定は、辞書を作ったあとで次のように確かめる（Windows の CI でも走る）。

英語と日本語・中国語のあいだの空白は `space_between_tests.rs`（エンジン）と `flow_tests.rs`（文書まで）で確かめる。日本語・中国語を確定したあとの英語に空白が付くこと（Enter・次のキー・Shift+Space・Ctrl+E）、句読点・閉じ括弧・空白のあとと、Enter で打ったままの確定、日本語・中国語の判定、候補の一覧で選んだ単語には付かないこと、アプリが受け取るキー（矢印・Backspace・改行・空白）とフォーカスの変更で直前の確定を忘れること、`space_cjk_to_en` と `space_en_to_cjk` のオン・オフ（オフのとき英単語どうしの空白は残ること）、登録の中の扱い、`is_cjk` の文字の範囲を扱う。

```
cargo run --release -p sanmi-engine --example smart_eval -- target/dict tests/smart_eval.tsv -v
cargo run --release -p sanmi-engine --bin sanmi-eval -- smart -d target/dict/sanmi.dict -z target/dict/sanmi-zh.dict -e target/dict/sanmi-en.dict -c tests/smart_eval.tsv
```

`sanmi-eval smart` は全体と ja / zh / en の正解率、期待×判定の混同行列、外れた行（`MISS`）を出す。`-v` は全件、`-j` は JSON。数字から始まる日本語（`2bai`、`3gatsu`、`100en`）と、数字混じりの英語（`mp4`、`v2`、`3d`）もこの表にある。
