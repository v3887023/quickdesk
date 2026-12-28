use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::config::{decode_key_32, device_loopback_ip, AppConfig, DeviceConfig};
use crate::protocol::tunnel::{start_local_forwarder, ForwardEvent, PeerAuth};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnPhase {
    Idle,
    Connecting,
    Connected,
}

pub struct ActiveTunnel {
    pub cancel: CancellationToken,
}

pub type TunnelMap = Arc<Mutex<HashMap<String, Arc<ActiveTunnel>>>>;
pub type Notify = Arc<dyn Fn(String, String, ConnPhase, Option<String>) + Send + Sync>;

pub async fn forward_device(
    cfg: &AppConfig,
    device: &DeviceConfig,
    cancel: CancellationToken,
    on_event: impl Fn(ForwardEvent) + Send + Sync + 'static,
) -> Result<(String, u16)> {
    if cfg.server.id_server.trim().is_empty() || cfg.server.key.trim().is_empty() {
        bail!("请先在「服务器设置」中填写或导入服务器配置");
    }

    let auth = if device.auth_mode == "trusted_key" {
        let client_sk = decode_key_32(&cfg.client_sk_b64)?;
        let expected_peer_pk = if device.peer_pk_b64.trim().is_empty() {
            None
        } else {
            Some(decode_key_32(&device.peer_pk_b64)?)
        };
        PeerAuth::TrustedKey {
            client_sk,
            client_name: cfg.client_name.clone(),
            expected_peer_pk,
        }
    } else {
        PeerAuth::Password(device.password.clone())
    };

    let bind_ip = if device.mode == "rdp" {
        device_loopback_ip(device.peer_id.trim())
    } else {
        "127.0.0.1".to_string()
    };

    let bound_port = start_local_forwarder(
        cfg.server.clone(),
        cfg.my_id.clone(),
        device.peer_id.trim().to_string(),
        auth,
        if device.remote_host.trim().is_empty() {
            "127.0.0.1".to_string()
        } else {
            device.remote_host.trim().to_string()
        },
        device.remote_port,
        bind_ip.clone(),
        crate::edition::local_port(device.local_port),
        device.force_relay,
        cancel.clone(),
        on_event,
    )
    .await?;
    Ok((bind_ip, bound_port))
}

