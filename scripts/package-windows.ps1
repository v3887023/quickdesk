#Requires -Version 7.2
[CmdletBinding()]
param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '../target/windows-release')
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = Split-Path -Parent $PSScriptRoot
$output = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$payload = Join-Path $output 'payload'
$previousPayload = $env:QUICKDESK_RELEASE_PAYLOAD
$previousRustFlags = $env:RUSTFLAGS
$engineTarget = Join-Path $output 'rust-rdp'
Push-Location $repo
try {
    & ./windows/quickview/build.ps1 -OutputDirectory $payload
    & ./windows/quickview_host/build.ps1 -OutputDirectory $payload
    & ./windows/sharing/build.ps1 -OutputDirectory $payload -UseWindowsSdk
    # The engine uses native Windows graphics libraries. Link its C runtime into
    # the release binary so a clean machine needs no separate VC installer.
    try {
        $env:RUSTFLAGS = "$previousRustFlags -C target-feature=+crt-static".Trim()
        cargo build --locked --release --manifest-path engines/quickrdp/Cargo.toml --target-dir $engineTarget
    } finally {
        $env:RUSTFLAGS = $previousRustFlags
    }
    Copy-Item -LiteralPath (Join-Path $engineTarget 'release/quickrdp.exe') -Destination $payload
    $env:QUICKDESK_RELEASE_PAYLOAD = $payload
    cargo build --locked --release --features desktop-release
    $target = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    $exe = Join-Path $output 'quickdesk.exe'
    $zip = Join-Path $output 'quickdesk-windows-x64.zip'
    Copy-Item -LiteralPath (Join-Path $target 'release/quickdesk.exe') -Destination $exe -Force
    Compress-Archive -LiteralPath $exe -DestinationPath $zip -CompressionLevel Optimal -Force
    Get-Item -LiteralPath $exe, $zip
} finally {
    $env:QUICKDESK_RELEASE_PAYLOAD = $previousPayload
    Pop-Location
}
