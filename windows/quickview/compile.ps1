#Requires -Version 7.2
param([Parameter(Mandatory)][string]$OutputDirectory, [switch]$Test)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $OutputDirectory
$env:TEMP = $env:TMP = $OutputDirectory
$finder = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
if (!(Test-Path -LiteralPath $finder)) { throw '需要 Visual Studio Installer 与 x64 C++ 桌面工具' }
$install = & $finder -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$install) { throw '没有可用的 MSVC x64 C++ 工具链' }
& (Join-Path $install 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
$opts = @('/nologo','/O2','/EHsc','/W4','/MT','/std:c++17','/utf-8','/DUNICODE','/D_UNICODE','/DNOMINMAX',"/I$PSScriptRoot")
$sources = 'QuickView.cpp','Window.cpp','Stream.cpp','Renderer.cpp' | ForEach-Object { Join-Path $PSScriptRoot $_ }
& cl.exe @opts @sources /Fe:QuickViewCursor.exe /link /SUBSYSTEM:WINDOWS user32.lib gdi32.lib shell32.lib ws2_32.lib ole32.lib mfuuid.lib mfplat.lib d3d11.lib dxgi.lib d3dcompiler.lib winmm.lib
if ($LASTEXITCODE) { throw 'QuickView 编译失败' }
if ($Test) {
    & cl.exe @opts (Join-Path $PSScriptRoot 'tests\PanelHost.cpp') /Fe:PanelHost.exe /link user32.lib
    if ($LASTEXITCODE) { throw 'PanelHost 编译失败' }
    foreach ($name in 'LowDelayTest','CursorTest','WorkspaceTest') {
        & cl.exe @opts (Join-Path $PSScriptRoot "tests\$name.cpp") "/Fe:$name.exe" /link user32.lib gdi32.lib
        if ($LASTEXITCODE) { throw "$name 编译失败" }
        & (Join-Path $OutputDirectory "$name.exe") --synthetic
        if ($LASTEXITCODE) { throw "$name 测试失败" }
    }
}
