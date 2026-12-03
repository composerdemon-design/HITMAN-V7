@echo off
rem HITMAN-X launcher window (tools\HITMAN-X-Launcher.ps1): Preload shaders and Frame generation 2x, then Play,
rem which runs Play-V7.cmd with fg / nowarmup nopanel. Optional: Play-V7.cmd alone starts the game as before.
start "" powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0tools\HITMAN-X-Launcher.ps1"
