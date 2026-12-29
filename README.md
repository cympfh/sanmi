# sanmi

A Windows 11 IME (TSF text input processor) written in Rust for writing Japanese, Chinese and English mixed together, without switching modes.

日本語の説明は [README.ja.md](README.ja.md) にあります。

## Status

Typing works like having no IME, and conversion is explicit. Japanese kana-kanji conversion uses the Mozc OSS dictionary, ranked with a word bigram model counted from Common Voice (CC0) and Tatoeba (CC BY 2.0 FR) sentences; keystrokes are read through a pluggable kana table, and unfinished keys and consonant-only input act as wildcards for a kana row (gogyo `hh` → 書く, 聞く, ...). Chinese conversion reads toneless pinyin, including abbreviated pinyin (`nh` → 你好, `zgr` → 中国人), using the jieba word list, ranked with a word bigram model counted from Common Voice (CC0) and Tatoeba (CC BY 2.0 FR) sentences. English conversion (Ctrl+E) keeps the typed spelling first and offers spelling corrections.

sanmi is **x64 (64-bit) only**.

## How typing works

- Letters show as typed, so English looks normal: `hello world foo` types exactly that. While uncommitted, small floating windows show the first candidates: Chinese (Ctrl+K) above the text, Japanese (Ctrl+J) below, like vim's k/j. They are display only and never committed. `[display] hint` = `"ja+zh"` / `"ja"` / `"zh"` / `"kana"` / `"off"`.
- `'` is an explicit syllable boundary (configurable as `syllable_separator`). Japanese `b'in` is ぼ + いん, not びん; Chinese `xi'an` is 西安, not 先. The apostrophe itself never appears in kana or in a conversion result.
- Space is smart conversion. It judges whether the keys read as Japanese, Chinese or English: Japanese and Chinese convert as if Ctrl+J / Ctrl+K were pressed; English (and symbols only) starts the same conversion as Ctrl+E: the typed spelling first, then spelling corrections. Nothing is committed and no space is shown yet; the space is owed and the next key decides: a letter, digit or `(` `[` `{` commits the word, types one space and starts the next word (also Japanese or Chinese: `hello` Space `nihao` gives `hello 你好`); any other symbol (`. , ! ? ; : ) ] }`, quotes, `-`, `/` ...) commits the word and follows it directly (`hello` Space `.` gives `hello.`); Enter commits the word alone (no space, no newline); Shift+Space commits it and exactly one space; Esc returns to the typed keys; Space goes to the next candidate. The keys count as the English layout types them (after `[layout.english.remap]`). A conversion started with Ctrl+E owes no space. While converting, Space goes to the next candidate in the current list (the same as Down / Tab; it wraps around). Shift+Space commits what is shown and types a space. With nothing typed it is just a space (the application types it).
  - Japanese needs the keys to become kana with nothing left over under the kana table (a final `n` is ん) and is scored by how natural the best conversion is (cost per kana). Digits and punctuation are not evidence against Japanese, so `2bai` (2倍) and `100en` (100円) can read as Japanese. Chinese needs full toneless pinyin syllables (简拼 is much weaker evidence) and is scored the same way. English is scored by the word's frequency in the English word list; a capital letter means English (`Rust`, `GitHub`). Keys that read as neither (`github`, `mp4`) and keys without letters are English.
  - The language used last (the taskbar mode あ / 中 / A) gets `[smart_convert] mode_bias` (default 2.0) on top, so sanmi stays in it unless the keys clearly read as another language: `nihao` is 你好 after Chinese and にはお after Japanese; `zhongguo` is 中国 even after Japanese, `konnichiha` Japanese even after Chinese, `hello` always English.
  - Spaces between English and Japanese / Chinese are typed for you. `[smart_convert] space_cjk_to_en` (default true; 「和/中→英で空白」 in the settings screen): one space before an English word committed through the English conversion (Space on English, or Ctrl+E) when sanmi's previous commit ended with a Japanese or Chinese character (kana, kanji / hanzi), so `これは` then `pen` Space gives `これは pen`. Not after punctuation, a closing bracket or a space (including one you typed), not for English committed raw with Enter, and not for Japanese / Chinese. What sanmi last committed is forgotten when the application handles a key (arrow keys, Enter as a newline, Backspace, its own typing), and on a focus or context change; moving the caret with the mouse cannot be seen. `[smart_convert] space_en_to_cjk` (default true; 「英→和/中で空白」): the space before the Japanese or Chinese typed right after an English word that Space ended; with it off that space is typed only when the next word is English (it then comes with that word, when it is committed). The space between two English words is always typed. A word picked from the English completion list is committed as picked, without the space.
  - Shift+Space is always a space (it finishes what is shown; while Shift is held that is the Shift preview).
  - `[keys] smart_convert = []` makes Space a plain space again.
