# リリース

バージョン番号は [Semantic Versioning](https://semver.org/lang/ja/) に従う。まだ 1.0.0 には達していないので、番号は `0.y.z` である。各 crate の番号は `Cargo.toml` の `[workspace.package] version` だけを見る。

## 番号の上げ方

インストールして使うもの（DLL、設定画面、辞書、インストーラ）が変わる変更では、マージする前に番号を上げる。機能の追加はマイナー（`0.1.0` → `0.2.0`）、修正はパッチ（`0.2.0` → `0.2.1`）。1.0.0 より前なので、互換性を壊す変更でもメジャーは上げず、マイナーを上げる。ドキュメントや CI だけなど、入れたバイナリが変わらない変更では、番号はそのままでよい。

上げたら `CHANGELOG.md` を更新し、マージコミットに `vX.Y.Z` の注釈付きタグを付けて push する。既存のリリース用ワークフローが GitHub Releases に出す。

## ビルドに付くコミット

ビルドした DLL と設定画面には、番号に加えてコミットの短縮ハッシュが付く（例: `0.1.0+3c9a2ca`）。作業ツリーに未コミットの変更があるときは、末尾が `.dirty` になる（`0.1.0+3c9a2ca.dirty`）。同じ文字列が、設定画面のタイトル・「このアプリについて」・フッター、タスクバーのメニュー、インストーラのログ、`smoke.json` に出る。あとから「どれが動いているか」を見るために使う。

ハッシュは、ビルド時の `GITHUB_SHA`、それが無ければ `git rev-parse --short HEAD`、どちらも使えなければ `unknown` である。VERSIONINFO の数値（`FILEVERSION`）は Cargo の番号のまま（`0,1,0,0`）で、文字列の `FileVersion` / `ProductVersion` にハッシュを入れる。

ソフトのリリースは `v0.1.0` のように、`v` で始まるタグだけを使う。設定画面の「辞書を更新」は、別のタグ [`ja-extra-dict`](https://github.com/cympfh/sanmi/releases/tag/ja-extra-dict) の資産を取る。このタグは消さない。名前も変えない。

## 手順

1. `[workspace.package] version` を新しい番号にする。
2. `CHANGELOG.md` の「未リリース」に書いた内容を、日付付きの新しい節へ移す。
3. プルリクエストを出し、CI が通ったら squash merge する。
4. マージコミットに注釈付きタグを付けて push する。

```sh
git fetch origin
git switch main
git pull
git tag -a v0.1.0 -m "sanmi 0.1.0"
git push origin v0.1.0
```

5. タグを push すると、`.github/workflows/release.yml` が Windows x64 の zip と SHA-256 を作り、GitHub Releases に載せる。リリースノートは `CHANGELOG.md` のその版の節である。

成果物の名前は `sanmi-0.1.0-windows-x64.zip` である。中には `sanmi.dll`、`sanmi-settings.exe`、辞書、インストール用スクリプト、ライセンス、README が入る。インストールの手順は [README.ja.md](../README.ja.md) にある。
