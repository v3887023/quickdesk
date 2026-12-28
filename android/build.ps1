param(
    [string]$Sdk = $env:ANDROID_HOME,
    [string]$NdkVersion = '27.3.13750724',
    [string]$NativeTargetDirectory,
    [string]$InviteTokenFile,
    [string]$JdkBin = (Split-Path -Parent (Get-Command java -ErrorAction Stop).Source),
    [string]$VersionName,
    [switch]$Release,
    [switch]$DebugNative
)
$ErrorActionPreference = 'Stop'

function Invoke-AndroidTool($Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path -Leaf $Program) exited with $LASTEXITCODE" }
}

$repo = Split-Path -Parent $PSScriptRoot
if (!$Sdk) { $Sdk = $env:ANDROID_SDK_ROOT }
if (!$Sdk) { throw 'Specify -Sdk or set ANDROID_HOME.' }
$tools = Join-Path $Sdk 'build-tools/35.0.0'
$ndk = Join-Path $Sdk "ndk/$NdkVersion/toolchains/llvm/prebuilt/windows-x86_64/bin"
$out = Join-Path $repo 'target/android-dev'
if (!$NativeTargetDirectory) { $NativeTargetDirectory = Join-Path $out 'rust' }
$NativeTargetDirectory = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($NativeTargetDirectory)
$jniArm64 = Join-Path $out 'jniLibs/arm64-v8a'
New-Item -ItemType Directory -Force -Path $jniArm64 | Out-Null

$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = Join-Path $ndk 'aarch64-linux-android29-clang.cmd'
$env:CC_aarch64_linux_android = $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER
$env:AR_aarch64_linux_android = Join-Path $ndk 'llvm-ar.exe'
$env:CFLAGS_aarch64_linux_android = '-save-temps=obj'

$cargoArgs = @(
    'rustc', '--locked',
    '--manifest-path', (Join-Path $repo 'engines/quickrdp/Cargo.toml'),
    '--lib', '--target', 'aarch64-linux-android',
    '--target-dir', $NativeTargetDirectory,
    '--crate-type', 'cdylib'
)
$profileDir = 'debug'
if (!$DebugNative) {
    $cargoArgs += @('--profile', 'android-release')
    $profileDir = 'android-release'
}

Invoke-AndroidTool cargo $cargoArgs
$stripFlag = if ($DebugNative) { '--strip-debug' } else { '--strip-unneeded' }
Invoke-AndroidTool (Join-Path $ndk 'llvm-strip.exe') @(
    $stripFlag,
    '-o', (Join-Path $jniArm64 'libquickrdp.so'),
    (Join-Path $NativeTargetDirectory "aarch64-linux-android/$profileDir/libquickrdp.so")
)

$key = Join-Path $out 'local-signing.jks'
if (!(Test-Path -LiteralPath $key)) {
    Invoke-AndroidTool (Join-Path $JdkBin 'keytool.exe') @(
        '-genkeypair', '-keystore', $key, '-alias', 'androiddebugkey',
        '-storepass', 'android', '-keypass', 'android', '-keyalg', 'RSA', '-keysize', '2048',
        '-validity', '10000', '-dname', 'CN=QuickDesk Android Dev'
    )
}

$prevAndroidHome = $env:ANDROID_HOME
$prevJavaHome = $env:JAVA_HOME
$inviteAssets = $null
try {
    $env:ANDROID_HOME = $Sdk
    $env:JAVA_HOME = Split-Path -Parent $JdkBin

    $signingEnv = Join-Path $env:USERPROFILE '.quickdesk-signing\keystore.env'
    if (($Release -or !$DebugNative) -and !$env:ANDROID_KEYSTORE_PATH -and (Test-Path -LiteralPath $signingEnv)) {
        foreach ($line in (Get-Content -LiteralPath $signingEnv)) {
            if ($line -match '^([^=]+)=(.*)$') {
                [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process')
            }
        }
    }

    $gradleTask = if ($DebugNative) { ':app:assembleDebug' } else { ':app:assembleRelease' }
    $gradleArgs = @($gradleTask, '--no-daemon')
    if ($VersionName) {
        $gradleArgs += "-PquickdeskVersionName=$VersionName"
    }
    if ($InviteTokenFile) {
        $inviteAssets = New-Item -ItemType Directory -Path (Join-Path $out ('invite-' + [guid]::NewGuid().ToString('n')))
        $token = (Get-Content -Raw -LiteralPath $InviteTokenFile).Trim()
        if ($token -notmatch '^[A-Za-z0-9_-]{80,4096}$') { throw 'Invalid one-use invite token' }
        [IO.File]::WriteAllText((Join-Path $inviteAssets.FullName 'quickdesk-invite.txt'), $token)
        $gradleArgs += "-PquickdeskInviteAssets=$($inviteAssets.FullName)"
    }

    Push-Location $PSScriptRoot
    try {
        Invoke-AndroidTool (Join-Path $PSScriptRoot 'gradlew.bat') $gradleArgs
    } finally {
        Pop-Location
    }

    $builtApk = if ($DebugNative) {
        Join-Path $PSScriptRoot 'app/build/outputs/apk/debug/app-debug.apk'
    } else {
        Join-Path $PSScriptRoot 'app/build/outputs/apk/release/app-release.apk'
    }
    if ($Release) {
        $relDir = Join-Path $repo 'target/android-release'
        New-Item -ItemType Directory -Force -Path $relDir | Out-Null
        $apk = Join-Path $relDir 'quickdesk-android-arm64.apk'
    } else {
        $apkName = if ($InviteTokenFile) { 'QuickDesk-Android-Invite.apk' } else { 'QuickDesk-Android-Dev.apk' }
        $apk = Join-Path $out $apkName
    }
    Copy-Item -LiteralPath $builtApk -Destination $apk -Force
    Invoke-AndroidTool (Join-Path $tools 'apksigner.bat') @('verify', $apk)
    Write-Output $apk
} finally {
    $env:ANDROID_HOME = $prevAndroidHome
    $env:JAVA_HOME = $prevJavaHome
    if ($inviteAssets) {
        Remove-Item -LiteralPath (Join-Path $inviteAssets.FullName 'quickdesk-invite.txt') -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $inviteAssets.FullName -ErrorAction SilentlyContinue
    }
}