- Ctrl+Space turns the IME on and off (`[keys] toggle_ime`; change it in the settings screen under 「IME のオン・オフ」). Turning it off commits what is shown, then every key goes straight to the application (Space, Ctrl+J / Ctrl+K and the rest: no composition, no floating hints). Press it again to turn it on. Toggles made by Windows (the 半角/全角 key, the language bar, other programs) are followed too. While the IME is off the taskbar mode icon keeps the current mode letter (あ / 中 / A) but in dimmed grey with a red × badge. A left click on the icon does the same toggle; a right click opens a menu (tooltip: 「sanmi: オフ」). The state is kept per app, and an app always starts with the IME on. `toggle_ime = []` removes the key. Each toggle by that key (or a click on the mode icon) shows a small balloon by the text caret for half a second: 「三」 for on, 「A」 for off (`[ui] toggle_indicator = false`, or 「切り替え時に表示」 in the settings screen, turns it off). `[ui] toggle_indicator_ms` (default 500; 「表示時間 (ms)」 in the settings screen) is how long it stays: a positive number is milliseconds, and 0 or a negative number keeps it until the next key is pressed.
- Enter commits the letters as typed (or the conversion).
- The word being typed (since the last space) is what a conversion key converts.
- A run of digits stays in the composition (it can also start one). Ctrl+J / Ctrl+K offer numeral candidates, with the typed digits first: Japanese `123`, `百二十三`, `一二三`, `１２３`, `壱百弐拾参`; Chinese `123`, `一百二十三`, `一二三`, `壹佰贰拾叁`. In a sentence the digits stay as digits (`3` + `gatsu` → `3月`); the other forms are candidates of that phrase. The floating hints show the positional numeral (`百二十三` / `一百二十三`). Numbers longer than 京 (Japanese) or 兆 (Chinese), and leading zeros other than `0`, only offer digit-by-digit and (in Japanese) full-width forms. Decimals and commas are left as typed.
- While Shift is held, the composition shows the smart conversion (what Space would give first). `shift_preview = "convert"` (default) / `"raw"` (the typed keys) / `"kana"` (the kana reading) / `"off"` (nothing); the settings screen has the same four choices under 「Shift を押している間」. Releasing Shift restores the normal display. `display_default = "raw"` / `"kana"` sets the normal display.