pub async fn launch_device(
    cfg: AppConfig,
    device: DeviceConfig,
    tunnels: TunnelMap,
    notify: Notify,
) -> Result<()> {
    let dev_id = device.id.clone();

    if device.mode == "rustdesk" {
        let exe = cfg.rustdesk_exe_path.trim();
        if exe.is_empty() || !std::path::Path::new(exe).exists() {
            bail!("未找到 RustDesk.exe，请在「服务器设置」中指定 RustDesk 客户端路径");
        }
        notify(
            dev_id.clone(),
            "正在呼起原版 RustDesk...".to_string(),
            ConnPhase::Idle,
            None,
        );
        Command::new(exe)
            .arg("--connect")
            .arg(device.peer_id.trim())
            .spawn()
            .map_err(|e| anyhow!("启动 RustDesk 失败: {}", e))?;
        notify(
            dev_id,
            "已通过 RustDesk 启动".to_string(),
            ConnPhase::Idle,
            None,
        );
        return Ok(());
    }

    let cancel = CancellationToken::new();
    if let Some(prev) = tunnels.lock().unwrap().insert(
        dev_id.clone(),
        Arc::new(ActiveTunnel {
            cancel: cancel.clone(),
        }),
    ) {
        prev.cancel.cancel();
    }
    let ever_connected = Arc::new(AtomicBool::new(false));
    let had_error = Arc::new(AtomicBool::new(false));
    let notify_fwd = notify.clone();
    let dev_id_fwd = dev_id.clone();
    let cancel_fwd = cancel.clone();
    let ever_fwd = ever_connected.clone();
    let err_fwd = had_error.clone();
    let bound_port = match forward_device(&cfg, &device, cancel.clone(), move |event| {
        match event {
            ForwardEvent::Connected(mode) => {
                ever_fwd.store(true, Ordering::SeqCst);
                notify_fwd(dev_id_fwd.clone(), format!("已连接 ({mode})"), ConnPhase::Connected, Some(mode.into()));
            }
            ForwardEvent::Failed { message, .. } => {
                err_fwd.store(true, Ordering::SeqCst);
                notify_fwd(dev_id_fwd.clone(), message, ConnPhase::Idle, None);
                if !ever_fwd.load(Ordering::SeqCst) {
                    cancel_fwd.cancel();
                }
            }
        }
    })
    .await
    {
        Ok((_, p)) => p,
        Err(e) => {
            cancel.cancel();
            tunnels.lock().unwrap().remove(&dev_id);
            return Err(e);
        }
    };

    let cleanup_on_err = |cancel: &CancellationToken, tunnels: &TunnelMap, dev_id: &str| {
        cancel.cancel();
        tunnels.lock().unwrap().remove(dev_id);
    };

    if !device.custom_cmd.trim().is_empty() {
        let cmd_str = device
            .custom_cmd
            .replace("{port}", &bound_port.to_string())
            .replace("{host}", "127.0.0.1");
        notify(
            dev_id.clone(),
            "正在连接客户端...".to_string(),
            ConnPhase::Connecting,
            None,
        );
        let mut child = match Command::new("cmd.exe").args(["/C", &cmd_str]).spawn() {
            Ok(c) => c,
            Err(e) => {
                cleanup_on_err(&cancel, &tunnels, &dev_id);
                bail!("执行自定义命令失败: {}", e);
            }
        };

        let cancel_wait = cancel.clone();
        let tunnels_wait = tunnels.clone();
        let dev_id_wait = dev_id.clone();
        let notify_wait = notify.clone();
        let err_wait = had_error.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {
                    cancel_wait.cancel();
                }
                _ = cancel_wait.cancelled() => {
                    let _ = child.kill().await;
                }
            }
            tunnels_wait.lock().unwrap().remove(&dev_id_wait);
            if !err_wait.load(Ordering::SeqCst) {
                notify_wait(
                    dev_id_wait,
                    "已断开（隧道已自动关闭）".to_string(),
                    ConnPhase::Idle,
                    None,
                );
            }
        });
    } else if device.mode == "ssh" {
        notify(
            dev_id.clone(),
            format!("SSH 隧道已就绪: 127.0.0.1:{}", bound_port),
            ConnPhase::Connecting,
            None,
        );
        let _ = Command::new("cmd.exe")
            .args([
                "/C",
                "start",
                "QuickDesk SSH",
                "ssh",
                "-p",
                &bound_port.to_string(),
                "127.0.0.1",
            ])
            .spawn();
    } else {
        notify(
            dev_id,
            format!("隧道就绪: 127.0.0.1:{} (等待客户端连接)", bound_port),
            ConnPhase::Connecting,
            None,
        );
    }

    Ok(())
}

pub fn stop_device_tunnel(dev_id: &str, tunnels: &TunnelMap) {
    if let Some(t) = tunnels.lock().unwrap().remove(dev_id) {
        t.cancel.cancel();
    }
}

pub fn stop_all_tunnels(tunnels: &TunnelMap) {
    let mut map = tunnels.lock().unwrap();
    for (_, t) in map.drain() {
        t.cancel.cancel();
    }
}

/// Install or uninstall Windows startup task for `quickdesk.exe --agent` (triggers UAC).
pub fn install_windows_agent_autostart(install: bool) -> Result<String> {
    let exe = if install {
        crate::install::expected_autostart_exe()?
    } else {
        std::env::current_exe()?
    };
    let exe_str = exe.to_string_lossy().to_string();
    let script_path = std::env::temp_dir().join("quickdesk_agent_autostart.ps1");
    let script = if install {
        format!(
            r#"
$ErrorActionPreference = 'Stop'
$action = New-ScheduledTaskAction -Execute '{}' -Argument '--agent'
$trigger = New-ScheduledTaskTrigger -AtStartup
$principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\SYSTEM' -LogonType ServiceAccount -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Seconds 0) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent' -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent'
"#,
            exe_str.replace('\'', "''")
        )
    } else {
        r#"
Stop-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent' -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name='quickdesk.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -like '*--agent*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
schtasks.exe /Delete /F /TN "\QuickDesk\QuickDeskHostAgent" 2>$null
"#
        .to_string()
    };
    crate::install::write_utf8_bom_file(&script_path, &script)?;
    let status = std::process::Command::new("powershell.exe")
        .env("QD_ELEVATED_SCRIPT", &script_path)
        .args([
            "-NoProfile",
            "-Command",
            r#"Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList ('-NoProfile -ExecutionPolicy Bypass -File "' + $env:QD_ELEVATED_SCRIPT + '"')"#,
        ])
        .status()?;
    let _ = std::fs::remove_file(&script_path);
    if !status.success() {
        bail!("管理员授权被取消或执行失败");
    }
    Ok(if install {
        "已安装开机后台被控自启（SYSTEM 权限）".to_string()
    } else {
        "已卸载开机后台被控自启".to_string()
    })
}

