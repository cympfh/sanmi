<#
.SYNOPSIS
    Uninstalls the sanmi IME.

.DESCRIPTION
    1. (no elevation) removes sanmi from your input methods.
    2. (one UAC prompt) unregisters it (regsvr32 /u) and deletes
       "%ProgramFiles%\sanmi" (sanmi.dll, sanmi-settings.exe, ...). A DLL still loaded by a running app is renamed
       and removed after the next sign-in or reboot.
    Your settings in %APPDATA%\sanmi are kept unless -Purge is given.

.PARAMETER Purge
    Also delete %APPDATA%\sanmi.

.PARAMETER MachineOnly
    Internal: the elevated part.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
#>
[CmdletBinding()]
param(
    [Alias('p')][switch]$Purge,
    [Alias('m')][switch]$MachineOnly
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

function Uninstall-Machine {
    $dll = Join-Path $InstallDir 'sanmi.dll'
    if (Test-Path -LiteralPath $dll) {
        Write-Step 'Unregistering (regsvr32 /u)'
        $p = Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList '/u', '/s', "`"$dll`"" -Wait -PassThru
        if ($p.ExitCode -ne 0) { Write-Note "regsvr32 /u exit code $($p.ExitCode)" }
    }
    # Remove registry keys directly too, in case the DLL is gone.
    foreach ($k in @("HKLM:\SOFTWARE\Classes\CLSID\$SanmiClsid", "HKLM:\SOFTWARE\Microsoft\CTF\TIP\$SanmiClsid")) {
        if (Test-Path $k) { Remove-Item -Recurse -Force $k }
    }
    # The mode icon remembers the last conversion language here.
    Remove-Item -Path 'HKCU:\Software\sanmi' -Recurse -Force -ErrorAction SilentlyContinue
    # Close the settings screen so its exe can be deleted.
    Get-Process -Name 'sanmi-settings' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { try { $_.CloseMainWindow() | Out-Null; $_.WaitForExit(3000) | Out-Null } catch { } }
    if (Test-Path -LiteralPath $InstallDir) {
        Write-Step "Deleting $InstallDir"
        Get-ChildItem -LiteralPath $InstallDir -File | ForEach-Object {
            try { Remove-Item -LiteralPath $_.FullName -Force }
            catch {
                $ext = if ($_.Extension) { $_.Extension } else { '.bin' }
                $tmp = Join-Path $env:TEMP ("sanmi-" + [guid]::NewGuid() + $ext)
                Move-Item -LiteralPath $_.FullName -Destination $tmp -Force
                Write-Note "$($_.Name) is in use; moved to $tmp (delete it after a reboot)"
            }
        }
        Remove-Item -LiteralPath $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Ok 'unregistered'
}

if ($MachineOnly) {
    try { Uninstall-Machine; exit 0 }
    catch { Write-Host $_ -ForegroundColor Red; Read-Host 'Press Enter to close'; exit 1 }
}

Write-Step 'Removing sanmi from your input methods'
$ILOT_UNINSTALL = 0x1
if (Invoke-InstallLayoutOrTip $SanmiTip $ILOT_UNINSTALL) { Write-Ok 'removed' }
else { Write-Note 'not in the list (or already removed)' }

if (Test-Admin) {
    Uninstall-Machine
} else {
    Write-Step 'Unregistering needs administrator rights (UAC prompt)'
    $code = Invoke-Elevated $PSCommandPath @('-MachineOnly')
    if ($code -ne 0) { throw "elevated uninstall failed (exit code $code)" }
}

if ($Purge -and (Test-Path -LiteralPath $ConfigDir)) {
    Remove-Item -LiteralPath $ConfigDir -Recurse -Force
    Write-Ok "deleted $ConfigDir"
} else {
    Write-Note "settings kept in $ConfigDir"
}
Write-Host 'Done.' -ForegroundColor Green
