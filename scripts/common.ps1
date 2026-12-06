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

function Write-Step([string]$msg) { Write-Host "==> $msg" -ForegroundColor Cyan }
function Write-Ok([string]$msg)   { Write-Host "    $msg" -ForegroundColor Green }
function Write-Note([string]$msg) { Write-Host "    $msg" -ForegroundColor Yellow }

# FileVersion from the DLL's VERSIONINFO (same number as Cargo.toml).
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
function Invoke-Elevated([string]$script, [string[]]$arguments) {
    $exe = (Get-Process -Id $PID).Path
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$script`"") + $arguments
    $p = Start-Process -FilePath $exe -ArgumentList $argList -Verb RunAs -Wait -PassThru
    return $p.ExitCode
}
