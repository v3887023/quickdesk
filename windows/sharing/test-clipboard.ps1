param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$dir = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$test = Join-Path $dir 'ClipboardTests.exe'
& "$env:SystemRoot\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /platform:x64 /codepage:65001 "/out:$test" "$PSScriptRoot\ClipboardPayload.cs" "$PSScriptRoot\ClipboardTransfer.cs" "$PSScriptRoot\ClipboardTests.cs"
if ($LASTEXITCODE) { throw '剪贴板测试编译失败' }
& $test
if ($LASTEXITCODE) { throw '剪贴板测试失败' }
