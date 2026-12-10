# Shared definitions for install.ps1 / uninstall.ps1. Dot-source only.

$SanmiClsid   = '{89751E2F-34BB-47B6-A0A9-3CE45C8EBB1B}'
$SanmiProfile = '{73D3CC0C-BFE0-48B4-83F1-60F4A13D3B6E}'
$SanmiLangId  = '0411'   # Japanese
$SanmiTip     = "${SanmiLangId}:$SanmiClsid$SanmiProfile"

$InstallDir = Join-Path $env:ProgramFiles 'sanmi'
$ConfigDir  = Join-Path $env:APPDATA 'sanmi'

# SIDs that sandboxed processes run as:
#   S-1-15-2-1  ALL APPLICATION PACKAGES (UWP / AppContainer, e.g. Start search, Settings)
#   S-1-15-2-2  ALL RESTRICTED APPLICATION PACKAGES (less privileged AppContainers)
$AppContainerSids = @('*S-1-15-2-1', '*S-1-15-2-2')

# Optional UTF-8 log path used by the elevated installer so its output is not
# trapped in a flashing UAC window. Set only in the elevated child.
$script:SanmiLogFile = $null

function Set-SanmiLogFile([string]$path) { $script:SanmiLogFile = $path }

function Write-SanmiLog([string]$msg) {
    if (-not $script:SanmiLogFile) { return }
    $msg | Out-File -FilePath $script:SanmiLogFile -Append -Encoding utf8
}

function Write-Step([string]$msg) { Write-Host "==> $msg" -ForegroundColor Cyan; Write-SanmiLog "==> $msg" }
function Write-Ok([string]$msg)   { Write-Host "    $msg" -ForegroundColor Green; Write-SanmiLog "    $msg" }
function Write-Note([string]$msg) { Write-Host "    $msg" -ForegroundColor Yellow; Write-SanmiLog "    $msg" }

# FileVersion from the DLL's VERSIONINFO (Cargo version plus the git commit, e.g. 0.1.0+3c9a2ca).
function Get-SanmiVersion([string]$DllPath) {
    if (-not $DllPath -or -not (Test-Path -LiteralPath $DllPath)) { return 'unknown' }
    try {
        $v = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($DllPath).FileVersion
        if ($v -and $v.Trim() -and $v.Trim() -notmatch '^0(\.0)+$') { return $v.Trim() }
    } catch {}
    return 'unknown'
}

