//! Windows Dev 的局域网 Mac 入口。连接独立授权的 QuickDesk Host 和原生查看器。
//! 会话拥有两个 SSH 子进程和查看器，停止时仅回收本次连接。
use crate::{
    config::{decode_key_32, AppConfig, DeviceConfig},
    launcher::{ConnPhase, Notify},
    protocol::tunnel::{
        bridge_encrypted_tcp_with_stats, login_mac_stream, BridgeTraffic, PeerAuth,
    },
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    net::{Ipv4Addr, TcpListener},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
mod viewer;
use crate::workspace::SessionViews;
#[cfg(feature = "tauri-workspace")]
use crate::workspace;
use zeroize::Zeroizing;

fn ssh() -> Result<Command> {
    let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").context("未找到系统目录")?)
        .join("System32/OpenSSH/ssh.exe");
    let mut cmd = Command::new(exe);
    cmd.kill_on_drop(true)
        .creation_flags(0x08000000)
        .args([
            "-T",
            "-p",
            "22",
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ConnectTimeout=6",
            "-o",
            "ServerAliveInterval=10",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "ExitOnForwardFailure=yes",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

fn endpoint(line: &str) -> Result<(&str, u16, &str)> {
    let fields: Vec<_> = line.split_whitespace().collect();
    match fields.as_slice() {
        ["missing"] => bail!("Mac 未安装 QuickDesk Host"),
        ["permission"] => bail!("请在 Mac 允许 QuickDesk Host 录屏和辅助功能"),
        ["disabled"] => bail!("请在被控 Mac 的 QuickDesk 中启用被控"),
        [dir, port, token] => {
            let suffix = dir
                .strip_prefix("/tmp/quickview.")
                .context("无效的共享目录")?;
            ensure!(
                suffix.len() == 8 && suffix.bytes().all(|c| c.is_ascii_alphanumeric()),
                "无效的共享目录"
            );
            let port = port.parse::<u16>().context("共享端口无效")?;
            ensure!(
                port != 0 && token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()),
                "共享响应无效"
            );
            Ok((dir, port, token))
        }
        _ => bail!("无法启动 Mac 共享，请检查 SSH 密钥、主机信任及 QuickDesk Host"),
    }
}

// 心跳与采集内容和用户输入无关。静止桌面也要保持授权连接，控制管道失效则退出。
async fn supervise(
    span: &crate::diagnostics::Span,
    capture: &mut Child,
    tunnel: &mut Child,
    viewer: &mut Child,
    output: &mut tokio::process::ChildStdout,
    mut input: tokio::process::ChildStdin,
) -> Result<std::process::ExitStatus> {
    // Child::wait() 首次轮询会关闭它持有的 stdin。先取出两条管道，
    // 让心跳和光标回退使用的 SSH 输入一直存活到本次会话结束。
    let mut control = capture.stdin.take().context("Mac 控制管道已关闭")?;
    let _tunnel_input = tunnel.stdin.take().context("Mac 隧道不可用")?;
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let pump = async {
        // 查看器关闭光标管道时仍由桌面连接决定退出。
        let _ = tokio::io::copy(output, &mut input).await;
        drop(input);
    };
    tokio::pin!(pump);
    let mut pumping = true;
    loop {
        tokio::select! {
            biased;
            result=viewer.wait()=>return Ok(result?),
            _=capture.wait()=>{span.mark("capture_exit");bail!("Mac 共享控制连接已结束")},
            _=tunnel.wait()=>{span.mark("tunnel_exit");bail!("Mac 传输连接已结束")},
            _=tick.tick()=>{
                timeout(Duration::from_secs(5),control.write_all(b"alive\n")).await.inspect_err(|_|span.mark("heartbeat_timeout")).context("发送 Mac 心跳超时")??;
            }
            _=&mut pump, if pumping=>pumping=false,
        }
    }
}

pub async fn run(
    cfg: &AppConfig,
    d: &DeviceConfig,
    cancel: CancellationToken,
    notify: &Notify,
    span: &crate::diagnostics::Span,
) -> Result<()> {
    if d.auth_mode == "trusted_key" {
        return run_relay(cfg, d, cancel, notify, span).await;
    }
    run_lan_ssh(d, notify, span).await
}

#[cfg(feature = "tauri-workspace")]
fn preferred_display_size(panel_hwnd: Option<isize>) -> Option<(u32, u32, Option<u32>)> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, DEVMODEW,
        ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
        MONITOR_DEFAULTTOPRIMARY,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    unsafe {
        let hmon = match panel_hwnd.filter(|&h| h != 0) {
            Some(h) => MonitorFromWindow(h as HWND, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        };
        if hmon.is_null() {
            return None;
        }
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut MONITORINFO) == 0 {
            return None;
        }
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) == 0 {
            return None;
        }
        if (640..=7680).contains(&dm.dmPelsWidth) && (480..=4320).contains(&dm.dmPelsHeight) {
            let mut dpi_x: u32 = 0;
            let mut dpi_y: u32 = 0;
            let scale_pct = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
                && dpi_x >= 96
            {
                Some(((dpi_x * 100 + 48) / 96).clamp(100, 500))
            } else {
                None
            };
            Some((dm.dmPelsWidth & !1, dm.dmPelsHeight & !1, scale_pct))
        } else {
            None
        }
    }
}

#[cfg(not(feature = "tauri-workspace"))]
fn preferred_display_size(_panel_hwnd: Option<isize>) -> Option<(u32, u32, Option<u32>)> {
    None
}

async fn run_relay(
    cfg: &AppConfig,
    d: &DeviceConfig,
    cancel: CancellationToken,
    notify: &Notify,
    span: &crate::diagnostics::Span,
) -> Result<()> {
    ensure!(
        d.os == "macos" || d.os == "windows" || d.os == "linux",
        "仅支持 macOS / Windows / Linux QuickView 设备"
    );
    let target_label = match d.os.as_str() {
        "macos" => "Mac",
        "linux" => "Linux",
        _ => "Windows",
    };
    let exe = crate::desktop_components::executable(crate::desktop_components::Component::QuickView)?;
    ensure!(exe.is_file(), "缺少 QuickViewCursor.exe，请构建 Mac 查看器组件");

    let client_sk = decode_key_32(&cfg.client_sk_b64)?;
    let expected_peer_pk = if d.peer_pk_b64.trim().is_empty() {
        None
    } else {
        Some(decode_key_32(&d.peer_pk_b64)?)
    };
    let auth = PeerAuth::TrustedKey {
        client_sk,
        client_name: cfg.client_name.clone(),
        expected_peer_pk,
    };

    span.mark("relay_mac_connect");
    #[cfg(feature = "tauri-workspace")]
    let mut view = if workspace::tauri_active() {
        Some(SessionViews::open_quickview(&d.id, &d.name, d.os != "windows").await?)
    } else {
        None
    };
    #[cfg(not(feature = "tauri-workspace"))]
    let mut view: Option<SessionViews> = None;

    const MAX_RECONNECTS: usize = 6;
    let mut attempt: usize = 0;

    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        #[cfg(feature = "tauri-workspace")]
        let panel_hwnd = view.as_ref().and_then(|v| v.primary_panel().ok());
        #[cfg(not(feature = "tauri-workspace"))]
        let panel_hwnd: Option<isize> = None;
        let req_size = preferred_display_size(panel_hwnd);

        let (peer_stream, mode_label) = match login_mac_stream(
            span,
            &cfg.server,
            &cfg.my_id,
            d.peer_id.trim(),
            &auth,
            0,
            req_size,
            d.force_relay,
        )
        .await
        {
            Ok(pair) => {
                attempt = 0;
                pair
            }
            Err(err) => {
                if attempt == 0 || attempt >= MAX_RECONNECTS || cancel.is_cancelled() {
                    return Err(err);
                }
                attempt += 1;
                if let Some(tab) = &view {
                    let _ = tab.recovering(attempt, MAX_RECONNECTS);
                }
                notify(
                    d.id.clone(),
                    format!("{target_label} 断线重连中 ({attempt}/{MAX_RECONNECTS})…"),
                    ConnPhase::Connecting,
                    None,
                );
                let wait_ms = match attempt {
                    1 => 500,
                    2 => 700,
                    3 | 4 => 1000,
                    _ => 1500,
                };
                tokio::select! {
                    _ = cancel.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                }
                continue;
            }
        };
        span.mark("relay_mac_authenticated");

        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let local_port = listener.local_addr()?.port();
        let local_token = "QD_MAC_RELAY_V1_________________";

        let mut command = Command::new(&exe);
        command
            .args([
                "127.0.0.1",
                &local_port.to_string(),
                "--immediate",
            ])
            .env_remove("QUICKDESK_VIEW_PARENT")
            .env_remove("QUICKDESK_TAB_OWNER")
            .env_remove("QUICKDESK_QUICKVIEW_EMBEDDED")
            .env("QUICKVIEW_TOKEN", local_token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .creation_flags(0x08000000);
        #[cfg(feature = "tauri-workspace")]
        if let Some(tab) = &view {
            command
                .env("QUICKDESK_VIEW_PARENT", tab.primary_panel()?.to_string())
                .env("QUICKDESK_TAB_OWNER", tab.owner.to_string())
                .env("QUICKDESK_QUICKVIEW_EMBEDDED", "1")
                .stdout(Stdio::piped());
        }
        let mut viewer = command.spawn()?;

        let (mut viewer_tcp, _) = timeout(Duration::from_secs(10), listener.accept())
            .await
            .context("等待本地 Mac 查看器连接超时")??;
        let _ = viewer_tcp.set_nodelay(true);
        let mut got_token = [0u8; 32];
        timeout(Duration::from_secs(5), viewer_tcp.read_exact(&mut got_token))
            .await
            .context("读取本地查看器握手超时")??;
        ensure!(&got_token == local_token.as_bytes(), "本地查看器令牌校验失败");
        drop(listener);

        let traffic = std::sync::Arc::new(BridgeTraffic::default());
        let session_started = std::time::Instant::now();
        let bridge_cancel = cancel.child_token();
        let bridge_token = bridge_cancel.clone();
        let bridge_traffic = traffic.clone();
        let mut bridge_task = tokio::spawn(async move {
            bridge_encrypted_tcp_with_stats(peer_stream, viewer_tcp, bridge_token, Some(bridge_traffic)).await
        });

        #[cfg(feature = "tauri-workspace")]
        let stats_out = if let Some(tab) = &mut view {
            match viewer::attach(&mut viewer, tab).await? {
                Some(pair) => Some(pair),
                None => {
                    bridge_cancel.cancel();
                    let _ = viewer.kill().await;
                    return Ok(());
                }
            }
        } else {
            viewer::wait_viewer(&mut viewer).await?;
            None
        };
        #[cfg(not(feature = "tauri-workspace"))]
        {
            viewer::wait_viewer(&mut viewer).await?;
        }

        #[cfg(feature = "tauri-workspace")]
        let total_gaps = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        #[cfg(feature = "tauri-workspace")]
        let last_dims = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));

        #[cfg(feature = "tauri-workspace")]
        if let (Some(tab), Some((mut stdout_reader, init_w, init_h))) = (view.as_ref(), stats_out) {
            let stats_tab_key = tab.key().to_string();
            let stats_cancel = bridge_cancel.clone();
            let stats_traffic = traffic.clone();
            let stats_route = mode_label.to_string();
            let stats_gaps = total_gaps.clone();
            let stats_dims = last_dims.clone();
            if init_w > 0 && init_h > 0 {
                stats_dims.store(((init_w as u64) << 32) | (init_h as u64), std::sync::atomic::Ordering::Relaxed);
            }
            tokio::spawn(async move {
                let mut cur = workspace::QuickViewStats {
                    route: stats_route,
                    width: init_w,
                    height: init_h,
                    ..Default::default()
                };
                let mut prev_rx = 0u64;
                let mut line = String::new();
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        _ = stats_cancel.cancelled() => break,
                        _ = tick.tick() => {
                            let rx = stats_traffic.rx_bytes.load(std::sync::atomic::Ordering::Relaxed);
                            let tx = stats_traffic.tx_bytes.load(std::sync::atomic::Ordering::Relaxed);
                            cur.rx_bps = rx.saturating_sub(prev_rx);
                            cur.rx_bytes = rx;
                            cur.tx_bytes = tx;
                            prev_rx = rx;
                            workspace::update_stats_for_key(&stats_tab_key, cur.clone());
                        }
                        res = stdout_reader.read_line(&mut line) => {
                            match res {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {
                                    if let Some(rest) = line.trim().strip_prefix("QUICKVIEW_STATS ") {
                                        let mut parts = rest.split_whitespace();
                                        if let (Some(w), Some(h), Some(fps), Some(lag), Some(gaps), Some(path)) = (
                                            parts.next().and_then(|s| s.parse::<u32>().ok()),
                                            parts.next().and_then(|s| s.parse::<u32>().ok()),
                                            parts.next().and_then(|s| s.parse::<f32>().ok()),
                                            parts.next().and_then(|s| s.parse::<f32>().ok()),
                                            parts.next().and_then(|s| s.parse::<u32>().ok()),
                                            parts.next(),
                                        ) {
                                            cur.width = w;
                                            cur.height = h;
                                            cur.fps = fps;
                                            cur.lag_ms = lag;
                                            cur.gaps = gaps;
                                            cur.path = if path == "-" { String::new() } else { path.to_string() };
                                            stats_gaps.fetch_add(gaps as u64, std::sync::atomic::Ordering::Relaxed);
                                            stats_dims.store(((w as u64) << 32) | (h as u64), std::sync::atomic::Ordering::Relaxed);
                                        }
                                    } else if let Some(rest) = line.trim().strip_prefix("QUICKVIEW_CLIP ") {
                                        let mut parts = rest.split_whitespace();
                                        if let (Some(st), Some(rec), Some(tot)) = (
                                            parts.next(),
                                            parts.next().and_then(|s| s.parse::<u64>().ok()),
                                            parts.next().and_then(|s| s.parse::<u64>().ok()),
                                        ) {
                                            cur.clip_state = if st == "idle" { String::new() } else { st.to_string() };
                                            cur.clip_received = rec;
                                            cur.clip_total = tot;
                                            workspace::update_stats_for_key(&stats_tab_key, cur.clone());
                                        }
                                    }
                                    line.clear();
                                }
                            }
                        }
                    }
                }
            });
        }

        span.mark("viewer_ready");
        notify(
            d.id.clone(),
            format!("{target_label} 已连接 ({mode_label})"),
            ConnPhase::Connected,
            Some(mode_label.into()),
        );

        let closed = async {
            match &mut view {
                Some(tab) => tab.wait_closed().await,
                None => std::future::pending().await,
            }
        };

        let log_summary = |ok_or_end: bool| {
            let dur_ms = session_started.elapsed().as_millis().max(1) as u64;
            let rx = traffic.rx_bytes.load(std::sync::atomic::Ordering::Relaxed);
            let tx = traffic.tx_bytes.load(std::sync::atomic::Ordering::Relaxed);
            let avg_kbps = (rx.saturating_mul(8)) / dur_ms;
            #[cfg(feature = "tauri-workspace")]
            let (gaps_v, dims_v) = (
                total_gaps.load(std::sync::atomic::Ordering::Relaxed),
                last_dims.load(std::sync::atomic::Ordering::Relaxed),
            );
            #[cfg(not(feature = "tauri-workspace"))]
            let (gaps_v, dims_v) = (0u64, 0u64);
            span.event(
                "quickview_session_summary",
                &[
                    ("clean", ok_or_end as i64),
                    ("duration_ms", dur_ms as i64),
                    ("rx_bytes", rx as i64),
                    ("tx_bytes", tx as i64),
                    ("avg_kbps", avg_kbps as i64),
                    ("gaps", gaps_v as i64),
                    ("width", (dims_v >> 32) as i64),
                    ("height", (dims_v & 0xFFFF_FFFF) as i64),
                ],
            );
        };

        let drop_reason: Result<()> = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                bridge_cancel.cancel();
                let _ = viewer.kill().await;
                log_summary(true);
                return Ok(());
            }
            closed = closed => {
                span.mark("view_closed");
                bridge_cancel.cancel();
                let _ = viewer.kill().await;
                log_summary(true);
                return closed;
            }
            res = &mut bridge_task => {
                bridge_cancel.cancel();
                let _ = viewer.kill().await;
                log_summary(false);
                match res {
                    Ok(Ok(())) => Err(anyhow::anyhow!("Mac 连接已断开")),
                    Ok(Err(e)) => Err(e),
                    Err(e) => Err(anyhow::anyhow!("传输任务异常: {e}")),
                }
            }
            status = viewer.wait() => {
                bridge_cancel.cancel();
                let st = status?;
                span.event("viewer_exit", &[("code", st.code().unwrap_or(-1) as i64)]);
                log_summary(st.success());
                if st.success() {
                    return Ok(());
                }
                Err(anyhow::anyhow!("Mac 查看器已退出 ({st})"))
            }
        };

        if view.is_none() || cancel.is_cancelled() || attempt >= MAX_RECONNECTS {
            return drop_reason;
        }
        attempt += 1;
        if let Some(tab) = &view {
            let _ = tab.recovering(attempt, MAX_RECONNECTS);
        }
        notify(
            d.id.clone(),
            format!("{target_label} 断线重连中 ({attempt}/{MAX_RECONNECTS})…"),
            ConnPhase::Connecting,
            None,
        );
        let wait_ms = match attempt {
            1 => 500,
            2 => 700,
            3 | 4 => 1000,
            _ => 1500,
        };
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
        }
    }
}