| Key (default) | While composing |
|---|---|
| Ctrl+J | convert the word as Japanese. While converting: the focused phrase only (see below) |
| Ctrl+K | convert the word as Chinese (pinyin, 简拼). While converting: the focused phrase only |
| Ctrl+E | convert the word as English: the typed spelling first, then spelling corrections. Enter commits. While converting: the focused phrase only |
| Ctrl+Shift+J / Ctrl+Shift+K / Ctrl+Shift+E | convert the whole input as Japanese / Chinese / English (also while converting) |
| Ctrl+I | convert to full-width katakana (while converting: the focused phrase only) |
| Ctrl+O | convert to half-width katakana (likewise) |
| Ctrl+U | convert to hiragana (the whole composition, also after a conversion). Enter commits |
| Ctrl+Space | turn the IME on / off. Turning it off commits what is shown; later keys go to the application untouched (works with nothing composed, too) |
| Space | smart conversion: Japanese / Chinese convert (like Ctrl+J / Ctrl+K), English / symbols start the Ctrl+E conversion (typed spelling first); the space is typed when the next word starts. While converting: next candidate |
| Shift+Space | commit what is shown and type a space |
| Enter | commit what is shown |
| Shift+Enter | commit exactly what the Shift preview shows (`commit_english` is the old "commit the raw keys" action; bind it yourself if you want it) |
| Shift (hold) | show the kana reading (display only) |
| Down, Tab, Ctrl+N / Up, Shift+Tab, Ctrl+P | while converting: next / previous candidate of the focused phrase (wraps around) |
| Left / Right | while converting: focus the previous / next phrase |
| Shift+Left / Shift+Right | while converting: shrink / extend the focused phrase |
| 1-9 | while converting: pick from the candidate window (then the next phrase; on the last phrase, commit) |
| PageUp / PageDown | while converting: previous / next candidate page |
| Ctrl+Delete | while converting: forget what was learned for the selected candidate (dictionary words stay) |
| Backspace | delete the last keystroke; while converting: back to the keys as typed |
| Escape | cancel; while converting: back to the keys as typed |
| Ctrl+R | register the word in the user dictionary (see below) |

Conversion splits Japanese into phrases (文節). The focused phrase has a bold underline, the others a thin one, and a candidate window under the focused phrase lists its candidates. Typing a letter while converting commits the conversion and starts a new word. Alt keys are not bound by default and always reach the application.

While converting, Ctrl+J / Ctrl+K / Ctrl+E switch only the focused phrase to that language. For example `kanjinihenkansuru` converts to 漢字に｜変換｜する; Ctrl+E on 変換 gives 漢字にhenkanする. The phrase is read again from the keys typed for it, so `shi` vs `si` or `nn` vs `n` stay as typed in English, also after resizing it with Shift+← / Shift+→ (a switched phrase stays in its language when resized). Pressing the same key again on a phrase that is already in that language changes nothing (the selected candidate stays); Space / Down move to the next candidate. Ctrl+J brings a phrase of a Japanese conversion back to Japanese (Ctrl+K for a Chinese conversion). The conversion's own language and the taskbar mode do not change, and switched phrases are not learned.

To switch the whole input, press Escape (back to the keys as typed) and then Ctrl+J / Ctrl+K / Ctrl+E, or use Ctrl+Shift+J / Ctrl+Shift+K / Ctrl+Shift+E (`[keys] convert_japanese_all` / `convert_chinese_all` / `convert_english_all`), which also work while converting. If the whole conversion is already in that language, they change nothing.

All bindings are configurable in `config.toml`. Space is bound to `smart_convert` by default; Shift+Space has no binding.

### Emoji

Two ways, each with a switch in `[emoji]` (and in the settings screen):

