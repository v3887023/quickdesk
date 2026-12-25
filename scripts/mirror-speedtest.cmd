@echo off
chcp 65001 >nul
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0speedtest-mirrors.ps1" %*
echo.
pause
