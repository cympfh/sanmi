# sanmi

A Windows 11 IME (TSF text input processor) written in Rust for writing Japanese, Chinese and English mixed together, without switching modes.

日本語の説明は [README.ja.md](README.ja.md) にあります。

## Status

Milestone 2: Japanese kana-kanji conversion with the Mozc OSS dictionary. Keystrokes become kana through a pluggable kana table; Space converts. Unfinished keys and consonant-only input act as wildcards for a kana row (gogyo `hh` → 書く, 聞く, ...). Milestone 4: Chinese conversion from toneless pinyin with Left Alt (or Ctrl+Space), including abbreviated pinyin (`nh` → 你好, `zgr` → 中国人), using the jieba word list. English conversion is not there yet.

sanmi is **x64 (64-bit) only**.

While sanmi is the selected input method, Latin letters go into the composition; they are not typed into the application as-is. Shift+Enter commits the raw keys. While Shift is held, the composition shows that raw preview (configurable, on by default).

| Key (default) | While composing |
|---|---|
| Space / Right Alt | convert; again: next candidate of the focused phrase |
| Down / Up, Shift+Space | while converting: next / previous candidate of the focused phrase |
| Left / Right | while converting: focus the previous / next phrase |
| Shift+Left / Shift+Right | while converting: shrink / extend the focused phrase |
| 1-9 | while converting: pick from the candidate window (then the next phrase; on the last phrase, commit) |
| PageUp / PageDown | while converting: previous / next candidate page |
| Ctrl+I | commit as full-width katakana (while converting: the focused phrase only) |
| Enter | commit (kana, or all phrases) |
| Shift+Enter | commit the raw keys as English |
| Shift+Space | not converting: commit the raw keys followed by a space (hold Shift to see them, then Space). While converting: previous candidate |
| Shift (hold) | preview the raw keys (release to show kana or the selected candidate again). While converting, Shift+Space is still previous candidate. |
| Backspace | delete the last keystroke; while converting: back to kana |
| Escape | cancel; while converting: back to kana |
| Left Alt / Ctrl+Space | Chinese conversion (pinyin, 简拼). Again: next candidate |

Conversion splits the text into phrases (文節). The focused phrase has a bold underline, the others a thin one, and a candidate window under the focused phrase lists its candidates. Typing while converting commits and starts a new composition.

All bindings are configurable in `config.toml`.

## Planned

- A merged candidate list across Japanese, Chinese and English, with segments that may mix languages
- English spelling correction that only adds candidates; the raw spelling stays the first English candidate

## Design

- Modeless (once conversion is implemented): every composition will be read as Japanese, pinyin and English at once.
- The raw keystroke sequence is the only composition state. Each language derives its own view from it with its own key layout. Japanese uses a kana table: gogyo by default, or the bundled standard romaji table (Google IME / MS-IME compatible). Chinese and English default to plain QWERTY.
- Every key binding and layout lives in a TOML settings file.

See [docs/design.md](docs/design.md) (Japanese) for details.

## Layout

```
crates/sanmi-engine   platform-independent engine (kana tables, keymaps, composition); tested on any OS
crates/sanmi-tsf      Windows-only TSF text service, builds sanmi.dll
config/default.toml   default settings, documents every option
scripts/              install.ps1 / uninstall.ps1
docs/                 design notes, registration research
```

## Build

```sh
cargo test --workspace                       # engine tests, any OS
cargo build -p sanmi-tsf --release           # on Windows (MSVC): target/release/sanmi.dll
cargo build -p sanmi-tsf --release --target x86_64-pc-windows-gnu   # cross build from Linux (mingw-w64)
tools/build_dict.sh                          # fetch Mozc OSS dictionary, build target/dict/sanmi.dict (~49 MB)
cargo run --release -p sanmi-engine --example convert -- -d target/dict/sanmi.dict hh makajs
```

CI builds the DLL on `windows-latest` and uploads it, the scripts and the default files as the `sanmi-windows-x64` artifact.

## Install (Windows, x64)

Registering a TSF text service needs administrator rights once; there is no fully per-user registration (see [docs/registration.md](docs/registration.md)). Adding it to your input methods is per user.

1. Download the `sanmi-windows-x64` artifact from a CI run and unzip it (or build it yourself).
2. In that folder run:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\install.ps1
   ```

   One UAC prompt appears. The DLL goes to `%ProgramFiles%\sanmi`, settings to `%APPDATA%\sanmi\config.toml`.
3. Press Win+Space and pick sanmi (listed under Japanese). Restart apps that were already open.

Uninstall with `.\uninstall.ps1` (add `-Purge` / `-p` to delete `%APPDATA%\sanmi`).

## Settings

`%APPDATA%\sanmi\config.toml`. To type Japanese with ordinary romaji:

```toml
[layout.japanese]
table = "romaji.txt"
```

To keep showing kana while Shift is held (no raw-key preview):

```toml
shift_preview_raw = false
```

Kana tables use the Google IME romaji table format (`input<TAB>output[<TAB>next]`).

## License

MIT. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