- `kana = true` (default): a Japanese conversion (Ctrl+J, Space) also lists emoji for the reading, so `はーと` gives ❤️ 💕 💖 ... The readings are Mozc's emoji data. Emoji never come first: they are mixed in from the 5th candidate on (after all candidates when there are fewer), at most 12 per reading, only for readings of two or more kana, and a picked emoji is not learned. Skin-tone variants are not offered.
- `shortcode = true` (default): GitHub-style `:heart:`, in Japanese and English alike. `:` followed by two name characters (`:he`) lists the emoji whose name starts with it, shortest name first; the candidate window shows the emoji and `:name:`. Nothing is picked at first, so Enter and Space still commit what you typed. Tab / Down / Ctrl+N (`next_candidate`) pick the first, Shift+Tab / Up / Ctrl+P the previous, Page Down / Page Up change the page (the number keys stay part of the name: `:100:`). A closing `:` commits the picked emoji, or the emoji of a complete name typed out (`:heart:`, also one-character names such as `:x:`); after a name that is none, `:` is just a colon. Typing any other character after a pick commits the emoji and goes on; Escape / Backspace first drop the pick. A `:` right after a digit (`10:30`) or another `:` starts no name. Names are those of [gemoji](https://github.com/github/gemoji).

The data comes from `crates/sanmi-engine/data/emoji.tsv` (built into the DLL; regenerate with `tools/build_emoji.sh`); the licenses are in `THIRD_PARTY_NOTICES.md`.

### English word completion

`[english] completion = true` (default; also in the settings screen): from the third letter of an English word, the candidate window lists up to 9 words that start with it, most used first, including inflected forms (`wri` → written, writing, write, ...). The words come from the English word list of Ctrl+E (`sanmi-en.dict`). Nothing is picked at first, so Enter commits what you typed, and Space is the English conversion above (the space comes when the next word starts). The keys are those of the `:name` emoji list: Tab / Down / Ctrl+N pick, Shift+Tab / Up / Ctrl+P go back, Page Down / Page Up; with a word picked, Enter commits it, Space moves to the next word (it does not commit) and Shift+Space commits it with a space; Escape / Backspace first drop the pick; typing a letter goes on with the word, any other character commits the word first. `Prog` lists `Program`, `PROG` lists `PROGRAM`; capitalized words of sanmi-dict keep their capitals. A picked word comes first next time (learning). No list while the keys read as kana under the Japanese table in use (`kaisha`), in Chinese mode (taskbar 中), in password fields, while converting or registering, or while a `:name` is typed.

### Learning

What you commit from a conversion is remembered per phrase, reading and language (Japanese and Chinese; English stays raw). The chosen surface becomes the first candidate next time (more uses and more recent use rank higher), and a phrase you chose also acts as a dictionary entry, so it shapes whole sentences and their segmentation. Japanese commits also record the previous phrase, and the learned word is preferred most strongly in that left context (`映画を観る` does not turn `本を見る` into `本を観る`). The history (at most 10,000 entries, least recently used dropped first) is `%APPDATA%\sanmi\history`, a plain TSV file; left contexts sit next to it in `history.context`. Every app shares it: saves merge under a lock file and other processes reload it when it changes. Nothing is learned in password fields. `[learning] enabled = false` turns learning off (the history is kept); the settings screen has the toggle and a button that erases the history.

Phrase boundaries are learned too. When you resize a Japanese phrase with Shift+←/→ and commit, the phrase and its neighbours' readings are stored as a pattern (`かんじ|に` cuts there, `かんじへんかん` keeps it in one piece), and the same reading comes out split that way next time, also inside longer input. When two patterns disagree the newer one wins, so you can change your mind. Committing without resizing teaches nothing.

Ctrl+Delete (`forget_candidate`) while converting removes the learned entries of the selected candidate for its reading (the phrase and, when the whole input was learned as one, the whole input) from memory and from the history file at once, and the candidates are rebuilt. Dictionary words, the user dictionary and learned phrase boundaries are not touched.

### User dictionary

Register a word on the spot, SKK style: type its reading, press Ctrl+R, type the word with sanmi itself (every conversion key works inside; Ctrl+R inside registers another word, nested as `[[登録]]`). The composition shows `[登録] reading：word` (`[登録 中]` for Chinese, `[登録 英]` for English). The text after `：` is the word so far; what is still being typed (or a conversion) is underlined. Enter while typing or converting only confirms that part into the word and stays in registration. Enter with nothing being typed registers the word and commits it to the document; Enter with an empty word returns to the composition as it was before Ctrl+R. Shift+Enter only confirms the inner English into the word and never registers. Escape returns to the composition as it was before Ctrl+R. The registration line itself never reaches the document, even if focus moves away (then the text shown before Ctrl+R is left).

- The language is that of the last conversion of the composition (Ctrl+J Japanese, Ctrl+K Chinese, Ctrl+E English); Japanese if it was not converted. The reading is the kana, the toneless pinyin letters, or the English spelling.
- English registration starts with the spelling already typed as the word, so Ctrl+E Ctrl+R Enter registers a word (a name, say) that is never spell-corrected again. A different word (`btw` → `by the way`) becomes the second Ctrl+E candidate, after the spelling.
- Registered words come first for their reading, also inside longer Japanese and Chinese input, are never dropped, and work with learning off. When Ctrl+J (or Ctrl+K) finds nothing but kana (or the letters), a small window above the composition shows "Ctrl+R で登録".
- Ctrl+R with nothing composed goes to the application (browser reload still works).
- The words are in `%APPDATA%\sanmi\user_dict.tsv` (`lang TAB reading TAB word TAB added`), written under a lock file like the history and shared by every app. The settings screen (ユーザー辞書) lists, searches, adds and deletes them. 「書き出し」 and 「クリップボードにコピー」 write the Japanese, Chinese and English words as ONE file in the [`sanmi-dict`](https://github.com/cympfh/sanmi-dict) `words.tsv` format (`lang TAB reading TAB surface`, lang is `ja` / `zh` / `en`; UTF-8, LF, sorted by lang, reading, surface; the cost column is omitted, so they default to 5000 when added there). 「読み込み」 accepts that format, the earlier Japanese-only `words.tsv`, Google IME / Mozc and MS-IME exports, and sanmi's own `user_dict.tsv`. Exact duplicates are skipped; katakana readings become hiragana.

### Supplementary dictionary (SudachiDict)

`sanmi-ja-extra.dict` adds about 265,000 words that the Mozc dictionary lacks, taken from [SudachiDict](https://github.com/WorksApplications/SudachiDict) (Apache-2.0): recent words, titles, product and organization names, places. For example, `きめつのやいば` → 鬼滅の刃, `もくしょく` → 黙食, `ようきゃ` → 陽キャ, `せいせいえーあい` → 生成AI. The words cost somewhat more than Mozc's, so they fill gaps rather than change existing conversions.

- `tools/build_ja_extra_dict.sh` builds it from the SudachiDict release pinned in `tools/sudachi_version.txt` (the full edition: small, core and notcore lexicons). It keeps nouns only, drops spelling variants, symbols, numerals, addresses, rare personal names, words Mozc has, and words Mozc already converts to; the file header records the SudachiDict version.
- A monthly GitHub Actions workflow (`.github/workflows/ja-extra-dict.yml`) checks for a new SudachiDict release and opens a pull request that moves the pin. On main, the dictionary is published as the assets of the [`ja-extra-dict` release](https://github.com/cympfh/sanmi/releases/tag/ja-extra-dict).
- In the settings screen, 追加辞書 shows the version in use and has 辞書を更新: it downloads the published file into `%APPDATA%\sanmi`, checks its SHA-256 and header, and swaps it in. The IME uses that copy when it is newer than the installed one and picks it up within seconds, without restarting apps.

### sanmi-dict (your own word list)

[`cympfh/sanmi-dict`](https://github.com/cympfh/sanmi-dict) (CC0) is a hand-written word list of your own, in Japanese, Chinese and English. A line is `lang TAB reading TAB surface [TAB cost [TAB memo]]` (lang is `ja` / `zh` / `en`; the reading is hiragana, toneless pinyin, or the typed keys), and each word carries its own cost. Japanese and Chinese words are merged with the other dictionaries by score; English words come after the typed spelling and your registered words, are never spell-corrected, and count as registered English words for smart Space. 「辞書を更新」 in the settings screen also downloads its latest release (`sanmi-dict.dict`, `sanmi-dict-zh.dict`, `sanmi-dict-en.dict`) into `%APPDATA%\sanmi` (a release from before the Chinese and English files still updates the Japanese part), and `[dict] sanmi_dict` in `config.toml` (the checkbox 「sanmi-dict を使う」) turns all three on or off (default on). Your user dictionary (Ctrl+R) still comes first.

## Planned

- A merged candidate list across Japanese, Chinese and English, with segments that may mix languages

## Design

- Modeless (once conversion is implemented): every composition will be read as Japanese, pinyin and English at once.
- The raw keystroke sequence is the only composition state. Each language derives its own view from it with its own key layout. Japanese uses a kana table: the bundled standard romaji table (Google IME / MS-IME compatible) by default, or gogyo (the author's own layout), chosen in the settings screen or with `[layout.japanese] table` in `config.toml`. Chinese and English default to plain QWERTY.
- Every key binding and layout lives in a TOML settings file.

See [docs/design.md](docs/design.md) (Japanese) for details.

## Layout

```
crates/sanmi-engine   platform-independent engine (kana tables, keymaps, composition); tested on any OS
crates/sanmi-tsf      Windows-only TSF text service, builds sanmi.dll
crates/sanmi-settings settings screen (sanmi-settings.exe, egui); its file editing is tested on any OS
config/default.toml   default settings, documents every option
scripts/              install.ps1 / uninstall.ps1
docs/                 design notes, registration, testing, [release](docs/release.md)
```

## Build

```sh
cargo test --workspace                       # engine tests and TSF key-sequence tests (mock document), any OS
cargo build -p sanmi-tsf --release           # on Windows (MSVC): target/release/sanmi.dll
cargo build -p sanmi-tsf --release --target x86_64-pc-windows-gnu   # cross build from Linux (mingw-w64)
cargo build -p sanmi-settings --release      # on Windows: target/release/sanmi-settings.exe
tools/build_dict.sh                          # fetch Mozc OSS dictionary, build target/dict/sanmi.dict (~55 MB)
tools/build_ja_extra_dict.sh                 # fetch SudachiDict, build target/dict/sanmi-ja-extra.dict (~10 MB)
cargo run --release -p sanmi-engine --example ja_eval -- target/dict/sanmi.dict tests/ja_eval.tsv -x target/dict/sanmi-ja-extra.dict
cargo run --release -p sanmi-engine --bin sanmi-eval -- ja -d target/dict/sanmi.dict -c tests/ja_corpus.tsv --compare-learn
cargo run --release -p sanmi-engine --bin sanmi-eval -- smart -d target/dict/sanmi.dict -c tests/smart_eval.tsv
cargo run --release -p sanmi-engine --example convert -- -d target/dict/sanmi.dict hh makajs
```

A tag `vX.Y.Z` builds the same set and publishes it as a [GitHub Release](https://github.com/cympfh/sanmi/releases) (`sanmi-X.Y.Z-windows-x64.zip`, with SHA-256). The procedure is in [docs/release.md](docs/release.md). CI also uploads a `sanmi-windows-x64` artifact on every push to main.

Tests: [docs/testing.md](docs/testing.md) (Japanese). `crates/sanmi-tsf/src/flow_tests.rs` replays key sequences through the TSF-side logic against a mock document on every PR; `tools/smoke/smoke.ps1` is an on-demand real-machine test that types into a fresh window (it is not run by the installer).

Japanese conversion quality is measured with `sanmi-eval ja`. It reads a TSV corpus (`reading<TAB>expected`), converts with the same lattice as the IME, and reports top-1 / top-K exact match, character accuracy, MRR and milliseconds per sentence. `--compare-learn` runs a no-learn baseline next to sequential in-memory learning (score each sentence, then record the ground truth; two passes by default). `-l` loads a history file read-only, and the `.context` file next to it when that file exists. `-j` prints JSON. The bundled corpus is `tests/ja_corpus.tsv`. `tools/build_ja_eval_corpus.py` turns Japanese sentences into that TSV with SudachiPy. The older `ja_eval` example still works.

Smart conversion (Space) language picks are measured with `sanmi-eval smart`. It reads `tests/smart_eval.tsv` (`table<TAB>keys<TAB>mode<TAB>expected`), reports overall and per-language accuracy, a 3×3 confusion matrix, and misclassified cases. `-z` / `-e` default to the Chinese and English dictionaries next to `-d`. The older `smart_eval` example still works.

## Install (Windows, x64)

Registering a TSF text service needs administrator rights once; there is no fully per-user registration (see [docs/registration.md](docs/registration.md)). Adding it to your input methods is per user.

1. Download `sanmi-*-windows-x64.zip` from [Releases](https://github.com/cympfh/sanmi/releases) and unzip it (or build it yourself). A CI run's `sanmi-windows-x64` artifact is the same set of files, without a version number.
2. In that folder run:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\install.ps1
   ```

   One UAC prompt appears. The DLL goes to `%ProgramFiles%\sanmi`, settings to `%APPDATA%\sanmi\config.toml`. A loaded file is renamed to `*.old-<timestamp>`; the newest previous copy of each file is kept, and older copies are deleted (or on the next reboot if they are still in use).
3. Press Win+Space and pick sanmi (listed under Japanese). Restart apps that were already open.

### Updating from the settings screen

「このアプリについて」 in the settings screen shows the running version. 「確認」 asks GitHub for the latest release (`https://api.github.com/repos/cympfh/sanmi/releases/latest`; only when you press it, never in the background) and shows 「最新 x.y.z」 with 「アップデート」, or 「最新です」. A release that is not newer (the same one, an older one) counts as up to date, and drafts and pre-releases are ignored. 「アップデート」 downloads `sanmi-<version>-windows-x64.zip` and its `.sha256`, checks the hash (a mismatch stops with 「ハッシュが一致しません」), unpacks it under `%TEMP%\sanmi-update`, and starts its `launch-install.cmd`, the same as a manual install (one UAC prompt). If `%USERPROFILE%\Downloads\Tools\sanmi` is an earlier manual install folder, the release is copied into it (`previous\` and `installed.txt` stay, so `rollback.cmd` keeps working) and installed from there; `SOURCE.txt` records the release. `config.toml`, the history and the user dictionary are never touched. Apps that were already open pick up the new version after a restart.

Uninstall with `.\uninstall.ps1` (add `-Purge` / `-p` to delete `%APPDATA%\sanmi`).

On a test machine, `launch-install.cmd` (in the artifact) saves the current build to `previous\` and installs (one UAC prompt). It does not type into a window. To smoke-test later, run `smoke.cmd` (no admin; writes `smoke.json`). To restore the saved build, run `rollback.cmd`. See [docs/testing.md](docs/testing.md).

## Settings

The input indicator next to the clock shows two icons by design: the sanmi mark (the IME) and, on its left, a mode icon — **あ / 中 / A**, the language of your last conversion (Ctrl+J / Ctrl+K / Ctrl+E; あ until you convert; `[taskbar] mode_indicator = false` makes it the sanmi mark again). While the IME is off (Ctrl+Space) it is the grey letter with a red × badge, whatever that setting says. A left click on the mode icon turns the IME on or off. Right-click and pick **設定...** to open the settings screen (`sanmi-settings.exe`). The menu also toggles the IME and can set the last-conversion mode (あ / 中 / A). The settings screen edits key bindings (press a key to record it), the romaji-to-kana table, the key layout, display options, and punctuation (a preset per language, plus per-key overrides). Saving writes only what you changed into `%APPDATA%\sanmi\config.toml` (comments are kept; the previous file is kept as `config.toml.bak`). The IME reads the file again when it changes, at the start of the next input; apps need no restart.

The key layout page draws a keyboard (US, or HHKB with a US layout). For the language you pick (Japanese, Chinese or English) each key shows what it is read as when pressed. Changed keys are yellow, with the original character at the top left; for Japanese, the bottom right shows what the key does in the kana table (あ, か行 ...). The tabs switch between the plain and the Shift layer. Drag a key onto another to swap their assignments (the Shift layer moves too, by default); click a key to type a character for it or to reset just that key. The result is saved to `[layout.<language>.remap]` in the same form as before. The keyboard shape you pick is remembered in `settings-ui.toml` next to `config.toml`.

The file can also be edited by hand: `%APPDATA%\sanmi\config.toml`. To type Japanese with ordinary romaji:

```toml
[layout.japanese]
table = "romaji.txt"
```

To change what is shown while Shift is held (`"convert"` is the default; the older `shift_preview = true` / `false` still read as `"convert"` / `"off"`, and `shift_preview_raw = false` as `"kana"`):

```toml
shift_preview = "kana"
```

Kana tables use the Google IME romaji table format (`input<TAB>output[<TAB>next]`).

The punctuation settings cover only punctuation proper: Japanese `、。` and Chinese `，。` (plus `\` → `、`). Ctrl+J uses `[punctuation.ja]`, Ctrl+K uses `[punctuation.zh]`, Ctrl+E stays ASCII. The Japanese map also applies to the kana reading and the floating hints follow the same maps. With no settings: Japanese `、。`, Chinese `，。` and `\` → `、`.

```toml
[punctuation.ja]
preset = "comma-maru"          # ten-maru (default) | comma-maru | comma-dot | halfwidth

[punctuation.ja.custom]
"," = "，"                     # overrides the preset (keys: , and . only; Chinese also \)

[punctuation.zh]
preset = "fullwidth"           # fullwidth (default) | halfwidth
```

Japanese presets: `ten-maru` is `、。` (default); `comma-maru` is official `，。`; `comma-dot` is `，．`; `halfwidth` keeps `, .` ASCII. Chinese `fullwidth` is `，。` and `\` → `、`; `halfwidth` leaves those keys ASCII.

Conversion keeps the configured form first and also offers the other marks: Japanese `,` → `、` `，` `,`, `.` → `。` `．` `.`; Chinese `,` → `，` `、` `,`, `.` → `。` `．` `.`. A pick is not learned. A `.` or `,` next to a digit (`3.14`, and Chinese `1,000`) stays as it is.

### Brackets, quotes and symbols

Brackets, quotes and the other ASCII symbols (`( ) [ ] { } < > ! ? / @ # $ % & * + = ~ ^ _ | \ ' " ` : ;`) are not part of the punctuation settings. They are typed as they are, and conversion (Space, Ctrl+J / Ctrl+K, then ↓ / Space for the next candidate) offers them as candidates: full-width first, half-width second, plus extras.

| Key | Japanese | Chinese |
| --- | --- | --- |
| `(` | `（` `(` `「` `『` `【` `〔` `［` `〈` `《` | `（` `(` `《` `〈` `【` `「` `『` `〔` `［` |
| `)` | `）` `)` `」` `』` `】` `〕` `］` `〉` `》` | `）` `)` `》` `〉` `】` `」` `』` `〕` `］` |
| `!` `?` `:` `;` `{` `}` `@` `#` `$` `%` `&` `*` `+` `=` `^` `_` `\|` `` ` `` `-` | full-width, then half-width | same |
| `[` | `「` `『` `【` `［` `[` | `[` `《` `〈` `【` `［` |
| `]` | `」` `』` `】` `］` `]` | `]` `》` `〉` `】` `］` |
| `<` / `>` | `＜` `〈` `《` `<` / `＞` `〉` `》` `>` | `《` `〈` `＜` `<` / `》` `〉` `＞` `>` |
| `/` | `／` `・` `/` | same |
| `~` | `〜` `～` `~` | `～` `〜` `~` |
| `"` / `'` | `“` `”` `＂` `"` / `‘` `’` `＇` `'` | same |
| `\` | `＼` `￥` `\` | `、` `＼` `\` |

- A closing bracket follows the kind chosen for the opener it pairs with. Pairs are found nesting aware: in `[[kanji]ni]`, making the first `[` a `【` turns only the last `]` into `】`. Brackets typed with other keys (`(` vs `[`) do not count. Picking a closer changes its opener to match. Pairs: `（）` `()` `「」` `『』` `【】` `〔〕` `［］` `[]` `〈〉` `《》` `＜＞` `<>` `｛｝` `{}`. After `“` the next `"` starts with `”`.
- Your choices are learned: pick `『` for `[` once and `[` starts with `『` next time (and its closer with `』`). The newest choice wins, per language and per symbol, and it persists in the history file like other learning. Closing brackets follow their opener and are not learned on their own; when picking a closer changes the opener, that is learned as the opener's choice.
- Japanese `-` is still `ー` (a kana-table rule). Digits and letters are not affected.
- Smart Space treats symbols-only input as English: it starts the Ctrl+E conversion (the symbols as typed; like English words, the space is typed when a letter, digit or opening bracket follows).
- Settings from 0.7.0 and earlier still load. Bracket and symbol keys in `[punctuation.*.custom]` (such as `"[" = "「"`) are ignored with a warning in the log (`trace.log` while `trace.on` exists). The Chinese `quotes` preset reads as `fullwidth`.

## License

MIT. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
