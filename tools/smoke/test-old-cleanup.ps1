<#
.SYNOPSIS
    Tests Remove-SanmiStaleOldFiles (keep one generation, delete older).

.DESCRIPTION
    Does not install anything and does not prompt for UAC. Uses a temp
    folder of dummy *.old-<stamp> files. The in-use path is tested with a
    hook, not MoveFileEx.

    Exit 0 on success, 1 on failure. Run from CI on windows-latest.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$common = Join-Path $here '..\..\scripts\common.ps1'
if (-not (Test-Path -LiteralPath $common)) {
    foreach ($c in @(
        (Join-Path $here '..\common.ps1'),
        (Join-Path $here 'common.ps1')
    )) {
        if (Test-Path -LiteralPath $c) { $common = (Resolve-Path -LiteralPath $c).Path; break }
    }
}
if (-not (Test-Path -LiteralPath $common)) { throw "common.ps1 not found (looked from $PSScriptRoot)" }
. $common

$failed = $false
function Fail([string]$msg) { $script:failed = $true; Write-Host "FAIL: $msg" -ForegroundColor Red }
function Ok([string]$msg) { Write-Host "ok: $msg" -ForegroundColor Green }

function New-OldFile([string]$dir, [string]$name) {
    $p = Join-Path $dir $name
    Set-Content -LiteralPath $p -Value $name -Encoding ascii
    return $p
}

