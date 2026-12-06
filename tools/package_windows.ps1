<#
.SYNOPSIS
    Copies the built IME, settings screen, dictionaries and docs into a folder.

.DESCRIPTION
    Used by CI and by the release workflow. Run after
    `cargo build -p sanmi-tsf -p sanmi-settings --release` and the
    dictionary build scripts, from the repository root.

.PARAMETER OutDir
    Destination folder (created or reused). Files already there are overwritten.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OutDir
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Copy-Need([string]$src) {
    if (-not (Test-Path -LiteralPath $src)) {
        throw "missing: $src"
    }
    Copy-Item -LiteralPath $src -Destination $OutDir -Force
}

function Copy-IfExists([string]$src) {
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination $OutDir -Force
    }
}

Copy-Need (Join-Path $root 'target/release/sanmi.dll')
Copy-Need (Join-Path $root 'target/release/sanmi-settings.exe')
Copy-Need (Join-Path $root 'assets/icon/sanmi.ico')
Get-ChildItem (Join-Path $root 'scripts') -Filter *.ps1 | ForEach-Object { Copy-Need $_.FullName }
Get-ChildItem (Join-Path $root 'scripts') -Filter *.cmd | ForEach-Object { Copy-Need $_.FullName }
Copy-Need (Join-Path $root 'tools/smoke/smoke.ps1')
Copy-Need (Join-Path $root 'config/default.toml')
Copy-Need (Join-Path $root 'crates/sanmi-engine/data/gogyo.txt')
Copy-Need (Join-Path $root 'crates/sanmi-engine/data/romaji.txt')

$dict = Join-Path $root 'target/dict'
if (-not (Test-Path -LiteralPath $dict)) { throw "missing: $dict" }
Get-ChildItem -LiteralPath $dict -File | ForEach-Object { Copy-Need $_.FullName }

foreach ($name in 'README.md', 'README.ja.md', 'LICENSE', 'THIRD_PARTY_NOTICES.md', 'CHANGELOG.md') {
    Copy-IfExists (Join-Path $root $name)
}

Write-Host "packaged into $OutDir"