fn run_elevated_ps_script(file_name: &str, script: &str) -> Result<()> {
    let script_path = std::env::temp_dir().join(file_name);
    crate::install::write_utf8_bom_file(&script_path, script)?;
    let status = std::process::Command::new("powershell.exe")
        .env("QD_ELEVATED_SCRIPT", &script_path)
        .args([
            "-NoProfile",
            "-Command",
            r#"Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList ('-NoProfile -ExecutionPolicy Bypass -File "' + $env:QD_ELEVATED_SCRIPT + '"')"#,
        ])
        .status()?;
    let _ = std::fs::remove_file(&script_path);
    if !status.success() {
        bail!("管理员授权被取消或执行失败");
    }
    Ok(())
}

/// Enable or disable Windows RDP + GPU hardware acceleration (triggers UAC).
pub fn set_windows_rdp_gpu(enabled: bool) -> Result<String> {
    let script = if enabled {
        r#"
$ErrorActionPreference = 'Stop'
Set-ItemProperty -Path 'HKLM:\System\CurrentControlSet\Control\Terminal Server' -Name 'fDenyTSConnections' -Value 0 -Force
Enable-NetFirewallRule -DisplayGroup 'Remote Desktop' -ErrorAction SilentlyContinue
Enable-NetFirewallRule -DisplayGroup '远程桌面' -ErrorAction SilentlyContinue

$pol = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services'
if (-not (Test-Path $pol)) { New-Item -Path $pol -Force | Out-Null }
Set-ItemProperty -Path $pol -Name 'bEnumerateHWBeforeSW' -Value 1 -Type DWord -Force
Set-ItemProperty -Path $pol -Name 'AVCHardwareEncodePreferred' -Value 1 -Type DWord -Force
Set-ItemProperty -Path $pol -Name 'AVC444ModePreferred' -Value 1 -Type DWord -Force
"#
    } else {
        r#"
$ErrorActionPreference = 'SilentlyContinue'
$pol = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services'
if (Test-Path $pol) {
    Remove-ItemProperty -Path $pol -Name 'bEnumerateHWBeforeSW','AVCHardwareEncodePreferred','AVC444ModePreferred' -ErrorAction SilentlyContinue
}
"#
    };
    run_elevated_ps_script("quickdesk_rdp_gpu.ps1", script)?;
    Ok(if enabled {
        "已开启 RDP 与 GPU 硬件加速".to_string()
    } else {
        "已关闭 RDP GPU 硬件加速策略".to_string()
    })
}

/// Install or uninstall auto console restore + lock on RDP disconnect (triggers UAC).
pub fn set_windows_rdp_disconnect_guard(enabled: bool) -> Result<String> {
    if !enabled {
        let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
& C:\Windows\System32\schtasks.exe /Delete /F /TN "\QuickDesk\RestoreConsoleOnRdpDisconnect" 2>$null
& C:\Windows\System32\schtasks.exe /Delete /F /TN "\QuickDesk\LockConsoleSession" 2>$null
if (Test-Path 'C:\ProgramData\QuickDesk') {
    Remove-Item 'C:\ProgramData\QuickDesk' -Recurse -Force -ErrorAction SilentlyContinue
}
"#;
        run_elevated_ps_script("quickdesk_rdp_guard_off.ps1", script)?;
        return Ok("已关闭断开自动切回实体屏与锁屏".to_string());
    }

    let whoami = std::process::Command::new("whoami")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let dom = std::env::var("USERDOMAIN").unwrap_or_default();
            let usr = std::env::var("USERNAME").unwrap_or_default();
            if dom.is_empty() {
                usr
            } else {
                format!("{}\\{}", dom, usr)
            }
        });
    let escaped_user = whoami.replace('\'', "''");
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$user = '{user}'
if ([string]::IsNullOrWhiteSpace($user)) {{
    $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
}}
$shortUser = ($user -split '\\')[-1]

