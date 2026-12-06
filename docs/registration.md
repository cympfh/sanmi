# 登録と管理者権限の調査

結論: **管理者権限なしの、完全なユーザー単位の登録はできない。** 最初の一回（と DLL を入れ替えるとき）だけ UAC の確認が必要になる。IME を自分の入力方式の一覧に追加する操作は、管理者権限なしでできる。

## TSF のテキストサービスが使えるようになるまで

段階は三つある。

1. COM クラスの登録: `CLSID\{clsid}\InprocServer32` に DLL のパスを書く。
2. TSF への登録: `ITfInputProcessorProfileMgr::RegisterProfile` と `ITfCategoryMgr::RegisterCategory` を呼ぶ。書き込み先は `HKLM\SOFTWARE\Microsoft\CTF\TIP\{clsid}` である。
3. ユーザーへの追加（有効化）: `InstallLayoutOrTip` で、ユーザーの入力方式の一覧に加える。書き込み先は `HKCU` だけである。

### 1. COM クラス

COM 自体は `HKCU\Software\Classes\CLSID` のユーザー単位の登録も読む。ただし管理者として昇格したプロセスは、権限昇格を防ぐため HKCU のクラス登録を読まない。HKCU だけに登録すると、管理者として動くアプリでは IME が読み込まれない。
https://learn.microsoft.com/en-us/previous-versions/bb756926(v=msdn.10)

### 2. TSF への登録（ここで管理者権限が必要）

- Microsoft の TSF 担当者のブログ「Text Service Basics」は、登録の三段階がどれも HKLM に書くので、管理者権限が要ると書いている。
  https://learn.microsoft.com/en-us/archive/blogs/tsfaware/text-service-basics
- Keyman の開発 Wiki は、`RegisterProfile` が `HKLM\SOFTWARE\Microsoft\CTF\TIP\{clsid}\LanguageProfile\...` に書き込み、昇格が必要だとしている。一方で `InstallLayoutOrTip` は HKCU にしか書かないので昇格は不要だとしている。
  https://github.com/keymanapp/keyman/wiki/Making-sense-of-the-Windows-Layout-Registration
- Praetorian の調査 (2025) は、HKCU に同じ形のエントリを作っても TSF のテキストサービスとしては機能せず、HKLM への登録が必要だったと報告している。
  https://www.praetorian.com/blog/leveraging-microsoft-text-services-framework-tsf-for-red-team-operations
- ipabet（TSF の IME）も、登録はマシン全体（HKLM）、有効化はユーザー単位と分けている。
  https://github.com/bikeshaving/ipabet/blob/main/windows/README.md

`RegisterProfile` には `TF_RP_LOCALPROCESS` などのフラグもあるが、これは呼び出したプロセスやスレッドの中だけで使えるプロファイルを作るもので、ほかのアプリで IME として使う用途には使えない。

### 3. ユーザーへの追加（管理者権限は不要）

`input.dll` の `InstallLayoutOrTip("0411:{clsid}{profile}", 0)` で追加し、フラグ `ILOT_UNINSTALL` (0x1) で外す。Mozc もこの API を使っている。
https://github.com/google/mozc/blob/master/src/win32/base/input_dll.h

## sanmi の方針

- `install.ps1` は、UAC の確認を一回だけ出して、昇格した子プロセスで次をする。DLL とアイコン (`sanmi.ico`)、設定画面を `%ProgramFiles%\sanmi` に置き、`regsvr32` で登録する。`DllRegisterServer` が COM クラスを `HKLM\SOFTWARE\Classes` に書き、TSF のプロファイル（日本語 0x0411）とカテゴリを登録する。プロファイルのアイコンは DLL に埋め込んだ `sanmi.ico`（リソース ID 101、登録時の index は 0）である。再インストールでは、新しいアイコンが付くようにいったんプロファイルを外してから登録し直す。DLL には、タスクバーのモードアイコン（あ / 中 / A、リソース ID 102〜104）も入っている。ID を 101 より大きくしてあるので、プロファイルのアイコン index 0 は三本線のまま変わらない。
- 残りは昇格せずに元のプロセスで行う。設定ファイルを `%APPDATA%\sanmi` に置き、`InstallLayoutOrTip` で自分の入力方式に追加する。
- DLL はユーザーが書き換えられる場所に置かない。IME の DLL は管理者として動くプロセスにも読み込まれるので、ユーザーが書き換えられる場所にあると権限昇格の穴になる。そのため DLL を入れ替えるたびに UAC の確認が出る。登録はやり直さなくてよいが、`%ProgramFiles%` への書き込みに昇格が要る。
- 読み込み中の DLL は上書きできないが、名前は変えられる。`install.ps1` は古い DLL（と設定画面、辞書）を `*.old-<日時>` に改名してから新しいファイルを置く。ファイルごとに一つ前の世代は残し、二つ以上前のものは消す。使用中で消せなければ、`MoveFileEx(MOVEFILE_DELAY_UNTIL_REBOOT)` で再起動のときに消す。昇格した処理の出力は、指定された `install.log` に UTF-8 で追記する。

## サンドボックスのアプリ（UWP など）と ALL APPLICATION PACKAGES

IME の DLL はアプリのプロセスに読み込まれ、そのアプリと同じ制限を受ける。スタートメニューの検索や設定アプリなど、AppContainer で動くアプリの中では、ACL で許可されたファイルしか読めない。

- DLL と読み取り専用の辞書は `Program Files` か `Windows` の下に置く。この二つは既定で AppContainer から読める。ほかの場所に置くなら、ACL を明示的に変える必要がある（Microsoft の IME 要件）。
  https://learn.microsoft.com/en-us/windows/apps/develop/input/input-method-editor-requirements
- 許可する相手は `ALL APPLICATION PACKAGES` (SID `S-1-15-2-1`, SDDL `AC`) と `ALL RESTRICTED APPLICATION PACKAGES` (SID `S-1-15-2-2`) である。CorvusSKK の作者の解説に、IME の設定ファイルへの付け方がある。
  https://nathancorvussolis.blogspot.com/2018/05/windows-ime-security.html
- sanmi は `%APPDATA%\sanmi`（設定ファイルとかなテーブル）と `%ProgramFiles%\sanmi` に、この二つの SID の読み取り・実行 (RX) を `icacls` で付ける。読むだけなので整合性レベルのラベルは変えない。`%APPDATA%` の設定ファイルが読めない場合に備えて、DLL の隣にも `config.toml` とかなテーブルを置く。どちらも読めないときは、エンジンに組み込んだ初期設定と gogyo テーブルで動く。
- UWP などで使うには、カテゴリ `GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT` の登録も要る。sanmi は登録している。Microsoft の文書はサードパーティの IME にデジタル署名を求めている。署名のない手元ビルドで、こうしたアプリに読み込まれるかはまだ確かめていない。普通のデスクトップアプリには影響しない。
