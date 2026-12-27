#Requires -Version 7.2
# Build and optionally run the isolated controller, never the installed client.
[CmdletBinding(DefaultParameterSetName='Build')]
param(
    [Parameter(ParameterSetName='Build')][switch]$BuildOnly,
    [Parameter(ParameterSetName='Tray', Mandatory)][switch]$Run,
    [Parameter(ParameterSetName='Window', Mandatory)][switch]$Show,
    [switch]$DebugBuild
)
$ErrorActionPreference='Stop'
$repo=Split-Path -Parent $PSScriptRoot
$runDir=Join-Path $repo '.dev-run'
$exe=Join-Path $runDir 'quickdesk-dev.exe'
$target=Join-Path $repo 'target\dev-instance'
$engineTarget=Join-Path $repo 'target\quickrdp'
$engineExe=Join-Path $runDir 'quickrdp.exe'
Push-Location $repo
try {
    $running = Get-Process -Name quickdesk-dev -ErrorAction SilentlyContinue | Where-Object Path -eq $exe
    $engineRunning = Get-Process -Name quickrdp -ErrorAction SilentlyContinue | Where-Object Path -eq $engineExe
    $macRunning = Get-Process -Name QuickViewCursor -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $runDir 'QuickViewCursor.exe')
    $inUse = $running -or $engineRunning -or $macRunning
    if($inUse -and ($Run -or $Show)) {
        throw 'QuickDesk Dev 仍在运行。请只退出带 DEV 标识的开发版，再重新运行此脚本。'
    }
    $viewerTarget=Join-Path $repo 'target/quickview-win'
    & pwsh.exe -NoProfile -File ./windows/quickview/build.ps1 -OutputDirectory $viewerTarget
    if($LASTEXITCODE){throw 'QuickView build failed'}
    $viewer=Join-Path $viewerTarget 'QuickViewCursor.exe'
    if(!(Test-Path -LiteralPath $viewer -PathType Leaf)){throw 'QuickView build output missing'}
    & pnpm --dir ui install --frozen-lockfile
    if($LASTEXITCODE){throw 'pnpm install failed'}
    & pnpm --dir ui build
    if($LASTEXITCODE){throw 'pnpm build failed'}
    & cargo build --locked --release --manifest-path engines/quickrdp/Cargo.toml --target-dir $engineTarget
    if($LASTEXITCODE){throw 'QuickRDP build failed'}
    $buildArgs=@('build','--locked','--features','dev-instance','--target-dir',$target)
    $profile='debug'
    if(!$DebugBuild) {
        $buildArgs+='--release'
        $profile='release'
    }
    & cargo @buildArgs
    if($LASTEXITCODE){throw 'cargo build failed'}
    $built=Join-Path $target "$profile\quickdesk.exe"
    if($inUse) {
        Write-Host "Dev 正在运行，仅构建到 $built，未替换正在运行的版本。"
        return
    }
    $null=New-Item -ItemType Directory -Force -Path $runDir
    Copy-Item -LiteralPath (Join-Path $engineTarget 'release\quickrdp.exe') -Destination $engineExe
    Copy-Item -LiteralPath $viewer -Destination $runDir -Force
    & ./windows/sharing/build.ps1 -OutputDirectory $runDir
    Copy-Item -LiteralPath $built -Destination $exe
    Write-Host "QuickDesk Dev   $exe"
    Write-Host "QuickRDP        $engineExe"
    if($Show){
        Start-Process -FilePath $exe -WorkingDirectory $runDir
    } elseif($Run){
        if ((Get-FileHash -LiteralPath $built).Hash -ne (Get-FileHash -LiteralPath $exe).Hash) {
            throw '开发版构建文件与运行副本不一致，已取消启动。'
        }
        $start=[Diagnostics.ProcessStartInfo]::new($exe)
        $start.WorkingDirectory=$runDir
        $start.UseShellExecute=$false
        $start.WindowStyle=[Diagnostics.ProcessWindowStyle]::Hidden
        $start.ArgumentList.Add('--minimized')
        $process=[Diagnostics.Process]::Start($start)
        Write-Host "QuickDesk Dev PID $($process.Id)"
        $process.Dispose()
    }
} finally {
    Pop-Location
}
