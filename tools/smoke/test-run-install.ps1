<#
.SYNOPSIS
    Dry test of the rollback argument passing used by run-install.ps1.

.DESCRIPTION
    Does not install anything and does not prompt for UAC. Creates a fake
    "previous" folder with a dummy sanmi.dll and calls install.ps1 the same
    way run-rollback.ps1 does (install.ps1 -Source <dir> -CheckSource), and
    also calls run-rollback.ps1 -Previous <dir> -CheckSource. Also checks
    that the old array splat (which made rollback fail) is rejected.

    Exit 0 on success, 1 on failure. Run from CI on windows-latest.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$install = Join-Path $root 'scripts\install.ps1'
if (-not (Test-Path -LiteralPath $install)) {
    # When this file sits next to install.ps1 in the CI artifact.
    $here = $PSScriptRoot
    foreach ($c in @(
        (Join-Path $here '..\..\scripts\install.ps1'),
        (Join-Path $here '..\install.ps1'),
        (Join-Path $here 'install.ps1')
    )) {
        if (Test-Path -LiteralPath $c) { $install = (Resolve-Path -LiteralPath $c).Path; break }
    }
}
if (-not (Test-Path -LiteralPath $install)) { throw "install.ps1 not found (looked from $PSScriptRoot)" }

$work = Join-Path $env:TEMP ("sanmi-rollback-test-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
$prev = Join-Path $work 'previous'
New-Item -ItemType Directory -Force -Path $prev | Out-Null
# A dummy file is enough: -CheckSource only looks up sanmi.dll.
Set-Content -LiteralPath (Join-Path $prev 'sanmi.dll') -Value 'dummy' -Encoding ascii

$failed = $false
function Fail([string]$msg) { $script:failed = $true; Write-Host "FAIL: $msg" -ForegroundColor Red }
function Ok([string]$msg) { Write-Host "ok: $msg" -ForegroundColor Green }

# 1. The way run-rollback.ps1 calls install.ps1: a named -Source.
$out = & $install -Source $prev -CheckSource 2>&1
$code = $LASTEXITCODE
$resolved = ($out | Out-String).Trim()
if ($code -ne 0) { Fail "named -Source exited $code : $out" }
elseif ($resolved -ne (Join-Path $prev 'sanmi.dll') -and $resolved -ne ((Resolve-Path (Join-Path $prev 'sanmi.dll')).Path)) {
    # Compare both raw and resolved; install.ps1 prints the resolved path.
    $expect = (Resolve-Path (Join-Path $prev 'sanmi.dll')).Path
    if ($resolved -ne $expect) { Fail "named -Source printed '$resolved', expected '$expect'" }
    else { Ok "named -Source binds and resolves sanmi.dll" }
} else { Ok "named -Source binds and resolves sanmi.dll" }

# 2. A helper with the same signature run-install used to have, called the
#    same way. Windows PowerShell 5.1 passes the folder as a positional
#    argument; install.ps1 has no positional parameter and must reject it.
function Invoke-Install-OldStyle([string[]]$arguments) {
    & $install @arguments -CheckSource
}
$oldError = $null
$code = 0
try {
    $oldOut = Invoke-Install-OldStyle @('-Source', $prev) 2>&1
    $code = $LASTEXITCODE
    if ($null -eq $code) { $code = 0 }
} catch {
    $oldError = "$_"
    $code = 1
}
if ($code -eq 0 -and -not $oldError) {
    Fail "old array splat unexpectedly succeeded (output: $oldOut). rollback would have been wrong or flaky."
} else {
    $msg = if ($oldError) { $oldError } else { "$oldOut" }
    if ($msg -match '位置指定|positional|PositionalParameterNotFound') {
        Ok "old array splat is rejected as a positional argument (the 39bfe2f bug)"
    } else {
        Ok "old array splat failed as expected: $msg"
    }
}

# 3. run-rollback.ps1 -CheckSource uses the same named -Source (no UAC).
$rollback = Join-Path $root 'scripts\run-rollback.ps1'
if (-not (Test-Path -LiteralPath $rollback)) {
    foreach ($c in @(
        (Join-Path (Split-Path -Parent $install) 'run-rollback.ps1'),
        (Join-Path $here '..\..\scripts\run-rollback.ps1'),
        (Join-Path $here 'run-rollback.ps1')
    )) {
        if (Test-Path -LiteralPath $c) { $rollback = (Resolve-Path -LiteralPath $c).Path; break }
    }
}
if (-not (Test-Path -LiteralPath $rollback)) {
    Fail "run-rollback.ps1 not found (looked from $PSScriptRoot)"
} else {
    $rbOut = & $rollback -Previous $prev -CheckSource 2>&1
    $rbCode = $LASTEXITCODE
    $rbResolved = ($rbOut | Out-String).Trim()
    $expect = (Resolve-Path (Join-Path $prev 'sanmi.dll')).Path
    if ($rbCode -ne 0) { Fail "run-rollback -CheckSource exited $rbCode : $rbOut" }
    elseif ($rbResolved -ne $expect -and $rbResolved -ne (Join-Path $prev 'sanmi.dll')) {
        Fail "run-rollback -CheckSource printed '$rbResolved', expected '$expect'"
    } else { Ok "run-rollback -CheckSource binds and resolves sanmi.dll" }
}

# 4. Missing previous folder is rejected without elevation.
$missing = Join-Path $work 'no-such-previous'
$missOut = $null
$missCode = 0
$missError = $null
try {
    $missOut = & $rollback -Previous $missing -CheckSource 2>&1
    $missCode = $LASTEXITCODE
    if ($null -eq $missCode) { $missCode = 0 }
} catch {
    $missError = "$_"
    $missCode = 1
}
if ($missCode -eq 0 -and -not $missError) {
    Fail "run-rollback -CheckSource unexpectedly succeeded with a missing previous folder: $missOut"
} else { Ok "run-rollback -CheckSource rejects a missing previous folder without UAC" }

Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
if ($failed) { exit 1 }
Write-Host 'all rollback-arg checks passed'
exit 0
