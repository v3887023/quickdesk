#Requires -Version 7.2
# Run scripts/dev.ps1 -BuildOnly first. Only package the two freshly deployed Dev binaries.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$target = Join-Path $repo 'target'
$zip = Join-Path $target 'QuickDesk-Preview.zip'
$items = [ordered]@{
    'quickdesk-dev.exe' = 'dev-instance\release\quickdesk.exe'
    'quickrdp.exe' = 'quickrdp\release\quickrdp.exe'
}
foreach ($name in $items.Keys) {
    $file = Join-Path $repo ".dev-run\$name"
    $built = Join-Path $target $items[$name]
    if (!(Test-Path -LiteralPath $file -PathType Leaf) -or
        !(Test-Path -LiteralPath $built -PathType Leaf) -or
        (Get-FileHash -LiteralPath $file).Hash -ne (Get-FileHash -LiteralPath $built).Hash) {
        throw "$name 与预览包要求的构建不一致。请退出开发版并执行 scripts/dev.ps1 -BuildOnly。"
    }
}

# Write explicit entries, never glob the run directory (contains local identities and trust).
$start = @'
@echo off
setlocal
set "RDP_PASSWORD="
start "" /D "%~dp0." "%~dp0quickdesk-dev.exe" --preview
exit /b %errorlevel%
'@
$buffer = [IO.MemoryStream]::new()
try {
    $archive = [IO.Compression.ZipArchive]::new($buffer, [IO.Compression.ZipArchiveMode]::Create, $true)
    try {
        foreach ($name in $items.Keys) {
            $file = Join-Path $repo ".dev-run\$name"
            $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $file, "QuickDesk-Preview/$name", [IO.Compression.CompressionLevel]::SmallestSize)
        }
        $doc = Join-Path $repo 'docs\home-preview.md'
        $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $doc, 'QuickDesk-Preview/README.md')
        $stream = $archive.CreateEntry('QuickDesk-Preview/Start.cmd').Open()
        try {
            $bytes = [Text.Encoding]::ASCII.GetBytes(($start -replace '\r?\n', "`r`n") + "`r`n")
            $stream.Write($bytes, 0, $bytes.Length)
        } finally { $stream.Dispose() }
    } finally { $archive.Dispose() }
    [IO.File]::WriteAllBytes($zip, $buffer.ToArray())
} finally { $buffer.Dispose() }
Get-FileHash -LiteralPath $zip