function Test-Admin {
    $p = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# input.dll!InstallLayoutOrTip: adds/removes a text service in the current
# user's input method list. Writes only HKCU; no elevation needed.
function Invoke-InstallLayoutOrTip([string]$tip, [uint32]$flags) {
    if (-not ('Sanmi.InputDll' -as [type])) {
        Add-Type -Namespace Sanmi -Name InputDll -MemberDefinition @'
[DllImport("input.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool InstallLayoutOrTip(string psz, uint dwFlags);
'@
    }
    return [Sanmi.InputDll]::InstallLayoutOrTip($tip, $flags)
}

# Relaunches this script elevated with the given arguments and waits.
# -Hidden hides the elevated console after the UAC prompt (use when the
# child appends its output to a log file).
function Invoke-Elevated {
    param(
        [string]$script,
        [string[]]$arguments,
        [switch]$Hidden
    )
    $exe = (Get-Process -Id $PID).Path
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$script`"") + $arguments
    $sp = @{
        FilePath = $exe
        ArgumentList = $argList
        Verb = 'RunAs'
        Wait = $true
        PassThru = $true
    }
    if ($Hidden) { $sp['WindowStyle'] = 'Hidden' }
    $p = Start-Process @sp
    return $p.ExitCode
}

# "*.old-yyyyMMddHHmmss" backups written when a loaded file is moved aside.
# The timestamp is 14 digits, so a lexical sort is a chronological sort.
$script:SanmiOldBackupPattern = '^(.*)\.old-(\d{14})$'

function Get-SanmiOldBackupOriginalName([string]$fileName) {
    if ($fileName -match $script:SanmiOldBackupPattern) { return $Matches[1] }
    return $null
}

function Get-SanmiOldBackupStamp([string]$fileName) {
    if ($fileName -match $script:SanmiOldBackupPattern) { return $Matches[2] }
    return $null
}

# MOVEFILE_DELAY_UNTIL_REBOOT. Needs administrator rights unless the file is
# in the temp directory. The elevated installer has those rights.
function Register-DeleteOnReboot([string]$Path) {
    if (-not ('Sanmi.Kernel32' -as [type])) {
        Add-Type -Namespace Sanmi -Name Kernel32 -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool MoveFileEx(string lpExistingFileName, string lpNewFileName, int dwFlags);
'@
    }
    return [Sanmi.Kernel32]::MoveFileEx($Path, $null, 4)
}

# Keeps the newest .old-<stamp> for each original file name (one generation
# back) and deletes older copies. If a delete fails because the file is still
# in use, schedules it for deletion at the next reboot instead of failing.
# -OnInUse is a test hook: { param($Path) ...; return $true/$false }.
function Remove-SanmiStaleOldFiles {
    param(
        [Parameter(Mandatory = $true)][string]$Directory,
        [scriptblock]$OnInUse = $null
    )
    if (-not $OnInUse) { $OnInUse = { param($Path) Register-DeleteOnReboot $Path } }
    $results = @()
    if (-not (Test-Path -LiteralPath $Directory)) { return $results }
    $files = @(Get-ChildItem -LiteralPath $Directory -File -ErrorAction SilentlyContinue |
        Where-Object { $null -ne (Get-SanmiOldBackupOriginalName $_.Name) })
    $groups = $files | Group-Object { Get-SanmiOldBackupOriginalName $_.Name }
    foreach ($g in $groups) {
        $sorted = @($g.Group | Sort-Object { Get-SanmiOldBackupStamp $_.Name } -Descending)
        if ($sorted.Count -eq 0) { continue }
        $keep = $sorted[0]
        $results += [pscustomobject]@{ Action = 'kept'; Name = $keep.Name; Path = $keep.FullName }
        for ($i = 1; $i -lt $sorted.Count; $i++) {
            $file = $sorted[$i]
            $name = $file.Name
            $full = $file.FullName
            try {
                Remove-Item -LiteralPath $full -Force -ErrorAction Stop
                $msg = "deleted older copy $name"
                Write-Note $msg
                $results += [pscustomobject]@{ Action = 'deleted'; Name = $name; Path = $full; Message = $msg }
            } catch {
                $err = $_
                $scheduled = $false
                try { $scheduled = [bool](& $OnInUse $full) } catch { $scheduled = $false }
                if ($scheduled) {
                    $msg = "could not delete $name (in use); will delete on reboot"
                    Write-Note $msg
                    $results += [pscustomobject]@{ Action = 'scheduled'; Name = $name; Path = $full; Message = $msg }
                } else {
                    $msg = "could not delete $name`: $err"
                    Write-Note $msg
                    $results += [pscustomobject]@{ Action = 'failed'; Name = $name; Path = $full; Error = "$err"; Message = $msg }
                }
            }
        }
    }
    return $results
}

# Per-user settings in %APPDATA%\sanmi. An existing config.toml is never
# replaced unless -Force: an update or reinstall must leave the user's
# settings (kana table, key bindings, comments, line endings) byte-for-byte
# as they were. Bundled kana tables are copied only when missing (or -Force).
# tools/smoke/test-user-config-kept.ps1 checks this.
function Install-SanmiUserSettings {
    param(
        [Parameter(Mandatory)][string]$ConfigDir,
        [Parameter(Mandatory)][string]$DefaultConfig,
        [string[]]$Tables = @(),
        [switch]$Force
    )
    New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
    $userConfig = Join-Path $ConfigDir 'config.toml'
    if ($Force -or -not (Test-Path -LiteralPath $userConfig)) {
        Copy-Item -LiteralPath $DefaultConfig -Destination $userConfig -Force
        Write-Ok 'config.toml written'
    } else {
        Write-Note 'config.toml exists; kept (use -Force to overwrite)'
    }
    foreach ($t in $Tables) {
        $dest = Join-Path $ConfigDir (Split-Path -Leaf $t)
        if ($Force -or -not (Test-Path -LiteralPath $dest)) { Copy-Item -LiteralPath $t -Destination $dest -Force }
    }
}
