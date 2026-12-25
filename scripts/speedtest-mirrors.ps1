param(
    [string]$Url = "https://github.com/v3887023/quickdesk/releases/download/v0.2.4/quickdesk.exe",
    [int]$MaxSeconds = 6,
    [string]$CustomMirror = ""
)

$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$curlCmd = Get-Command curl.exe -ErrorAction SilentlyContinue
if (-not $curlCmd) {
    Write-Host "[错误] 未找到系统自带的 curl.exe，请检查 Windows 版本或 PATH。" -ForegroundColor Red
    exit 1
}

function Format-Speed([double]$bps) {
    if ($bps -ge 1048576) {
        return ("{0:N2} MB/s" -f ($bps / 1048576.0))
    }
    elseif ($bps -gt 0) {
        return ("{0:N0} KB/s" -f ($bps / 1024.0))
    }
    return "0 KB/s"
}

function Format-Bytes([long]$bytes) {
    if ($bytes -ge 1048576) {
        return ("{0:N2} MB" -f ($bytes / 1048576.0))
    }
    elseif ($bytes -ge 1024) {
        return ("{0:N0} KB" -f ($bytes / 1024.0))
    }
    return ("{0} B" -f $bytes)
}

function Test-PeHeader([string]$filePath) {
    if (-not (Test-Path -LiteralPath $filePath)) { return $false }
    $fs = $null
    try {
        $fs = [System.IO.File]::OpenRead($filePath)
        if ($fs.Length -lt 2) { return $false }
        $b0 = $fs.ReadByte()
        $b1 = $fs.ReadByte()
        return ($b0 -eq 0x4D -and $b1 -eq 0x5A) # "MZ"
    }
    catch {
        return $false
    }
    finally {
        if ($fs -ne $null) { $fs.Dispose() }
    }
}

function Get-WindowsSystemProxy {
    try {
        $regPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
        $props = Get-ItemProperty -Path $regPath -ErrorAction SilentlyContinue
        if ($props -and $props.ProxyEnable -eq 1 -and -not [string]::IsNullOrWhiteSpace($props.ProxyServer)) {
            $raw = $props.ProxyServer.Trim()
            if ($raw -match "https=([^;\s]+)") {
                $hostPort = $matches[1]
            }
            elseif ($raw -match "http=([^;\s]+)") {
                $hostPort = $matches[1]
            }
            elseif ($raw -notmatch "=") {
                $hostPort = $raw
            }
            else {
                return ""
            }
            if ($hostPort -notmatch "^https?://") {
                return "http://$hostPort"
            }
            return $hostPort
        }
    }
    catch {}
    return ""
}

$sysProxy = Get-WindowsSystemProxy

$channels = @(
    [PSCustomObject]@{ Name = "GitHub 直连";          Target = $Url;                               UseProxy = $true;  Wave1 = $true  },
    [PSCustomObject]@{ Name = "hk.gh-proxy.org";      Target = "https://hk.gh-proxy.org/$Url";     UseProxy = $false; Wave1 = $true  },
    [PSCustomObject]@{ Name = "gh-proxy.org";         Target = "https://gh-proxy.org/$Url";        UseProxy = $false; Wave1 = $true  },
    [PSCustomObject]@{ Name = "cdn.gh-proxy.org";     Target = "https://cdn.gh-proxy.org/$Url";    UseProxy = $false; Wave1 = $true  },
    [PSCustomObject]@{ Name = "hk.gh-proxy.com";      Target = "https://hk.gh-proxy.com/$Url";     UseProxy = $false; Wave1 = $true  },
    [PSCustomObject]@{ Name = "edgeone.gh-proxy.com"; Target = "https://edgeone.gh-proxy.com/$Url";UseProxy = $false; Wave1 = $false },
    [PSCustomObject]@{ Name = "ghproxy.net";          Target = "https://ghproxy.net/$Url";         UseProxy = $false; Wave1 = $false },
    [PSCustomObject]@{ Name = "gh-proxy.com";         Target = "https://gh-proxy.com/$Url";        UseProxy = $false; Wave1 = $false },
    [PSCustomObject]@{ Name = "ghfast.top";           Target = "https://ghfast.top/$Url";          UseProxy = $false; Wave1 = $false }
)

if (-not [string]::IsNullOrWhiteSpace($CustomMirror) -and $CustomMirror.Trim().StartsWith("https://")) {
    $prefix = $CustomMirror.Trim()
    if (-not $prefix.EndsWith("/")) { $prefix = "$prefix/" }
    $channels += [PSCustomObject]@{
        Name     = "自定义镜像"
        Target   = "$prefix$Url"
        UseProxy = $true
        Wave1    = $false
    }
}