async fn run_lan_ssh(d: &DeviceConfig, notify: &Notify, span: &crate::diagnostics::Span) -> Result<()> {
    let ip = d.peer_id.parse::<Ipv4Addr>()?;
    ensure!(
        ip.is_private() && d.os == "macos" && d.auth_mode == "lan" && d.remote_port == 22,
        "仅允许局域网 Mac"
    );
    let exe = crate::desktop_components::executable(crate::desktop_components::Component::QuickView)?;
    ensure!(
        exe.is_file(),
        "缺少 QuickViewCursor.exe，请构建 Mac 查看器组件"
    );
    #[cfg(feature = "tauri-workspace")]
    let mut view = if workspace::tauri_active() {
        Some(SessionViews::open_quickview(&d.id, &d.name, d.os != "windows").await?)
    } else {
        None
    };
    #[cfg(not(feature = "tauri-workspace"))]
    let mut view: Option<SessionViews> = None;
    let host = ip.to_string();
    let script = include_str!("quickview/start.sh").replace('\r', "");
    span.mark("ssh_capture");
    let mut capture = ssh()?
        .arg(&host)
        .arg(script)
        .spawn()
        .context("无法启动系统 OpenSSH")?;
    let mut line = Zeroizing::new(String::new());
    let source = capture.stdout.take().context("无法读取 Mac 共享状态")?;
    timeout(
        Duration::from_secs(20),
        BufReader::new(source.take(256)).read_line(&mut line),
    )
    .await
    .context("Mac 共享启动超时")??;
    let (dir, remote, token) = endpoint(&line).inspect_err(|_| {
        span.mark(match line.trim() {
            "permission" => "permission_required",
            "missing" => "host_missing",
            _ => "invalid_response",
        })
    })?;
    span.mark("capture_ready");
    let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port();
    let forward = format!("127.0.0.1:{local}:127.0.0.1:{remote}");
    // 光标辅助程序随 Mac 应用一同签名，连接时不在远端编译。光标退出不切断视频转发。
    let cursor = format!(
        r#"cd {dir} || exit 1; printf OK; for app in "$HOME/Applications/QuickDesk.app" "/Applications/QuickDesk.app" "$HOME/Applications/QuickDesk Host.app"; do cursor="$app/Contents/Helpers/QuickDeskCursor"; if [ -x "$cursor" ]; then "$cursor"; break; fi; done; cat >/dev/null"#
    );
    let mut tunnel = ssh()?.args(["-L", &forward, &host, &cursor]).spawn()?;
    let mut output = tunnel.stdout.take().context("读取 Mac 隧道失败")?;
    let mut ready = [0; 2];
    timeout(Duration::from_secs(10), output.read_exact(&mut ready))
        .await
        .context("Mac 隧道启动超时")??;
    ensure!(&ready == b"OK", "Mac 隧道启动失败");
    span.mark("ssh_tunnel_ready");
    let mut command = Command::new(exe);
    command
        .args([
            "127.0.0.1",
            &local.to_string(),
            "--immediate",
            "--cursor-feed",
        ])
        .env_remove("QUICKDESK_VIEW_PARENT")
        .env_remove("QUICKDESK_TAB_OWNER")
        .env_remove("QUICKDESK_QUICKVIEW_EMBEDDED")
        .env("QUICKVIEW_TOKEN", token)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(0x08000000);
    #[cfg(feature = "tauri-workspace")]
    if let Some(tab) = &view {
        command
            .env("QUICKDESK_VIEW_PARENT", tab.primary_panel()?.to_string())
            .env("QUICKDESK_TAB_OWNER", tab.owner.to_string())
            .env("QUICKDESK_QUICKVIEW_EMBEDDED", "1")
            .stdout(Stdio::piped());
    }
    let mut viewer = command.spawn()?;
    drop(line);
    let input = viewer.stdin.take().context("无法同步光标")?;
    let label = if let Some(tab) = &mut view {
        if viewer::attach(&mut viewer, tab).await?.is_none() {
            return Ok(());
        }
        "LAN · QuickView · Tab"
    } else {
        viewer::wait_viewer(&mut viewer).await?;
        "LAN · QuickView"
    };
    span.mark("viewer_ready");
    notify(
        d.id.clone(),
        "Mac 已连接".into(),
        ConnPhase::Connected,
        Some(label.into()),
    );
    let closed = async {
        match &mut view {
            Some(tab) => tab.wait_closed().await,
            None => std::future::pending().await,
        }
    };
    let result = tokio::select! {
        biased;
        closed=closed=>{span.mark("view_closed");return closed;},
        r=supervise(span,&mut capture,&mut tunnel,&mut viewer,&mut output,input)=>r?,
    };
    let _ = timeout(Duration::from_secs(2), capture.wait()).await;
    span.event(
        "viewer_exit",
        &[("code", result.code().unwrap_or(-1) as i64)],
    );
    ensure!(result.success(), "Mac 查看器已退出");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // 仿真两条 SSH 管道和一个查看器。控制端必须在等待进程的同时继续发送心跳。
    #[tokio::test]
    async fn waiting_for_exit_preserves_the_control_and_cursor_pipes() {
        fn process(script: &str) -> Child {
            Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .creation_flags(0x08000000)
                .kill_on_drop(true)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        }
        let mut capture=process("if ([Console]::ReadLine() -eq 'alive') { [Console]::WriteLine('ack'); [void][Console]::ReadLine() }");
        let mut tunnel = process("[Console]::WriteLine('cursor');[void][Console]::ReadLine()");
        let mut viewer = process("if ([Console]::ReadLine() -ne 'cursor') { exit 1 }");
        let mut ctrl = BufReader::new(capture.stdout.take().unwrap());
        let mut out = tunnel.stdout.take().unwrap();
        let input = viewer.stdin.take().unwrap();
        let result = timeout(
            Duration::from_secs(12),
            supervise(
                &crate::diagnostics::Span::new("test"),
                &mut capture,
                &mut tunnel,
                &mut viewer,
                &mut out,
                input,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(result.success());
        let mut reply = String::new();
        timeout(Duration::from_secs(5), ctrl.read_line(&mut reply))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply.trim(), "ack");
    }

    #[test]
    fn only_expected_reply() {
        let t = "A".repeat(32);
        assert_eq!(
            endpoint(&format!("/tmp/quickview.A1234abc 54321 {t}\n"))
                .unwrap()
                .1,
            54321
        );
        for bad in [
            "permission",
            "missing",
            "/tmp/quickview.A1;34abc 54321 TOKEN",
            "/tmp/quickview.A1234abc 0 TOKEN",
            "/tmp/quickview.A1234abc 99 bad",
        ] {
            assert!(endpoint(&bad.replace("TOKEN", &t)).is_err());
        }
    }
}
