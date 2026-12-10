<#
.SYNOPSIS
    Regression test: installing / updating sanmi keeps an existing
    %APPDATA%\sanmi\config.toml byte-for-byte.

.DESCRIPTION
    Does not install anything and does not prompt for UAC. Uses a temporary
    folder as the settings folder and calls Install-SanmiUserSettings (the
    per-user part of install.ps1, in common.ps1) the way an update does.
    Checks that a user's config.toml (custom kana table, custom key
    bindings, comments, LF or CRLF line endings, with or without BOM) is
    unchanged, that the bundled kana tables next to it are kept, and that a
    missing config.toml is created from default.toml. -Force is checked to
    still overwrite.

    Exit 0 on success, 1 on failure. Run from CI on windows-latest.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$common = Join-Path $root 'scripts\common.ps1'
if (-not (Test-Path -LiteralPath $common)) {
    foreach ($c in @((Join-Path $PSScriptRoot '..\..\scripts\common.ps1'), (Join-Path $PSScriptRoot 'common.ps1'))) {
        if (Test-Path -LiteralPath $c) { $common = (Resolve-Path -LiteralPath $c).Path; break }
    }
}
. $common

$failed = $false
function Fail([string]$msg) { $script:failed = $true; Write-Host "FAIL: $msg" -ForegroundColor Red }
function Ok([string]$msg) { Write-Host "ok: $msg" -ForegroundColor Green }
function Hash([string]$p) { (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash }

$tmpRoot = if ($env:TEMP) { $env:TEMP } else { [IO.Path]::GetTempPath() }
$work = Join-Path $tmpRoot ("sanmi-user-config-test-" + [Guid]::NewGuid().ToString('N'))
$src = Join-Path $work 'release'
New-Item -ItemType Directory -Force -Path $src | Out-Null
# The new release's default: standard romaji, default keys, CRLF.
$defaultText = "# sanmi settings.`r`n[layout.japanese]`r`ntable = `"romaji.txt`"`r`n`r`n[keys]`r`nfocus_next = [`"Right`"]`r`n"
[IO.File]::WriteAllText((Join-Path $src 'default.toml'), $defaultText, [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText((Join-Path $src 'gogyo.txt'), "release gogyo`r`n")
[IO.File]::WriteAllText((Join-Path $src 'romaji.txt'), "release romaji`r`n")
$default = Join-Path $src 'default.toml'
$tables = @((Join-Path $src 'gogyo.txt'), (Join-Path $src 'romaji.txt'))

# The user's settings: gogyo, custom focus keys, comments, LF, no final tricks.
$userText = "# my settings`n[layout.japanese]`ntable = `"gogyo.txt`"   # keep gogyo`n`n[layout.chinese.remap]`nA = `"Q`"`nQ = `"A`"`n`n[keys]`nfocus_next = [`"Right`", `"Ctrl+L`"]`nfocus_prev = [`"Left`", `"Ctrl+H`"]`n"
$cases = @(
    @{ Name = 'LF';         Bytes = [Text.UTF8Encoding]::new($false).GetBytes($userText) },
    @{ Name = 'CRLF';       Bytes = [Text.UTF8Encoding]::new($false).GetBytes($userText.Replace("`n", "`r`n")) },
    @{ Name = 'LF with BOM'; Bytes = ([byte[]](0xEF, 0xBB, 0xBF)) + [Text.UTF8Encoding]::new($false).GetBytes($userText) }
)
$i = 0
foreach ($c in $cases) {
    $i++
    $cfg = Join-Path $work "appdata$i\sanmi"
    New-Item -ItemType Directory -Force -Path $cfg | Out-Null
    $user = Join-Path $cfg 'config.toml'
    [IO.File]::WriteAllBytes($user, $c.Bytes)
    [IO.File]::WriteAllText((Join-Path $cfg 'gogyo.txt'), "my edited gogyo`n")
    $before = Hash $user
    $tableBefore = Hash (Join-Path $cfg 'gogyo.txt')
    $stampBefore = (Get-Item -LiteralPath $user).LastWriteTimeUtc

    # Two "updates" in a row, as the self-update runs the installer.
    Install-SanmiUserSettings -ConfigDir $cfg -DefaultConfig $default -Tables $tables
    Install-SanmiUserSettings -ConfigDir $cfg -DefaultConfig $default -Tables $tables

    if ((Hash $user) -ne $before) { Fail "$($c.Name): config.toml changed by the update" }
    elseif ((Get-Item -LiteralPath $user).LastWriteTimeUtc -ne $stampBefore) { Fail "$($c.Name): config.toml was rewritten (timestamp changed)" }
    else { Ok "$($c.Name): existing config.toml kept byte-for-byte ($($before.Substring(0,8)))" }
    if ((Hash (Join-Path $cfg 'gogyo.txt')) -ne $tableBefore) { Fail "$($c.Name): user's gogyo.txt changed" }
    else { Ok "$($c.Name): existing gogyo.txt kept" }
    if (-not (Test-Path -LiteralPath (Join-Path $cfg 'romaji.txt'))) { Fail "$($c.Name): missing romaji.txt not added" }
    $extra = @(Get-ChildItem -LiteralPath $cfg -Force -File | Where-Object { $_.Name -notin @('config.toml', 'gogyo.txt', 'romaji.txt') })
    if ($extra.Count -gt 0) { Fail "$($c.Name): unexpected files: $($extra.Name -join ', ')" }
}

# First install: no config.toml yet -> default.toml is copied.
$fresh = Join-Path $work 'fresh\sanmi'
Install-SanmiUserSettings -ConfigDir $fresh -DefaultConfig $default -Tables $tables
if ((Hash (Join-Path $fresh 'config.toml')) -eq (Hash $default)) { Ok 'first install writes default.toml as config.toml' }
else { Fail 'first install did not write default.toml' }

# -Force still overwrites (explicit reset by the user).
$forced = Join-Path $work 'forced\sanmi'
New-Item -ItemType Directory -Force -Path $forced | Out-Null
[IO.File]::WriteAllBytes((Join-Path $forced 'config.toml'), $cases[0].Bytes)
Install-SanmiUserSettings -ConfigDir $forced -DefaultConfig $default -Tables $tables -Force
if ((Hash (Join-Path $forced 'config.toml')) -eq (Hash $default)) { Ok '-Force overwrites config.toml' }
else { Fail '-Force did not overwrite config.toml' }

Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
if ($failed) { exit 1 }
Write-Host 'all ok' -ForegroundColor Green
exit 0