Write-Host ""
Write-Host "============================================================" -ForegroundColor Cyan
Write-Host " QuickDesk 下载通道测速工具" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan
Write-Host ("测试目标: {0}" -f $Url)
$proxyDesc = if ($sysProxy) { $sysProxy } else { "未开启" }
Write-Host ("单通道上限: {0} 秒 | 系统代理(GitHub直连): {1} | 内置镜像绕过代理" -f $MaxSeconds, $proxyDesc)
Write-Host ""
Write-Host "[Phase 1] 逐通道实测纯传输速度（已扣除 TTFB 握手等待）..." -ForegroundColor Yellow

$results = @()

foreach ($ch in $channels) {
    $tmpFile = Join-Path $env:TEMP ("qd_speed_" + [Guid]::NewGuid().ToString("N") + ".bin")
    $httpCode = 0
    $ttfbMs = 0
    $totalSec = 0.0
    $dlBytes = [long]0
    $speedBps = [double]0
    $isPe = $false
    $statusText = "失败"

    try {
        $curlArgs = @(
            "-sL",
            "--connect-timeout", "4",
            "--max-time", "$MaxSeconds",
            "-o", $tmpFile,
            "-w", "%{http_code}|%{time_starttransfer}|%{time_total}|%{size_download}|%{speed_download}"
        )
        if (-not $ch.UseProxy) {
            $curlArgs += @("--noproxy", "*")
        }
        elseif ($sysProxy) {
            $curlArgs += @("-x", $sysProxy)
        }
        $curlArgs += $ch.Target

        $raw = & $curlCmd.Source @curlArgs 2>$null
        if ($raw) {
            $parts = ($raw | Out-String).Trim().Split("|")
            if ($parts.Length -ge 5) {
                [int]::TryParse($parts[0], [ref]$httpCode) | Out-Null
                $ttfbSec = 0.0
                [double]::TryParse($parts[1], [System.Globalization.NumberStyles]::Float, [System.Globalization.CultureInfo]::InvariantCulture, [ref]$ttfbSec) | Out-Null
                [double]::TryParse($parts[2], [System.Globalization.NumberStyles]::Float, [System.Globalization.CultureInfo]::InvariantCulture, [ref]$totalSec) | Out-Null
                [long]::TryParse($parts[3], [ref]$dlBytes) | Out-Null
                [double]::TryParse($parts[4], [System.Globalization.NumberStyles]::Float, [System.Globalization.CultureInfo]::InvariantCulture, [ref]$speedBps) | Out-Null
                $ttfbMs = [int][Math]::Round($ttfbSec * 1000.0)
                if ($dlBytes -gt 0 -and $totalSec -gt 0) {
                    $transferSec = [Math]::Max($totalSec - $ttfbSec, 0.05)
                    $speedBps = $dlBytes / $transferSec
                }
            }
        }

        $isPe = Test-PeHeader $tmpFile
        if ($httpCode -ge 200 -and $httpCode -lt 300 -and $isPe) {
            $statusText = "PE正常"
        }
        elseif ($httpCode -ge 200 -and $httpCode -lt 300 -and $dlBytes -gt 0) {
            $statusText = "非EXE"
        }
        elseif ($httpCode -gt 0) {
            $statusText = "HTTP $httpCode"
        }
        else {
            $statusText = "连接失败"
        }
    }
    finally {
        if (Test-Path -LiteralPath $tmpFile) {
            Remove-Item -LiteralPath $tmpFile -Force -ErrorAction SilentlyContinue
        }
    }

    $speedLabel = Format-Speed $speedBps
    $sizeLabel = Format-Bytes $dlBytes
    $color = if ($statusText -eq "PE正常") {
        if ($speedBps -ge 1048576) { "Green" } elseif ($speedBps -ge 307200) { "White" } else { "DarkYellow" }
    } else { "DarkGray" }

    Write-Host ("  {0,-22} {1,-8} {2,10}  TTFB {3,5}ms  已下 {4,8}" -f $ch.Name, $statusText, $speedLabel, $ttfbMs, $sizeLabel) -ForegroundColor $color

    $results += [PSCustomObject]@{
        Name       = $ch.Name
        Status     = $statusText
        IsValidPe  = ($statusText -eq "PE正常")
        SpeedBps   = $speedBps
        SpeedLabel = $speedLabel
        TtfbMs     = $ttfbMs
        Bytes      = $dlBytes
        SizeLabel  = $sizeLabel
    }
}

