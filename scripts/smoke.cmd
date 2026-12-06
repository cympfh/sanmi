@echo off
rem On-demand smoke test (no administrator rights). Types into a test
rem window for a few seconds and writes smoke.json in this folder.
cd /d "%~dp0"
start "sanmi smoke" powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0smoke.ps1" -OutFile "%~dp0smoke.json" %*
