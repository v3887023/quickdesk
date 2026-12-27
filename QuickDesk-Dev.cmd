@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "needsbuild="
if not exist ".dev-run\quickdesk-dev.exe" set "needsbuild=1"
if not exist ".dev-run\quickrdp.exe" set "needsbuild=1"
if not exist ".dev-run\QuickViewCursor.exe" set "needsbuild=1"
if defined needsbuild (
    pwsh.exe -NoProfile -File "%~dp0scripts\dev.ps1" -BuildOnly
    if errorlevel 1 (
        popd
        pause
        exit /b 1
    )
)
start "" /D "%~dp0.dev-run" "%~dp0.dev-run\quickdesk-dev.exe"
popd
endlocal
