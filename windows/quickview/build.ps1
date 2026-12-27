#Requires -Version 7.2
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [switch]$Test
)
$ErrorActionPreference = 'Stop'
if (![IO.Path]::IsPathFullyQualified($OutputDirectory)) { throw 'OutputDirectory 需要绝对路径' }
$outputPath = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
# 在子进程设置 MSVC 工具链和临时目录，避免污染后续 Rust 与 .NET 构建。
$buildArgs = @('-NoProfile', '-NonInteractive', '-File', (Join-Path $PSScriptRoot 'compile.ps1'), $outputPath)
if ($Test) { $buildArgs += '-Test' }
& (Join-Path $PSHOME 'pwsh.exe') @buildArgs
if ($LASTEXITCODE) { throw "QuickView 构建或测试失败 ($LASTEXITCODE)" }