$work = Join-Path $env:TEMP ("sanmi-old-cleanup-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
# $env:TEMP may be an 8.3 path; Get-ChildItem returns the long path.
$work = (Get-Item -LiteralPath $work).FullName
try {
    # Three generations of the DLL, two of the settings exe, one of a dict,
    # plus a file that must be left alone.
    New-OldFile $work 'sanmi.dll.old-20261201000000' | Out-Null
    New-OldFile $work 'sanmi.dll.old-20261205000000' | Out-Null
    New-OldFile $work 'sanmi.dll.old-20261206121700' | Out-Null
    New-OldFile $work 'sanmi-settings.exe.old-20261101000000' | Out-Null
    New-OldFile $work 'sanmi-settings.exe.old-20261201000000' | Out-Null
    New-OldFile $work 'sanmi.dict.old-20261206100000' | Out-Null
    New-OldFile $work 'readme.txt' | Out-Null
    New-OldFile $work 'not-an-old-file.old' | Out-Null

    # Stamp in the name wins over LastWriteTime: make the oldest DLL look newer on disk.
    (Get-Item -LiteralPath (Join-Path $work 'sanmi.dll.old-20261201000000')).LastWriteTime = (Get-Date).AddDays(1)

    $script:scheduled = New-Object System.Collections.Generic.List[string]
    # First run: all deletes succeed.
    $results = @(Remove-SanmiStaleOldFiles -Directory $work)
    $kept = @($results | Where-Object { $_.Action -eq 'kept' } | ForEach-Object { $_.Name } | Sort-Object)
    $deleted = @($results | Where-Object { $_.Action -eq 'deleted' } | ForEach-Object { $_.Name } | Sort-Object)
    $expectKept = @(
        'sanmi-settings.exe.old-20261201000000',
        'sanmi.dict.old-20261206100000',
        'sanmi.dll.old-20261206121700'
    )
    $expectDeleted = @(
        'sanmi-settings.exe.old-20261101000000',
        'sanmi.dll.old-20261201000000',
        'sanmi.dll.old-20261205000000'
    )
    if (@($kept | Compare-Object $expectKept).Count -ne 0) {
        Fail "kept '$($kept -join ', ')', expected '$($expectKept -join ', ')'"
    } else { Ok 'kept the newest .old copy of each file (by stamp, not mtime)' }
    if (@($deleted | Compare-Object $expectDeleted).Count -ne 0) {
        Fail "deleted '$($deleted -join ', ')', expected '$($expectDeleted -join ', ')'"
    } else { Ok 'deleted copies two or more generations back' }
    foreach ($name in $expectKept + @('readme.txt', 'not-an-old-file.old')) {
        if (-not (Test-Path -LiteralPath (Join-Path $work $name))) { Fail "should still exist: $name" }
    }
    foreach ($name in $expectDeleted) {
        if (Test-Path -LiteralPath (Join-Path $work $name)) { Fail "should have been deleted: $name" }
    }
    if (-not (Test-Path -LiteralPath (Join-Path $work 'readme.txt'))) { Fail 'unrelated readme.txt was removed' }
    else { Ok 'left unrelated files alone' }

    # Second run on a fresh set: a stale file cannot be deleted; schedule it.
    $work2 = Join-Path $work 'locked'
    New-Item -ItemType Directory -Force -Path $work2 | Out-Null
    New-OldFile $work2 'sanmi.dll.old-20260101000000' | Out-Null
    New-OldFile $work2 'sanmi.dll.old-20260201000000' | Out-Null
    $stale = Join-Path $work2 'sanmi.dll.old-20260101000000'
    $onInUse = {
        param($Path)
        $script:scheduled.Add($Path) | Out-Null
        return $true
    }
    # Force the delete to fail by opening the stale file exclusively, then
    # also use the hook so we do not write PendingFileRenameOperations.
    $fs = [System.IO.File]::Open($stale, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::None)
    try {
        $r2 = @(Remove-SanmiStaleOldFiles -Directory $work2 -OnInUse $onInUse)
    } finally {
        $fs.Close()
    }
    $scheduledItems = @($r2 | Where-Object { $_.Action -eq 'scheduled' })
    function Get-LongPath([string]$p) {
        if (Test-Path -LiteralPath $p) { return (Get-Item -LiteralPath $p).FullName }
        return [System.IO.Path]::GetFullPath($p)
    }
    if ($scheduled.Count -ne 1 -or ((Get-LongPath $scheduled[0]) -ine (Get-LongPath $stale))) {
        Fail "OnInUse got '$($scheduled -join ', ')', expected '$stale'"
    } elseif ($scheduledItems.Count -ne 1) {
        Fail "expected one scheduled result, got $(($r2 | ForEach-Object { $_.Action + ':' + $_.Name }) -join ', ')"
    } else { Ok 'in-use stale file is scheduled for delete-on-reboot' }
    if (-not (Test-Path -LiteralPath $stale)) { Fail 'in-use stale file was removed instead of scheduled' }
    if (-not (Test-Path -LiteralPath (Join-Path $work2 'sanmi.dll.old-20260201000000'))) {
        Fail 'newest generation was deleted'
    }
    $msg = $scheduledItems[0].Message
    if ($msg -notlike '*sanmi.dll.old-20260101000000*') {
        Fail "scheduled-delete message did not include the file name (got: $msg)"
    } elseif ($msg -like 'could not delete :*' -or $msg -like 'could not delete (*') {
        Fail "file name was empty in the message (the `$_.Name shadowing bug): $msg"
    } else { Ok 'scheduled-delete message includes the file name' }

    # Hook returns false: message still includes the name (not empty).
    $work3 = Join-Path $work 'fail'
    New-Item -ItemType Directory -Force -Path $work3 | Out-Null
    New-OldFile $work3 'sanmi.dll.old-20260101000000' | Out-Null
    New-OldFile $work3 'sanmi.dll.old-20260201000000' | Out-Null
    $stale3 = Join-Path $work3 'sanmi.dll.old-20260101000000'
    $fs3 = [System.IO.File]::Open($stale3, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::None)
    try {
        $r3 = @(Remove-SanmiStaleOldFiles -Directory $work3 -OnInUse { param($Path) return $false })
    } finally {
        $fs3.Close()
    }
    $failedItems = @($r3 | Where-Object { $_.Action -eq 'failed' })
    if ($failedItems.Count -ne 1) {
        Fail "expected one failed result, got $(($r3 | ForEach-Object { $_.Action + ':' + $_.Name }) -join ', ')"
    }
    $msg3 = $failedItems[0].Message
    if ($msg3 -notlike '*sanmi.dll.old-20260101000000*') {
        Fail "failed-delete message did not include the file name (got: $msg3)"
    } elseif ($msg3 -like 'could not delete :*' -or $msg3 -like 'could not delete (*') {
        Fail "file name was empty in the failed-delete message: $msg3"
    } else { Ok 'failed-delete message includes the file name (no `$_ shadowing)' }

    # Empty directory and missing directory do not throw.
    $empty = Join-Path $work 'empty'
    New-Item -ItemType Directory -Force -Path $empty | Out-Null
    $rEmpty = @(Remove-SanmiStaleOldFiles -Directory $empty)
    $rMissing = @(Remove-SanmiStaleOldFiles -Directory (Join-Path $work 'missing-dir'))
    if ($rEmpty.Count -eq 0 -and $rMissing.Count -eq 0) { Ok 'empty or missing directories are a no-op' }
    else { Fail 'empty/missing directories should return no results' }

    if ((Get-SanmiOldBackupOriginalName 'sanmi.dll.old-20261206121700') -ne 'sanmi.dll') {
        Fail 'Get-SanmiOldBackupOriginalName did not strip the stamp'
    } elseif ($null -ne (Get-SanmiOldBackupOriginalName 'sanmi.dll.old')) {
        Fail 'Get-SanmiOldBackupOriginalName accepted a name with no stamp'
    } else { Ok 'backup name parsing' }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failed) { exit 1 }
Write-Host 'all old-file cleanup checks passed'
exit 0
