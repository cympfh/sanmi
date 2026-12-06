# リリース

バージョン番号は [Semantic Versioning](https://semver.org/lang/ja/) に従う。まだ 1.0.0 には達していないので、番号は `0.y.z` である。互換性を壊す変更でもメジャーは上げず、マイナーを上げる。各 crate の番号は `Cargo.toml` の `[workspace.package] version` だけを見る。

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
