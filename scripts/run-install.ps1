<#
.SYNOPSIS
    Installs the sanmi build in this folder, smoke-tests it, and rolls back to
    the previously installed build if the smoke test fails.

.DESCRIPTION
    The visible wrapper used on a test machine (start it with
    launch-install.cmd). Steps:

    1. Copies the currently installed build (%ProgramFiles%\sanmi) to
       .\previous, so it can be reinstalled.
    2. Runs install.ps1 (one UAC prompt).
    3. Runs tools\smoke\smoke.ps1 (copied next to this script in the CI
       artifact): types into a fresh test window for a few seconds. Opt out
       with -NoSmoke, a file named "no-smoke" in this folder, or
       SANMI_NO_SMOKE=1.
    4. If the smoke test FAILs: installs .\previous again (a second UAC
       prompt) unless -NoRollback. An ERROR (the test could not run) keeps
       the new build.

    Writes install.log, install.result.json, smoke.json and, last of all,
    install.exit:
        0  installed (smoke PASS, skipped, or ERROR: see install.result.json)
        1  install failed
        3  smoke FAIL; rolled back to the previous build
        4  smoke FAIL; not rolled back (no previous build, -NoRollback, or
           the rollback failed)

.PARAMETER NoSmoke
    Skip the smoke test (and so the rollback).

.PARAMETER NoRollback
    Keep the new build even if the smoke test fails.

.PARAMETER SmokeTarget
    Passed to smoke.ps1 -Target (auto | richedit | notepad).
#>
[CmdletBinding()]
param(
    [switch]$NoSmoke,
    [switch]$NoRollback,
    [string]$SmokeTarget = 'auto'
)

$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $here
$log = Join-Path $here 'install.log'
$exitFile = Join-Path $here 'install.exit'
$resultFile = Join-Path $here 'install.result.json'
$smokeFile = Join-Path $here 'smoke.json'
$previous = Join-Path $here 'previous'
$installedFile = Join-Path $here 'installed.txt'
$installDir = Join-Path $env:ProgramFiles 'sanmi'
Remove-Item -LiteralPath $exitFile, $resultFile, $smokeFile -Force -ErrorAction SilentlyContinue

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

function Invoke-Smoke([string]$out) {
    $smoke = Join-Path $here 'smoke.ps1'
    if (-not (Test-Path -LiteralPath $smoke)) { $smoke = Join-Path $here '..\tools\smoke\smoke.ps1' }
    if (-not (Test-Path -LiteralPath $smoke)) { return $null }
    $exe = (Get-Process -Id $PID).Path
    & $exe -NoProfile -ExecutionPolicy Bypass -File $smoke -Target $SmokeTarget -OutFile $out | Out-Null
    if (-not (Test-Path -LiteralPath $out)) { return $null }
    return (Get-Content -LiteralPath $out -Raw -Encoding UTF8 | ConvertFrom-Json)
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
    smoke = 'skipped'
    smoke_report = $null
    rolled_back = $false
    rollback_exit = $null
    smoke_after_rollback = $null
    exit = 1
}

# 1. Keep the installed build for a rollback.
$skipSmoke = $NoSmoke -or (Test-Path -LiteralPath (Join-Path $here 'no-smoke')) -or $env:SANMI_NO_SMOKE -eq '1'
if (-not $skipSmoke -and (Test-Path -LiteralPath (Join-Path $installDir 'sanmi.dll'))) {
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
    # 3. Smoke test.
    if ($skipSmoke) {
        Log 'smoke test skipped'
    } else {
        Log 'smoke test (types into a test window for a few seconds)...'
        $report = Invoke-Smoke $smokeFile
        if ($null -eq $report) {
            $result.smoke = 'ERROR'
            Log 'smoke test did not produce a report'
        } else {
            $result.smoke = $report.result
            $result.smoke_report = $report
            foreach ($c in $report.cases) { Log ("  [{0}] {1}  {2}" -f $(if ($c.ok) { 'ok' } elseif ($null -eq $c.ok) { '--' } else { 'NG' }), $c.name, $c.actual) }
            if ($report.leaked) { Log "  leaked to the app: $($report.leaked -join ', ')" }
            if ($report.error) { Log "  error: $($report.error)" }
            Log "smoke: $($report.result)"
        }
        # 4. Roll back on FAIL.
        if ($result.smoke -eq 'FAIL') {
            $result.exit = 4
            if ($NoRollback) {
                Log 'smoke FAIL; -NoRollback: keeping the new build'
            } elseif (-not (Test-Path -LiteralPath (Join-Path $previous 'sanmi.dll'))) {
                Log 'smoke FAIL; no previous build to roll back to'
            } else {
                Log "smoke FAIL; rolling back to $($result.previous) (UAC)"
                $rc = Invoke-Install -Source $previous
                $result.rollback_exit = $rc
                if ($rc -eq 0) {
                    $result.rolled_back = $true
                    $result.exit = 3
                    Set-Content -LiteralPath $installedFile -Value (Get-Source $previous) -Encoding ascii
                    $after = Invoke-Smoke (Join-Path $here 'smoke-rollback.json')
                    if ($after) { $result.smoke_after_rollback = $after.result }
                    Log "rolled back; smoke on the previous build: $($result.smoke_after_rollback)"
                } else {
                    Log "rollback failed (exit $rc)"
                }
            }
        }
    }
}

$ended = Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'
$result.ended = $ended
$result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $resultFile -Encoding UTF8
"=== sanmi $version install end $ended exit=$($result.exit) smoke=$($result.smoke) ===" | Out-File -FilePath $log -Append -Encoding utf8
Set-Content -LiteralPath $exitFile -Value $result.exit -Encoding ascii
if ($result.exit -ne 0) {
    Write-Host "Install exit $($result.exit) (see install.log). This window will close in 20 seconds." -ForegroundColor Red
    Start-Sleep -Seconds 20
}
