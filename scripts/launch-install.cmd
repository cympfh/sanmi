@echo off
rem Starts run-install.ps1 in its own visible window. Saves the currently
rem installed build to previous\ and installs this folder (one UAC prompt).
rem Does not run the smoke test or roll back; use smoke.cmd / rollback.cmd.
cd /d "%~dp0"
start "sanmi install" powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-install.ps1" %*
