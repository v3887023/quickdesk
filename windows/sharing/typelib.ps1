#Requires -Version 7.2
param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
# Keep the Visual Studio environment and intermediate MIDL files out of the caller.
Set-Location -LiteralPath $OutputDirectory
$finder = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
$install = & $finder -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$install) { throw '需要 Visual Studio C++ x64 工具和 Windows SDK' }
& (Join-Path $install 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
$idl = Join-Path $env:WindowsSdkDir "Include\$env:WindowsSDKVersion\um\rdpencomapi.idl"
if (!(Test-Path -LiteralPath $idl)) { throw "Windows SDK 缺少桌面共享接口定义 $idl" }
Write-Host "Building RDPCOMAPILib from $idl"
& midl.exe /nologo /env x64 /tlb rdpencomapi.tlb $idl
if ($LASTEXITCODE) { throw "生成 Windows 桌面共享类型库失败 ($LASTEXITCODE)" }
