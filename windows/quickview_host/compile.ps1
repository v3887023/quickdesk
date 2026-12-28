#Requires -Version 7.2
param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $OutputDirectory
$env:TEMP = $env:TMP = $OutputDirectory
$finder = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
if (!(Test-Path -LiteralPath $finder)) { throw '需要 Visual Studio Installer 与 x64 C++ 桌面工具' }
$install = & $finder -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$install) { throw '没有可用的 MSVC x64 C++ 工具链' }
& (Join-Path $install 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
$quickviewDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'quickview'
$opts = @('/nologo','/O2','/EHsc','/W4','/MT','/std:c++17','/utf-8','/DUNICODE','/D_UNICODE','/DNOMINMAX',"/I$PSScriptRoot","/I$quickviewDir")
$src = Join-Path $PSScriptRoot 'QuickViewHost.cpp'
& cl.exe @opts $src /Fe:QuickViewHost.exe /link /SUBSYSTEM:CONSOLE user32.lib gdi32.lib shell32.lib advapi32.lib setupapi.lib cfgmgr32.lib ws2_32.lib ole32.lib d3d11.lib dxgi.lib mfplat.lib mfuuid.lib mf.lib strmiids.lib winmm.lib
if ($LASTEXITCODE) { throw 'QuickViewHost 编译失败' }
