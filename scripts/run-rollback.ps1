<#
.SYNOPSIS
    Reinstalls the build saved in .\previous (one UAC prompt).

.DESCRIPTION
    Used after a manual smoke test (smoke.ps1 / smoke.cmd) when the new
    build should be undone. Start it with rollback.cmd from the same
    folder as the last install.

    Writes rollback.log, rollback.result.json and, last of all,
    rollback.exit:
        0  rolled back
        1  failed (no previous build, or install failed)

.PARAMETER Previous
    Folder containing the saved build (must contain sanmi.dll). Default:
    .\previous next to this script.

.PARAMETER CheckSource
    Only resolve sanmi.dll from the previous folder and print it. No
    copy, no registration, no elevation. Used by CI to test the calling
    convention (the same named -Source as a real rollback).
#>
[CmdletBinding()]
param(
    [string]$Previous = '',
    [switch]$CheckSource
)

$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $here
if (-not $Previous) { $Previous = Join-Path $here 'previous' }
$install = Join-Path $here 'install.ps1'

if ($CheckSource) {
    $ErrorActionPreference = 'Stop'
    if (-not (Test-Path -LiteralPath (Join-Path $Previous 'sanmi.dll'))) {
        throw "no previous build in $Previous"
    }
    & $install -Source $Previous -CheckSource
    exit $LASTEXITCODE
}

$log = Join-Path $here 'rollback.log'
$exitFile = Join-Path $here 'rollback.exit'
$resultFile = Join-Path $here 'rollback.result.json'
$installedFile = Join-Path $here 'installed.txt'
Remove-Item -LiteralPath $exitFile, $resultFile -Force -ErrorAction SilentlyContinue

function Write-RollbackLog([string]$line) {
    Write-Host $line
    $line | Out-File -FilePath $log -Append -Encoding utf8
}

function Get-Source([string]$dir) {
    $f = Join-Path $dir 'SOURCE.txt'
    if (Test-Path -LiteralPath $f) { return (Get-Content -LiteralPath $f -Raw).Trim() }
    return ''
}

. (Join-Path $here 'common.ps1')
$was = Get-Source $Previous
$started = Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'
"=== sanmi rollback start $started (to $was) ===" | Out-File -FilePath $log -Encoding utf8
$result = [ordered]@{
    previous = $was
    started = $started
    rollback_exit = $null
    exit = 1
}

if (-not (Test-Path -LiteralPath (Join-Path $Previous 'sanmi.dll'))) {
    Write-RollbackLog "no previous build in $Previous"
    $result.exit = 1
} else {
    Write-RollbackLog "rolling back to $was (UAC)"
    try {
        & $install -Source $Previous -LogFile $log *>&1 | ForEach-Object { Write-RollbackLog "$_" }
        $code = $LASTEXITCODE
        if ($null -eq $code) { $code = 0 }
    } catch {
        Write-RollbackLog "$_"
        $code = 1
    }
    $result.rollback_exit = $code
    if ($code -eq 0) {
        $result.exit = 0
        Set-Content -LiteralPath $installedFile -Value $was -Encoding ascii
        Write-RollbackLog "rolled back to $was"
    } else {
        Write-RollbackLog "rollback failed (exit $code)"
        $result.exit = 1
    }
}

$ended = Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'
$result.ended = $ended
$result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $resultFile -Encoding UTF8
"=== sanmi rollback end $ended exit=$($result.exit) ===" | Out-File -FilePath $log -Append -Encoding utf8
Set-Content -LiteralPath $exitFile -Value $result.exit -Encoding ascii
if ($result.exit -ne 0) {
    Write-Host "Rollback exit $($result.exit) (see rollback.log). This window will close in 20 seconds." -ForegroundColor Red
    Start-Sleep -Seconds 20
}
