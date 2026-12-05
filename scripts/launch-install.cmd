@echo off
rem Starts run-install.ps1 in its own visible window (install, smoke test,
rem rollback on failure). Extra arguments go to run-install.ps1, e.g.
rem   launch-install.cmd -NoSmoke
cd /d "%~dp0"
start "sanmi install" powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-install.ps1" %*
