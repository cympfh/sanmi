<#
.SYNOPSIS
    Installs the sanmi IME for the current user.

.DESCRIPTION
    1. (one UAC prompt) copies sanmi.dll, the settings screen
       (sanmi-settings.exe), and sanmi.ico to "%ProgramFiles%\sanmi" and runs
       regsvr32, which registers the COM class and the TSF profile under HKLM.
       Windows only loads text services registered there.
    2. (no elevation) creates %APPDATA%\sanmi\config.toml and the kana tables,
       lets sandboxed apps read them, and adds sanmi to your input methods.

    Run from the folder that contains sanmi.dll (the CI artifact), or from a
    repository checkout after `cargo build -p sanmi-tsf --release`.

.PARAMETER Source
    Folder containing sanmi.dll. Default: this script's folder, then
    ..\target\release.

.PARAMETER Force
    Overwrite an existing %APPDATA%\sanmi\config.toml and kana tables.

.PARAMETER MachineOnly
    Internal: the elevated part.

.PARAMETER CheckSource
    Only resolve sanmi.dll from -Source (or the usual search path) and print
    it. No copy, no registration, no elevation. Used to test rollback args.

.PARAMETER LogFile
    UTF-8 log the elevated install appends to (used by run-install.ps1).
    When set, the UAC process is hidden and does not wait for a key.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install.ps1
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [Alias('s')][string]$Source = '',
    [Alias('f')][switch]$Force,
    [Alias('m')][switch]$MachineOnly,
    [switch]$CheckSource,
    [string]$LogFile = ''
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

function Find-File([string]$name, [string[]]$dirs) {
    foreach ($d in $dirs) {
        if (-not $d) { continue }
        $p = Join-Path $d $name
        if (Test-Path -LiteralPath $p) { return (Resolve-Path -LiteralPath $p).Path }
    }
    throw "Cannot find $name in: $($dirs -join ', ')"
}

$repo = Split-Path -Parent $PSScriptRoot
$dllDirs  = @($Source, $PSScriptRoot, (Join-Path $repo 'target\release'),
              (Join-Path $repo 'target\x86_64-pc-windows-msvc\release'))
$dataDirs = @($Source, $PSScriptRoot, (Join-Path $repo 'crates\sanmi-engine\data'))
$confDirs = @($Source, $PSScriptRoot, (Join-Path $repo 'config'))

$dll     = Find-File 'sanmi.dll' $dllDirs
if ($CheckSource) {
    Write-Output $dll
    exit 0
}
$version = Get-SanmiVersion $dll
$config  = Find-File 'default.toml' $confDirs
$settingsExe = $null
try { $settingsExe = Find-File 'sanmi-settings.exe' $dllDirs } catch { }
$iconDirs = @($Source, $PSScriptRoot, (Join-Path $repo 'assets\icon'))
$icon = $null
try { $icon = Find-File 'sanmi.ico' $iconDirs } catch { }
$tables  = @((Find-File 'gogyo.txt' $dataDirs), (Find-File 'romaji.txt' $dataDirs))
# Kana-kanji dictionary (optional: without it, conversion offers kana only).
$dictDirs = @($Source, $PSScriptRoot, (Join-Path $repo 'target\dict'))
$dictFiles = @()
foreach ($name in 'sanmi.dict', 'MOZC_LICENSE.txt', 'MOZC_DICTIONARY_README.txt', 'sanmi-zh.dict', 'ZH_DICT_LICENSES.txt', 'sanmi-en.dict', 'EN_DICT_LICENSES.txt', 'sanmi-ja-extra.dict', 'JA_EXTRA_DICT_LICENSES.txt') {
    try { $dictFiles += (Find-File $name $dictDirs) } catch { }
}

