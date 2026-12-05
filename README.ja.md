# sanmi

三位一体IME

日本語・中国語・英語を、モードを切り替えずに混ぜて書くための Windows 11 用 IME です。Rust で書いた TSF のテキストサービスとして動きます。

English: [README.md](README.md)

## 現状

マイルストーン 1（TSF の殻）の段階です。テキストサービスとして登録でき、打ったキーをかなテーブルでかなにして、下線つきの合成文字列として表示し、Enter で確定します。漢字・中国語・英語への変換はまだありません。

| キー（初期値） | 合成中の動作 |
|---|---|
| Enter | かなを確定する |
| Shift+Enter | 打ったキーのまま英語で確定する |
| Backspace | 最後に打ったキーを一つ消す |
| Esc | 取り消す |
| Space・右 Alt・左 Alt | 変換キー（受け取るだけで、まだ何もしない） |

キーの割り当ては、すべて `config.toml` で変えられます。

## 設計

- モードを持ちません。打ったキーを毎回、日本語・声調なしピンイン（簡略ピンインも含み、`nh` で「你好」）・英語の三通りに読み、候補をまとめて並べます。一回の変換の中で文節ごとに言語を変えられます。
- 合成中の状態は打ったキーの列だけです。各言語はそれぞれのキー配置でこの列を読みます。日本語はかなテーブルを使い、初期値は gogyo で、同梱の標準ローマ字テーブル（Google 日本語入力・MS-IME 互換）も選べます。中国語と英語の初期値は素の QWERTY です。
- 日本語は、子音だけで打つ省略入力にも対応する予定です。
- 英語のスペル補正は候補を足すだけで、打ったままの綴りがいつも英語候補の先頭に来ます。
- キーの割り当てとキー配置は、すべて TOML の設定ファイルに書きます。

詳しくは [docs/design.md](docs/design.md) を読んでください。

## ビルド

```sh
cargo test --workspace                       # エンジンのテスト（OS を問わない）
cargo build -p sanmi-tsf --release           # Windows (MSVC) で target/release/sanmi.dll を作る
cargo build -p sanmi-tsf --release --target x86_64-pc-windows-gnu   # Linux から mingw-w64 でクロスビルドする
```

CI は `windows-latest` で DLL をビルドし、DLL・スクリプト・初期設定をまとめて `sanmi-windows-x64` という成果物 (artifact) にします。

## インストール (Windows)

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

かなテーブルは Google 日本語入力のローマ字テーブル形式（`入力<TAB>出力[<TAB>次の入力]`）です。

## ライセンス

MIT です。同梱物とその由来は [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) にあります。
