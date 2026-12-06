@echo off
rem Restores the build saved in previous\ (one UAC prompt). Start from the
rem same folder as the last install (the CI artifact / staging folder).
cd /d "%~dp0"
start "sanmi rollback" powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-rollback.ps1" %*
