#Requires -Version 7.2
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
if (![IO.Path]::IsPathFullyQualified($OutputDirectory)) { throw 'OutputDirectory 需要绝对路径' }
$outputPath = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
$buildArgs = @('-NoProfile', '-NonInteractive', '-File', (Join-Path $PSScriptRoot 'compile.ps1'), $outputPath)
& (Join-Path $PSHOME 'pwsh.exe') @buildArgs
if ($LASTEXITCODE) { throw "QuickViewHost 构建失败 ($LASTEXITCODE)" }
