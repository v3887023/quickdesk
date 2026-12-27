param([Parameter(Mandatory)][string]$OutputDirectory, [switch]$UseWindowsSdk)
$ErrorActionPreference='Stop'
$tools=Join-Path ${env:ProgramFiles(x86)} 'Microsoft SDKs/Windows/v10.0A/bin/NETFX 4.8 Tools'
$dir=(New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$interop=Join-Path $dir 'RDPCOMAPILib.dll'
$typeLib = Join-Path $env:SystemRoot 'System32\rdpencom.dll'
if ($UseWindowsSdk -or !(Test-Path -LiteralPath $typeLib)) {
    $midl = (New-Item -ItemType Directory -Force -Path (Join-Path $dir 'midl')).FullName
    & (Join-Path $PSHOME 'pwsh.exe') -NoProfile -NonInteractive -File "$PSScriptRoot\typelib.ps1" $midl
    if ($LASTEXITCODE) { throw '无法从 Windows SDK 生成桌面共享接口' }
    $typeLib = Join-Path $midl 'rdpencomapi.tlb'
}
& "$tools/TlbImp.exe" $typeLib "/out:$interop" /silent
if($LASTEXITCODE){throw '无法导入 Windows 桌面共享接口'}
$framework = Join-Path $env:SystemRoot 'Microsoft.NET/Framework64/v4.0.30319'
$wpf = Join-Path $framework 'WPF'
$arguments = @(
    '/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/codepage:65001'
    "/link:$interop", "/out:$dir\QuickDeskShare.exe"
    "/reference:$framework\System.Xaml.dll", "/reference:$wpf\WindowsBase.dll"
    "/reference:$wpf\PresentationCore.dll", "/reference:$wpf\PresentationFramework.dll"
    "/resource:$PSScriptRoot\ConsentDialog.xaml,ConsentDialog.xaml"
    "/resource:$PSScriptRoot\SharingBar.xaml,SharingBar.xaml"
    "/resource:$PSScriptRoot\SharingControls.xaml,SharingControls.xaml"
    "$PSScriptRoot\SharingChrome.cs", "$PSScriptRoot\ConsentDialog.cs", "$PSScriptRoot\Share.cs", "$PSScriptRoot\SharedInput.cs"
    "$PSScriptRoot\ClipboardPayload.cs", "$PSScriptRoot\ClipboardTransfer.cs"
    "$PSScriptRoot\ViewerFrame.cs", "$PSScriptRoot\ViewerKeys.cs", "$PSScriptRoot\SessionChannel.cs"
)
& "$framework/csc.exe" @arguments
if($LASTEXITCODE){throw '无法编译桌面共享组件'}