function Install-Machine {
    Write-Step "Installing sanmi $version to $InstallDir"
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $target = Join-Path $InstallDir 'sanmi.dll'
    $old = $null
    if (Test-Path -LiteralPath $target) {
        # A loaded DLL cannot be overwritten, but it can be renamed.
        $old = "$target.old-$(Get-Date -Format yyyyMMddHHmmss)"
        Move-Item -LiteralPath $target -Destination $old
        Write-Note "previous DLL moved to $(Split-Path -Leaf $old) (kept as the previous copy)"
    }
    try {
        Copy-Item -LiteralPath $dll -Destination $target
    } catch {
        if ($old -and (Test-Path -LiteralPath $old)) {
            Move-Item -LiteralPath $old -Destination $target -Force
            Write-Note 'copy failed; previous DLL restored'
        }
        throw
    }
    # Settings screen (optional; opened from the taskbar icon's menu).
    if ($settingsExe) {
        $exeTarget = Join-Path $InstallDir 'sanmi-settings.exe'
        if (Test-Path -LiteralPath $exeTarget) {
            # A running exe cannot be overwritten, but it can be renamed.
            try {
                Move-Item -LiteralPath $exeTarget -Destination "$exeTarget.old-$(Get-Date -Format yyyyMMddHHmmss)" -Force
            } catch {
                Write-Note "could not move aside sanmi-settings.exe: $_"
            }
        }
        Copy-Item -LiteralPath $settingsExe -Destination $exeTarget -Force
    } else {
        Write-Note 'sanmi-settings.exe not found; the settings screen is not installed'
    }
    if ($icon) {
        Copy-Item -LiteralPath $icon -Destination (Join-Path $InstallDir 'sanmi.ico') -Force
    } else {
        Write-Note 'sanmi.ico not found; the language bar will use the icon compiled into the DLL'
    }
    # Fallback settings for apps that cannot read %APPDATA%.
    Copy-Item -LiteralPath $config -Destination (Join-Path $InstallDir 'config.toml') -Force
    foreach ($t in $tables) { Copy-Item -LiteralPath $t -Destination $InstallDir -Force }
    foreach ($d in $dictFiles) {
        $dest = Join-Path $InstallDir (Split-Path -Leaf $d)
        if (Test-Path -LiteralPath $dest) {
            # A mapped file cannot be overwritten, but it can be renamed.
            try {
                Move-Item -LiteralPath $dest -Destination "$dest.old-$(Get-Date -Format yyyyMMddHHmmss)" -Force
            } catch {
                Write-Note "could not move aside $(Split-Path -Leaf $dest): $_"
            }
        }
        Copy-Item -LiteralPath $d -Destination $dest
    }
    if (-not ($dictFiles | Where-Object { $_ -like '*sanmi.dict' })) {
        Write-Note 'sanmi.dict not found; conversion will offer kana only'
    }
    if (-not ($dictFiles | Where-Object { $_ -like '*sanmi-zh.dict' })) {
        Write-Note 'sanmi-zh.dict not found; Chinese conversion will offer the letters only'
    }
    if (-not ($dictFiles | Where-Object { $_ -like '*sanmi-en.dict' })) {
        Write-Note 'sanmi-en.dict not found; Ctrl+E will offer the typed spelling only'
    }
    if (-not ($dictFiles | Where-Object { $_ -like '*sanmi-ja-extra.dict' })) {
        Write-Note 'sanmi-ja-extra.dict not found; Japanese conversion uses Mozc only (settings: 辞書を更新 can fetch it)'
    }
    # Keep the newest *.old-<stamp> for each file (one generation back);
    # delete older copies, or schedule a reboot deletion if they are in use.
    Remove-SanmiStaleOldFiles $InstallDir | Out-Null
    # %ProgramFiles% already grants read/execute to ALL APPLICATION PACKAGES;
    # make it explicit so the DLL loads into UWP / AppContainer apps.
    foreach ($sid in $AppContainerSids) {
        & icacls.exe $InstallDir /grant "${sid}:(OI)(CI)RX" /Q | Out-Null
    }
    Write-Step 'Registering (regsvr32)'
    $p = Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList '/s', "`"$target`"" -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "regsvr32 failed with exit code $($p.ExitCode)" }
    Write-Ok 'registered'
}

if ($MachineOnly) {
    if ($LogFile) { Set-SanmiLogFile $LogFile }
    try { Install-Machine; exit 0 }
    catch {
        Write-Host $_ -ForegroundColor Red
        Write-SanmiLog "$_"
        if (-not $LogFile) { Read-Host 'Press Enter to close' }
        exit 1
    }
}

# --- machine-wide part -------------------------------------------------------
if (Test-Admin) {
    Install-Machine
} else {
    Write-Step 'Machine-wide registration needs administrator rights once (UAC prompt)'
    $args2 = @('-MachineOnly', '-Source', "`"$(Split-Path -Parent $dll)`"")
    if ($LogFile) {
        # The elevated process's current directory may be System32; use a full path.
        $logDir = Split-Path -Parent $LogFile
        $logName = Split-Path -Leaf $LogFile
        if ($logDir -and (Test-Path -LiteralPath $logDir)) {
            $LogFile = Join-Path (Resolve-Path -LiteralPath $logDir).Path $logName
        }
        $args2 += @('-LogFile', "`"$LogFile`"")
    }
    $code = Invoke-Elevated -script $PSCommandPath -arguments $args2 -Hidden:([bool]$LogFile)
    if ($code -ne 0) { throw "elevated install failed (exit code $code)" }
    Write-Ok 'registered'
}

# --- per-user part (no elevation) -------------------------------------------
Write-Step "Settings in $ConfigDir"
New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
$userConfig = Join-Path $ConfigDir 'config.toml'
if ($Force -or -not (Test-Path -LiteralPath $userConfig)) {
    Copy-Item -LiteralPath $config -Destination $userConfig -Force
    Write-Ok 'config.toml written'
} else {
    Write-Note 'config.toml exists; kept (use -Force to overwrite)'
}
foreach ($t in $tables) {
    $dest = Join-Path $ConfigDir (Split-Path -Leaf $t)
    if ($Force -or -not (Test-Path -LiteralPath $dest)) { Copy-Item -LiteralPath $t -Destination $dest -Force }
}
# The IME runs inside every app, including sandboxed ones; let them read the settings.
foreach ($sid in $AppContainerSids) {
    & icacls.exe $ConfigDir /grant "${sid}:(OI)(CI)RX" /Q | Out-Null
}
Write-Ok 'sandboxed apps can read the settings'

Write-Step 'Adding sanmi to your input methods'
if (Invoke-InstallLayoutOrTip $SanmiTip 0) {
    Write-Ok 'added under Japanese. Switch with Win+Space.'
} else {
    Write-Note 'InstallLayoutOrTip failed; add it in Settings > Time & language > Language & region > Japanese > Keyboards.'
}
Write-Host ''
Write-Host "Done. sanmi $version installed. Apps that were already open pick up sanmi after a restart." -ForegroundColor Green
