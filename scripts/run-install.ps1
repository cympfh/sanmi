<#
.SYNOPSIS
    Installs the sanmi build in this folder, after saving the currently
    installed build to .\previous so it can be restored later.

.DESCRIPTION
    The visible wrapper used on a test machine (start it with
    launch-install.cmd). Steps:

    1. Copies the currently installed build (%ProgramFiles%\sanmi) to
       .\previous, so rollback.cmd can reinstall it.
    2. Runs install.ps1 (one UAC prompt).

    This script does not run the smoke test or roll back by itself. To test
    the new build, run smoke.ps1 (or smoke.cmd) when the keyboard is free.
    To restore the saved build, run rollback.cmd.

    Writes install.log, install.result.json and, last of all, install.exit:
        0  installed
        1  install failed

.PARAMETER (none)
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $here
$log = Join-Path $here 'install.log'
$exitFile = Join-Path $here 'install.exit'
$resultFile = Join-Path $here 'install.result.json'
$previous = Join-Path $here 'previous'
$installedFile = Join-Path $here 'installed.txt'
$installDir = Join-Path $env:ProgramFiles 'sanmi'
Remove-Item -LiteralPath $exitFile, $resultFile -Force -ErrorAction SilentlyContinue

function Log([string]$msg) {
    Write-Host $msg
    $msg | Out-File -FilePath $log -Append -Encoding utf8
}

function Get-Source([string]$dir) {
    $f = Join-Path $dir 'SOURCE.txt'
    if (Test-Path -LiteralPath $f) { return (Get-Content -LiteralPath $f -Raw).Trim() }
    return ''
}

# Writes one line to the host and to the UTF-8 log. (Tee-Object in Windows
# PowerShell 5.1 appends UTF-16, which mixed with Out-File -Encoding utf8
# and showed up as spaced letters when the log was read back.)
function Write-InstallLog([string]$line) {
    Write-Host $line
    $line | Out-File -FilePath $log -Append -Encoding utf8
}

# Runs install.ps1 (from this folder). Pass the previous build's folder as
# -Source; do not splat an array '@(-Source, path)' — on Windows PowerShell
# 5.1 that becomes a positional argument and install.ps1 rejects it.
function Invoke-Install {
    param([string]$Source = '')
    try {
        $script = Join-Path $here 'install.ps1'
        # -LogFile lets the elevated child append to this UTF-8 log; its
        # console is hidden, so nothing flashes unseen. The unelevated
        # output is still captured here.
        if ($Source) {
            & $script -Source $Source -LogFile $log *>&1 | ForEach-Object { Write-InstallLog "$_" }
        } else {
            & $script -LogFile $log *>&1 | ForEach-Object { Write-InstallLog "$_" }
        }
        $code = $LASTEXITCODE
        if ($null -eq $code) { $code = 0 }
    } catch {
        Write-InstallLog "$_"
        $code = 1
    }
    return $code
}

$source = Get-Source $here
. (Join-Path $here 'common.ps1')
$dllHere = Join-Path $here 'sanmi.dll'
$version = Get-SanmiVersion $dllHere
$started = Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'
"=== sanmi $version install start $started ($source) ===" | Out-File -FilePath $log -Encoding utf8
$result = [ordered]@{
    source = $source
    version = $version
    started = $started
    previous = $null
    install_exit = $null
    exit = 1
}

# 1. Keep the installed build so rollback.cmd can restore it.
if (Test-Path -LiteralPath (Join-Path $installDir 'sanmi.dll')) {
    try {
        if (Test-Path -LiteralPath $previous) { Remove-Item -LiteralPath $previous -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $previous | Out-Null
        Get-ChildItem -LiteralPath $installDir -File | Where-Object { $_.Name -notlike '*.old-*' } |
            ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $previous }
        $conf = Join-Path $previous 'config.toml'
        if (Test-Path -LiteralPath $conf) { Copy-Item -LiteralPath $conf -Destination (Join-Path $previous 'default.toml') }
        $was = if (Test-Path -LiteralPath $installedFile) { (Get-Content -LiteralPath $installedFile -Raw).Trim() } else { 'unknown' }
        Set-Content -LiteralPath (Join-Path $previous 'SOURCE.txt') -Value $was -Encoding ascii
        $result.previous = $was
        Log "previous build ($was) kept in $previous"
    } catch {
        Log "could not keep the previous build: $_"
        Remove-Item -LiteralPath $previous -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# 2. Install.
$code = Invoke-Install @()
$result.install_exit = $code
if ($code -ne 0) {
    $result.exit = 1
} else {
    Set-Content -LiteralPath $installedFile -Value $source -Encoding ascii
    $result.exit = 0
}

$ended = Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'
$result.ended = $ended
$result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $resultFile -Encoding UTF8
"=== sanmi $version install end $ended exit=$($result.exit) ===" | Out-File -FilePath $log -Append -Encoding utf8
Set-Content -LiteralPath $exitFile -Value $result.exit -Encoding ascii
if ($result.exit -ne 0) {
    Write-Host "Install exit $($result.exit) (see install.log). This window will close in 20 seconds." -ForegroundColor Red
    Start-Sleep -Seconds 20
}
