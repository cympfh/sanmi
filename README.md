# sanmi

A Windows 11 IME (TSF text input processor) written in Rust for writing Japanese, Chinese and English mixed together, without switching modes.

日本語の説明は [README.ja.md](README.ja.md) にあります。

## Status

Milestone 1: the TSF shell. sanmi registers as a text service, turns your keystrokes into kana with a pluggable kana table, shows them underlined as a composition, and commits with Enter. There is no kanji, Chinese or English conversion yet.

| Key (default) | While composing |
|---|---|
| Enter | commit the kana |
| Shift+Enter | commit the raw keys as English |
| Backspace | delete the last keystroke |
| Escape | cancel |
| Space / Right Alt / Left Alt | conversion keys (accepted, no-op for now) |

All bindings are configurable in `config.toml`.

## Design

- Modeless: every composition is read as Japanese, toneless pinyin (with abbreviated pinyin, `nh` → 你好) and English at once; candidates are merged and ranked, and segments may mix languages.
- The raw keystroke sequence is the only composition state. Each language derives its own view from it with its own key layout. Japanese uses a kana table: gogyo by default, or the bundled standard romaji table (Google IME / MS-IME compatible). Chinese and English default to plain QWERTY.
- Japanese also gets consonant-only abbreviated input (consonant keys as row wildcards).
- English spelling correction only adds candidates; the raw spelling is always the first English candidate.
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
```

CI builds the DLL on `windows-latest` and uploads it, the scripts and the default files as the `sanmi-windows-x64` artifact.

## Install (Windows)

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

Kana tables use the Google IME romaji table format (`input<TAB>output[<TAB>next]`).

## License

MIT. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
