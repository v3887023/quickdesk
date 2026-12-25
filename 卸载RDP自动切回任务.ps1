$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Start-Process powershell.exe -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    exit
}

schtasks.exe /Delete /F /TN "\QuickDesk\RestoreConsoleOnRdpDisconnect" 2>$null
schtasks.exe /Delete /F /TN "\QuickDesk\LockConsoleSession" 2>$null
if (Test-Path 'C:\ProgramData\QuickDesk') {
    Remove-Item 'C:\ProgramData\QuickDesk' -Recurse -Force -ErrorAction SilentlyContinue
}
Write-Host '已卸载 QuickDesk RDP 自动切回控制台与锁屏计划任务。' -ForegroundColor Green
Pause