$progDir = 'C:\ProgramData\QuickDesk'
if (-not (Test-Path $progDir)) {{ New-Item -Path $progDir -ItemType Directory -Force | Out-Null }}
$restoreScript = @"
Start-Sleep -Seconds 2
`$quserOut = & C:\Windows\System32\quser.exe 2>&1
`$discSid = `$null
foreach (`$line in `$quserOut) {{
    if (`$line -match "(?i)^\s*>?$shortUser\s+(\d+)\s+Disc\b") {{
        `$discSid = `$Matches[1]
        break
    }}
}}
if (`$discSid) {{
    & C:\Windows\System32\tscon.exe `$discSid /dest:console 2>&1 | Out-Null
    if (`$LASTEXITCODE -eq 0) {{
        Start-Sleep -Milliseconds 300
        & C:\Windows\System32\schtasks.exe /Run /TN "\QuickDesk\LockConsoleSession" 2>&1 | Out-Null
    }}
}}
"@
[System.IO.File]::WriteAllText("$progDir\rdp-disconnect-restore.ps1", $restoreScript, (New-Object System.Text.UTF8Encoding($false)))

$t1 = @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <EventTrigger>
      <Enabled>true</Enabled>
      <Subscription>&lt;QueryList&gt;&lt;Query Id="0" Path="Microsoft-Windows-TerminalServices-LocalSessionManager/Operational"&gt;&lt;Select Path="Microsoft-Windows-TerminalServices-LocalSessionManager/Operational"&gt;*[System[Provider[@Name='Microsoft-Windows-TerminalServices-LocalSessionManager'] and EventID=24]]&lt;/Select&gt;&lt;/Query&gt;&lt;/QueryList&gt;</Subscription>
    </EventTrigger>
  </Triggers>
  <Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><Enabled>true</Enabled><Hidden>true</Hidden><ExecutionTimeLimit>PT1M</ExecutionTimeLimit></Settings>
  <Actions Context="Author"><Exec><Command>C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe</Command><Arguments>-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File "C:\ProgramData\QuickDesk\rdp-disconnect-restore.ps1"</Arguments></Exec></Actions>
</Task>
"@
$t2 = @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers />
  <Principals><Principal id="Author"><UserId>$user</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><Enabled>true</Enabled><Hidden>true</Hidden><ExecutionTimeLimit>PT1M</ExecutionTimeLimit></Settings>
  <Actions Context="Author"><Exec><Command>C:\Windows\System32\rundll32.exe</Command><Arguments>user32.dll,LockWorkStation</Arguments></Exec></Actions>
</Task>
"@
$f1 = Join-Path $env:TEMP 'qd_g1.xml'
$f2 = Join-Path $env:TEMP 'qd_g2.xml'
[System.IO.File]::WriteAllText($f1, $t1, [System.Text.Encoding]::Unicode)
[System.IO.File]::WriteAllText($f2, $t2, [System.Text.Encoding]::Unicode)
& C:\Windows\System32\schtasks.exe /Create /F /TN "\QuickDesk\RestoreConsoleOnRdpDisconnect" /XML $f1 | Out-Null
& C:\Windows\System32\schtasks.exe /Create /F /TN "\QuickDesk\LockConsoleSession" /XML $f2 | Out-Null
Remove-Item $f1, $f2 -Force -ErrorAction SilentlyContinue
"#,
        user = escaped_user
    );
    run_elevated_ps_script("quickdesk_rdp_guard_on.ps1", &script)?;
    Ok("已开启断开自动切回实体屏并锁屏".to_string())
}

/// Enable or disable 60 FPS RDP frame interval (`DWMFRAMEINTERVAL = 15`, triggers UAC).
pub fn set_windows_rdp_60fps(enabled: bool) -> Result<String> {
    let script_path = std::env::temp_dir().join("quickdesk_rdp_60fps.ps1");
    let script = if enabled {
        r#"
$ErrorActionPreference = 'Stop'
$ws = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations'
if (-not (Test-Path $ws)) { New-Item -Path $ws -Force | Out-Null }
Set-ItemProperty -Path $ws -Name 'DWMFRAMEINTERVAL' -Value 15 -Type DWord -Force
"#
    } else {
        r#"
$ErrorActionPreference = 'SilentlyContinue'
$ws = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations'
if (Test-Path $ws) {
    Remove-ItemProperty -Path $ws -Name 'DWMFRAMEINTERVAL' -ErrorAction SilentlyContinue
}
"#
    };
    std::fs::write(&script_path, script)?;
    let status = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            &format!(
                "Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','{}'",
                script_path.display()
            ),
        ])
        .status()?;
    let _ = std::fs::remove_file(&script_path);
    if !status.success() {
        bail!("管理员授权被取消或执行失败");
    }
    Ok(if enabled {
        "已解锁 RDP 60 FPS（重新连接或注销会话后生效）".to_string()
    } else {
        "已恢复默认 30 FPS（重新连接后生效）".to_string()
    })
}

/// Download and silently install Microsoft WHQL-signed Parsec Virtual Display Driver (triggers UAC).
pub fn install_parsec_virtual_display_driver() -> Result<String> {
    if crate::platform::is_virtual_display_driver_installed() {
        return Ok("虚拟显示器驱动已安装并就绪".to_string());
    }
    let installer = std::env::temp_dir().join("quickdesk_parsec_vdd_0.45.0.0.exe");
    let dl_script = std::env::temp_dir().join("quickdesk_download_vdd.ps1");
    crate::install::write_utf8_bom_file(
        &dl_script,
        r#"
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$ProgressPreference = 'SilentlyContinue'
Invoke-WebRequest -Uri 'https://builds.parsec.app/vdd/parsec-vdd-0.45.0.0.exe' -OutFile $env:QD_VDD_OUT -TimeoutSec 60 -UseBasicParsing
"#,
    )?;
    let dl_status = crate::install::hidden_powershell(&dl_script)
        .env("QD_VDD_OUT", &installer)
        .status();
    let _ = std::fs::remove_file(&dl_script);
    if !dl_status.map(|s| s.success()).unwrap_or(false) {
        let _ = std::fs::remove_file(&installer);
        bail!("下载 Parsec 虚拟显示器驱动失败，请检查网络连接");
    }
    let bytes = std::fs::read(&installer).unwrap_or_default();
    if bytes.len() < 100 * 1024 || &bytes[0..2] != b"MZ" {
        let _ = std::fs::remove_file(&installer);
        bail!("下载的虚拟显示器驱动安装包无效");
    }

    let inst_escaped = installer.to_string_lossy().replace('\'', "''");
    let install_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$exe = '{inst_escaped}'
$proc = Start-Process -FilePath $exe -ArgumentList '/S' -Wait -PassThru
if ($proc.ExitCode -ne 0) {{ throw "安装程序退出码 $($proc.ExitCode)" }}
$modes = @(
    @{{ w = 2400; h = 1080; hz = 60 }},
    @{{ w = 2340; h = 1080; hz = 60 }},
    @{{ w = 2560; h = 1152; hz = 60 }},
    @{{ w = 2780; h = 1264; hz = 60 }},
    @{{ w = 2800; h = 1968; hz = 60 }}
)
for ($i = 0; $i -lt $modes.Count; $i++) {{
    $k = "HKLM:\SOFTWARE\Parsec\vdd\$i"
    if (-not (Test-Path $k)) {{
        New-Item -Path $k -Force | Out-Null
        Set-ItemProperty -Path $k -Name 'width' -Value $modes[$i].w -Type DWord -Force
        Set-ItemProperty -Path $k -Name 'height' -Value $modes[$i].h -Type DWord -Force
        Set-ItemProperty -Path $k -Name 'hz' -Value $modes[$i].hz -Type DWord -Force
    }}
}}
for ($r = 0; $r -lt 20; $r++) {{
    $dev = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object {{ $_.FriendlyName -like '*Parsec*' -and $_.Status -eq 'OK' }}
    if ($dev) {{ break }}
    Start-Sleep -Milliseconds 300
}}
Remove-Item -LiteralPath $exe -Force -ErrorAction SilentlyContinue
"#
    );
    let res = run_elevated_ps_script("quickdesk_install_vdd.ps1", &install_script);
    let _ = std::fs::remove_file(&installer);
    res?;
    for _ in 0..10 {
        if crate::platform::is_virtual_display_driver_installed() {
            return Ok("已安装 Parsec 虚拟显示器驱动并启用".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    bail!("虚拟显示器驱动安装完成但未就绪，请尝试重启电脑或重试")
}
