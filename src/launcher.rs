use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::config::{decode_key_32, device_loopback_ip, AppConfig, DeviceConfig};
use crate::protocol::tunnel::{start_local_forwarder, PeerAuth};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnPhase {
    Idle,
    Connecting,
    Connected,
}

pub struct ActiveTunnel {
    pub cancel: CancellationToken,
}

pub type TunnelMap = Arc<Mutex<HashMap<String, ActiveTunnel>>>;

pub async fn launch_device(
    cfg: AppConfig,
    device: DeviceConfig,
    tunnels: TunnelMap,
    notify: Arc<dyn Fn(String, String, ConnPhase, Option<String>) + Send + Sync>,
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
        notify(dev_id, "已通过 RustDesk 启动".to_string(), ConnPhase::Idle, None);
        return Ok(());
    }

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

    {
        let mut map = tunnels.lock().unwrap();
        if let Some(prev) = map.remove(&dev_id) {
            prev.cancel.cancel();
        }
    }

    let cancel = CancellationToken::new();
    {
        let mut map = tunnels.lock().unwrap();
        map.insert(
            dev_id.clone(),
            ActiveTunnel {
                cancel: cancel.clone(),
            },
        );
    }

    let bind_ip = if device.mode == "rdp" {
        device_loopback_ip(device.peer_id.trim())
    } else {
        "127.0.0.1".to_string()
    };

    let ever_connected = Arc::new(AtomicBool::new(false));
    let had_error = Arc::new(AtomicBool::new(false));
    let notify_fwd = notify.clone();
    let dev_id_fwd = dev_id.clone();
    let cancel_fwd = cancel.clone();
    let ever_fwd = ever_connected.clone();
    let err_fwd = had_error.clone();
    let bound_port = match start_local_forwarder(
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
        device.local_port,
        device.force_relay,
        cancel.clone(),
        move |status, ok, mode| {
            if ok {
                ever_fwd.store(true, Ordering::SeqCst);
                notify_fwd(dev_id_fwd.clone(), status, ConnPhase::Connected, mode);
            } else {
                err_fwd.store(true, Ordering::SeqCst);
                notify_fwd(dev_id_fwd.clone(), status, ConnPhase::Idle, None);
                if !ever_fwd.load(Ordering::SeqCst) {
                    cancel_fwd.cancel();
                }
            }
        },
    )
    .await
    {
        Ok(p) => p,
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

    if device.mode == "rdp" {
        notify(
            dev_id.clone(),
            "正在连接远端...".to_string(),
            ConnPhase::Connecting,
            None,
        );

        let _ = crate::platform::apply_mstsc_options(crate::platform::RdpClientOptions {
            hide_bar: cfg.hide_rdp_bar,
            audio_mode: cfg.rdp_audio_mode,
            redirect_clipboard: cfg.rdp_redirect_clipboard,
        });
        let mstsc_bin = if std::path::Path::new(r"C:\Windows\System32\mstsc.exe").exists() {
            r"C:\Windows\System32\mstsc.exe"
        } else {
            "mstsc.exe"
        };
        let mstsc_args = build_mstsc_args(&bind_ip, bound_port, &device);
        let mut cmd = Command::new(mstsc_bin);
        for a in &mstsc_args {
            cmd.arg(a);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                cleanup_on_err(&cancel, &tunnels, &dev_id);
                bail!("启动 mstsc.exe 失败: {}", e);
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
    } else if !device.custom_cmd.trim().is_empty() {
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
"#,
            exe_str.replace('\'', "''")
        )
    } else {
        r#"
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

pub fn build_mstsc_args(bind_ip: &str, bound_port: u16, device: &DeviceConfig) -> Vec<String> {
    let mut args = vec![format!("/v:{}:{}", bind_ip, bound_port)];
    match device.rdp_preset.as_str() {
        "4k_fullscreen" => {
            args.push("/w:3840".to_string());
            args.push("/h:2160".to_string());
            args.push("/f".to_string());
        }
        "2k_fullscreen" | "2k_window" => {
            args.push("/w:2560".to_string());
            args.push("/h:1440".to_string());
            args.push("/f".to_string());
        }
        "1080p_fullscreen" | "1080p_window" => {
            args.push("/w:1920".to_string());
            args.push("/h:1080".to_string());
            args.push("/f".to_string());
        }
        "multimon" => {
            args.push("/multimon".to_string());
        }
        "custom" => {
            if device.rdp_width >= 640 && device.rdp_height >= 480 {
                args.push(format!("/w:{}", device.rdp_width));
                args.push(format!("/h:{}", device.rdp_height));
            }
            args.push("/f".to_string());
        }
        _ => {
            args.push("/f".to_string());
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dev(preset: &str, w: u32, h: u32, fs: bool) -> DeviceConfig {
        DeviceConfig {
            id: "d1".to_string(),
            name: "Test".to_string(),
            os: "windows".to_string(),
            mode: "rdp".to_string(),
            peer_id: "123456789".to_string(),
            auth_mode: "trusted_key".to_string(),
            peer_pk_b64: String::new(),
            password: String::new(),
            remote_host: "127.0.0.1".to_string(),
            remote_port: 3389,
            local_port: 13389,
            force_relay: false,
            rdp_preset: preset.to_string(),
            rdp_width: w,
            rdp_height: h,
            rdp_fullscreen: fs,
            custom_cmd: String::new(),
            pinned: false,
            group: String::new(),
            last_connected_ts: 0,
        }
    }

    #[test]
    fn test_build_mstsc_args_presets_and_custom() {
        assert_eq!(
            build_mstsc_args("127.0.0.1", 13389, &sample_dev("4k_fullscreen", 0, 0, true)),
            vec!["/v:127.0.0.1:13389", "/w:3840", "/h:2160", "/f"]
        );
        assert_eq!(
            build_mstsc_args("127.0.0.1", 13389, &sample_dev("2k_window", 0, 0, false)),
            vec!["/v:127.0.0.1:13389", "/w:2560", "/h:1440", "/f"]
        );
        assert_eq!(
            build_mstsc_args("127.0.0.1", 13389, &sample_dev("custom", 3440, 1440, false)),
            vec!["/v:127.0.0.1:13389", "/w:3440", "/h:1440", "/f"]
        );
        assert_eq!(
            build_mstsc_args("127.0.0.1", 13389, &sample_dev("custom", 3840, 1600, true)),
            vec!["/v:127.0.0.1:13389", "/w:3840", "/h:1600", "/f"]
        );
        assert_eq!(
            build_mstsc_args("127.0.0.1", 13389, &sample_dev("fullscreen_auto", 0, 0, true)),
            vec!["/v:127.0.0.1:13389", "/f"]
        );
        assert_eq!(
            build_mstsc_args("127.0.0.1", 13389, &sample_dev("multimon", 0, 0, true)),
            vec!["/v:127.0.0.1:13389", "/multimon"]
        );
    }
}