Write-Host ""
Write-Host "---------------- Phase 1 有效通道排行榜 ----------------" -ForegroundColor Cyan
$validResults = $results | Where-Object { $_.IsValidPe } | Sort-Object SpeedBps -Descending
if ($validResults -and $validResults.Count -gt 0) {
    $rank = 1
    foreach ($r in $validResults) {
        $tag = if ($rank -eq 1) { "  <-- 最快推荐" } else { "" }
        $c = if ($rank -eq 1) { "Green" } else { "Gray" }
        Write-Host ("  #{0}  {1,-22} {2,10}  TTFB {3,5}ms{4}" -f $rank, $r.Name, $r.SpeedLabel, $r.TtfbMs, $tag) -ForegroundColor $c
        $rank++
    }
}
else {
    Write-Host "  [警告] 没有测到有效的 PE 下载通道，请检查网络或尝试设置代理。" -ForegroundColor Red
}

Write-Host ""
Write-Host "[Phase 2] 模拟 QuickDesk Wave 1 并发竞速（5 通道同时抢 128 KB 探针）..." -ForegroundColor Yellow

$wave1 = $channels | Where-Object { $_.Wave1 }
$racers = @()
$raceStopwatch = [System.Diagnostics.Stopwatch]::StartNew()

try {
    foreach ($ch in $wave1) {
        $tmpFile = Join-Path $env:TEMP ("qd_race_" + [Guid]::NewGuid().ToString("N") + ".bin")
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $curlCmd.Source
        $proxyArg = if (-not $ch.UseProxy) { "--noproxy *" } elseif ($sysProxy) { "-x `"$sysProxy`"" } else { "" }
        $psi.Arguments = "-sL --connect-timeout 4 --max-time 8 --range 0-131071 $proxyArg -o `"$tmpFile`" -w `"%{http_code}`" `"$($ch.Target)`""
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true

        $proc = [System.Diagnostics.Process]::Start($psi)
        $racers += [PSCustomObject]@{
            Name      = $ch.Name
            Process   = $proc
            TempFile  = $tmpFile
            Done      = $false
            ElapsedMs = 0
            HttpCode  = 0
            IsValidPe = $false
            Size      = [long]0
        }
    }

    $winner = $null
    $timeoutMs = 10000
    while ($raceStopwatch.ElapsedMilliseconds -lt $timeoutMs) {
        $allDone = $true
        foreach ($r in $racers) {
            if (-not $r.Done) {
                if ($r.Process.HasExited) {
                    $r.Done = $true
                    $r.ElapsedMs = [int]$raceStopwatch.ElapsedMilliseconds
                    $outStr = ""
                    try { $outStr = $r.Process.StandardOutput.ReadToEnd().Trim() } catch {}
                    $parsedCode = 0
                    if ([int]::TryParse($outStr, [ref]$parsedCode)) {
                        $r.HttpCode = $parsedCode
                    }
                    if (Test-Path -LiteralPath $r.TempFile) {
                        $r.Size = (Get-Item -LiteralPath $r.TempFile).Length
                        $r.IsValidPe = Test-PeHeader $r.TempFile
                    }
                    if ($null -eq $winner -and ($r.HttpCode -ge 200 -and $r.HttpCode -lt 300) -and $r.IsValidPe) {
                        $winner = $r
                    }
                }
                else {
                    $allDone = $false
                }
            }
        }
        if ($allDone) { break }
        Start-Sleep -Milliseconds 30
    }

    foreach ($r in $racers) {
        if (-not $r.Done) {
            try { $r.Process.Kill() } catch {}
            $r.ElapsedMs = [int]$raceStopwatch.ElapsedMilliseconds
        }
    }

    $orderedRacers = $racers | Sort-Object @{ Expression = { if ($_.Done) { $_.ElapsedMs } else { 999999 } } }
    foreach ($r in $orderedRacers) {
        $state = if (-not $r.Done) {
            "超时"
        }
        elseif ($r.IsValidPe -and $r.HttpCode -ge 200 -and $r.HttpCode -lt 300) {
            "PE正常 ($(Format-Bytes $r.Size))"
        }
        else {
            "失败 (HTTP $($r.HttpCode))"
        }
        $isWin = ($null -ne $winner -and $r.Name -eq $winner.Name)
        $suffix = if ($isWin) { "  <-- 竞速胜出!" } else { "" }
        $c = if ($isWin) { "Green" } elseif ($r.IsValidPe) { "White" } else { "DarkGray" }
        Write-Host ("  {0,-22} {1,5} ms  {2}{3}" -f $r.Name, $r.ElapsedMs, $state, $suffix) -ForegroundColor $c
    }
}
finally {
    foreach ($r in $racers) {
        if ($r.Process -and -not $r.Process.HasExited) {
            try { $r.Process.Kill() } catch {}
        }
        if ($r.Process) { $r.Process.Dispose() }
        if (Test-Path -LiteralPath $r.TempFile) {
            Remove-Item -LiteralPath $r.TempFile -Force -ErrorAction SilentlyContinue
        }
    }
}

Write-Host ""
