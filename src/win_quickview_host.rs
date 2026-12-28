use crate::desktop_components::{executable, Component};
use crate::diagnostics::Span;
use crate::protocol::host::{
    handle_peer_tcp_direct, send_login_error, send_peer_info, HostCallbacks, HostRuntimeState,
    HostSessionInfo,
};
use crate::protocol::tunnel::{bridge_encrypted_tcp, FramedPeerStream, LAN_DIRECT_PORT};
use anyhow::{bail, ensure, Context, Result};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::process::Command;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const FLAG_DISABLE_AUDIO: i32 = 1 << 29;

fn parse_ready(line: &str) -> Result<(u16, String)> {
    let mut parts = line.split_whitespace();
    ensure!(
        parts.next() == Some("QUICKVIEW_HOST_READY"),
        "QuickViewHost 启动输出无效"
    );
    let port = parts
        .next()
        .context("缺少端口")?
        .parse::<u16>()
        .context("无效端口")?;
    let token = parts.next().context("缺少令牌")?.to_string();
    ensure!(
        port != 0 && token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "QuickViewHost 握手参数无效"
    );
    Ok((port, token))
}

fn pick_best_refresh_mode(
    candidates: &[(u32, u32, u32, u32)],
    target_w: u32,
    target_h: u32,
    cur_bpp: u32,
    cur_hz: u32,
) -> Option<usize> {
    let cap_hz = cur_hz.max(60);
    candidates
        .iter()
        .enumerate()
        .filter(|(_, (w, h, bpp, _))| *w == target_w && *h == target_h && *bpp == cur_bpp)
        .max_by_key(|(_, (_, _, _, hz))| {
            let at_least_60 = *hz >= 60;
            let capped_hz = if *hz <= cap_hz { *hz } else { 0 };
            (at_least_60, capped_hz, *hz)
        })
        .map(|(idx, _)| idx)
}

#[cfg(feature = "tauri-workspace")]
mod display_guard {
    use super::pick_best_refresh_mode;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use std::sync::{Arc, Mutex, OnceLock};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint,
        CDS_TEST, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_BITSPERPEL, DM_DISPLAYFREQUENCY,
        DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTOPRIMARY,
    };

    struct ActiveDisplayOverride {
        device_name: [u16; 32],
        original_dm: DEVMODEW,
        ref_count: usize,
    }

    static ACTIVE_DISPLAY_OVERRIDE: OnceLock<Mutex<Option<ActiveDisplayOverride>>> =
        OnceLock::new();

    fn override_lock() -> &'static Mutex<Option<ActiveDisplayOverride>> {
        ACTIVE_DISPLAY_OVERRIDE.get_or_init(|| Mutex::new(None))
    }

    pub struct DisplayResolutionGuard {
        on_log: Arc<dyn Fn(String) + Send + Sync>,
    }

    impl DisplayResolutionGuard {
        pub fn acquire(
            req: Option<(u32, u32)>,
            on_log: Arc<dyn Fn(String) + Send + Sync>,
        ) -> (Option<Self>, Option<(u32, u32)>, bool) {
            unsafe {
                let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                if hmon.is_null() {
                    return (None, None, false);
                }
                let mut info: MONITORINFOEXW = std::mem::zeroed();
                info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut MONITORINFO) == 0 {
                    return (None, None, false);
                }
                let dev_ptr = info.szDevice.as_ptr();
                let mut cur: DEVMODEW = std::mem::zeroed();
                cur.dmSize = size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(dev_ptr, ENUM_CURRENT_SETTINGS, &mut cur) == 0 {
                    return (None, None, false);
                }
                let cur_dims = (cur.dmPelsWidth, cur.dmPelsHeight);

                let mut guard_state = override_lock().lock().unwrap();
                let Some((req_w, req_h)) = req else {
                    return (None, Some(cur_dims), false);
                };

                if cur_dims == (req_w, req_h) {
                    if let Some(active) = guard_state.as_mut() {
                        active.ref_count += 1;
                        return (Some(Self { on_log }), Some(cur_dims), false);
                    }
                    return (None, Some(cur_dims), false);
                }

                let cur_orient = cur.Anonymous1.Anonymous2.dmDisplayOrientation;
                let mut raw_modes: Vec<DEVMODEW> = Vec::new();
                let mut tuples: Vec<(u32, u32, u32, u32)> = Vec::new();
                let mut i: u32 = 0;
                loop {
                    let mut cand: DEVMODEW = std::mem::zeroed();
                    cand.dmSize = size_of::<DEVMODEW>() as u16;
                    if EnumDisplaySettingsW(dev_ptr, i, &mut cand) == 0 {
                        break;
                    }
                    i += 1;
                    if cand.Anonymous1.Anonymous2.dmDisplayOrientation != cur_orient {
                        continue;
                    }
                    tuples.push((
                        cand.dmPelsWidth,
                        cand.dmPelsHeight,
                        cand.dmBitsPerPel,
                        cand.dmDisplayFrequency,
                    ));
                    raw_modes.push(cand);
                }

                let Some(best_idx) = pick_best_refresh_mode(
                    &tuples,
                    req_w,
                    req_h,
                    cur.dmBitsPerPel,
                    cur.dmDisplayFrequency,
                ) else {
                    (on_log)(format!(
                        "当前显示器不支持 {}×{}，保持当前 {}×{}",
                        req_w, req_h, cur_dims.0, cur_dims.1
                    ));
                    return (None, Some(cur_dims), false);
                };

                let mut target_dm = raw_modes[best_idx];
                target_dm.dmSize = size_of::<DEVMODEW>() as u16;
                target_dm.dmDriverExtra = 0;
                target_dm.dmFields =
                    DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;

                if ChangeDisplaySettingsExW(dev_ptr, &target_dm, null_mut(), CDS_TEST, null_mut())
                    != DISP_CHANGE_SUCCESSFUL
                {
                    (on_log)(format!(
                        "无法切换到 {}×{}@{}Hz（模式校验未通过），保持 {}×{}",
                        req_w,
                        req_h,
                        target_dm.dmDisplayFrequency,
                        cur_dims.0,
                        cur_dims.1
                    ));
                    return (None, Some(cur_dims), false);
                }

                let apply_rc =
                    ChangeDisplaySettingsExW(dev_ptr, &target_dm, null_mut(), 0, null_mut());
                if apply_rc != DISP_CHANGE_SUCCESSFUL {
                    (on_log)(format!(
                        "切换分辨率到 {}×{} 失败 (code={})，保持 {}×{}",
                        req_w, req_h, apply_rc, cur_dims.0, cur_dims.1
                    ));
                    return (None, Some(cur_dims), false);
                }

                if let Some(active) = guard_state.as_mut() {
                    active.ref_count += 1;
                } else {
                    *guard_state = Some(ActiveDisplayOverride {
                        device_name: info.szDevice,
                        original_dm: cur,
                        ref_count: 1,
                    });
                }

                (on_log)(format!(
                    "已自动切换被控端分辨率 {}×{} → {}×{}@{}Hz（断开后自动恢复）",
                    cur_dims.0, cur_dims.1, req_w, req_h, target_dm.dmDisplayFrequency
                ));
                (Some(Self { on_log }), Some((req_w, req_h)), true)
            }
        }
    }

    impl Drop for DisplayResolutionGuard {
        fn drop(&mut self) {
            let entry = {
                let mut guard_state = override_lock().lock().unwrap();
                let Some(active) = guard_state.as_mut() else {
                    return;
                };
                active.ref_count = active.ref_count.saturating_sub(1);
                if active.ref_count > 0 {
                    return;
                }
                guard_state.take()
            };
            let Some(mut active) = entry else {
                return;
            };
            unsafe {
                let dev_ptr = active.device_name.as_ptr();
                active.original_dm.dmSize = size_of::<DEVMODEW>() as u16;
                active.original_dm.dmDriverExtra = 0;
                active.original_dm.dmFields =
                    DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
                let rc = ChangeDisplaySettingsExW(
                    dev_ptr,
                    &active.original_dm,
                    null_mut(),
                    0,
                    null_mut(),
                );
                if rc != DISP_CHANGE_SUCCESSFUL {
                    let _ = ChangeDisplaySettingsExW(dev_ptr, null_mut(), null_mut(), 0, null_mut());
                }
                (self.on_log)(format!(
                    "已恢复被控端原分辨率 {}×{}@{}Hz",
                    active.original_dm.dmPelsWidth,
                    active.original_dm.dmPelsHeight,
                    active.original_dm.dmDisplayFrequency
                ));
            }
        }
    }
}

#[cfg(not(feature = "tauri-workspace"))]
mod display_guard {
    use std::sync::Arc;

    pub struct DisplayResolutionGuard;

    impl DisplayResolutionGuard {
        pub fn acquire(
            _req: Option<(u32, u32)>,
            _on_log: Arc<dyn Fn(String) + Send + Sync>,
        ) -> (Option<Self>, Option<(u32, u32)>, bool) {
            (None, None, false)
        }
    }
}

use display_guard::DisplayResolutionGuard;

pub async fn handle_session(
    mut stream: FramedPeerStream,
    hostname: &str,
    client_label: String,
    requested_bitrate_kbps: i32,
    is_lan_direct: bool,
    requested_size: Option<(u32, u32)>,
    callbacks: &HostCallbacks,
    span: &Span,
    cancel: CancellationToken,
) -> Result<()> {
    let host_exe = executable(Component::QuickViewHost)?;
    if !host_exe.is_file() {
        send_login_error(&mut stream, "被控端缺少 QuickViewHost.exe 组件").await?;
        bail!("缺少 QuickViewHost.exe");
    }

    let (display_guard, active_dims, did_switch) =
        DisplayResolutionGuard::acquire(requested_size, callbacks.on_log.clone());
    let _display_guard = display_guard;
    if did_switch {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let disable_audio = (requested_bitrate_kbps & FLAG_DISABLE_AUDIO) != 0;
    let raw_kbps = requested_bitrate_kbps & 0x1FFF_FFFF;
    let effective_raw = if raw_kbps == 3389 || raw_kbps == 22 { 0 } else { raw_kbps };
    let high_res = active_dims.is_some_and(|(w, h)| w * h >= 2560 * 1440);
    let (bitrate, mode_desc) = if effective_raw > 0 {
        (effective_raw.clamp(1000, 40000), "指定")
    } else if is_lan_direct {
        (28000, "自动·直连")
    } else if high_res {
        (14000, "自动·中继")
    } else {
        (10000, "自动·中继")
    };

    let mut cmd = Command::new(&host_exe);
    cmd.args([
        "--parent-pid",
        &std::process::id().to_string(),
        "--bitrate",
        &bitrate.to_string(),
    ]);
    if disable_audio {
        cmd.arg("--no-audio");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(0x08000000);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("启动 QuickViewHost 失败: {}", host_exe.display()))?;
    let stdout = child.stdout.take().context("无法读取 QuickViewHost 输出")?;
    let mut line = String::new();
    let read_res = timeout(Duration::from_secs(12), BufReader::new(stdout).read_line(&mut line)).await;
    let Ok(Ok(n)) = read_res else {
        let _ = child.kill().await;
        send_login_error(&mut stream, "Windows QuickView 采集启动超时").await?;
        bail!("等待 QuickViewHost 就绪超时");
    };
    if n == 0 {
        let _ = child.kill().await;
        send_login_error(&mut stream, "Windows QuickView 采集进程提前退出").await?;
        bail!("QuickViewHost 提前退出");
    }
    let (local_port, token) = match parse_ready(&line) {
        Ok(pair) => pair,
        Err(e) => {
            let _ = child.kill().await;
            send_login_error(&mut stream, "Windows QuickView 采集初始化失败").await?;
            return Err(e);
        }
    };
    span.mark("win_capture_ready");

    let mut local_tcp = timeout(
        Duration::from_secs(5),
        TcpStream::connect(("127.0.0.1", local_port)),
    )
    .await
    .context("连接本机 QuickViewHost 超时")??;
    let _ = local_tcp.set_nodelay(true);
    local_tcp.write_all(token.as_bytes()).await?;

    send_peer_info(&mut stream, hostname).await?;
    let channel_desc = if is_lan_direct { "局域网直连" } else { "公网中继" };
    (callbacks.on_log)(format!(
        "已接入「{}」→ Windows QuickView ({} · {} {} Mbps)",
        client_label,
        channel_desc,
        mode_desc,
        bitrate / 1000
    ));

    struct SessionGuard {
        session_id: u64,
        cb: Arc<dyn Fn(u64, Option<HostSessionInfo>) + Send + Sync>,
    }
    impl Drop for SessionGuard {
        fn drop(&mut self) {
            (self.cb)(self.session_id, None);
        }
    }

    let sid = rand::random::<u64>();
    let started_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (callbacks.on_session_change)(
        sid,
        Some(HostSessionInfo {
            session_id: sid,
            client_name: client_label,
            port: bitrate,
            started_ts,
        }),
    );
    let _guard = SessionGuard {
        session_id: sid,
        cb: callbacks.on_session_change.clone(),
    };

    let res = bridge_encrypted_tcp(stream, local_tcp, cancel).await;
    let _ = child.kill().await;
    res
}

pub async fn run_lan_direct_server(
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: HostCallbacks,
) {
    let udp_res = UdpSocket::bind(("0.0.0.0", LAN_DIRECT_PORT)).await;
    let tcp_res = TcpListener::bind(("0.0.0.0", LAN_DIRECT_PORT)).await;
    let (Ok(udp), Ok(tcp)) = (udp_res, tcp_res) else {
        (callbacks.on_log)(format!(
            "局域网直连端口 {} 不可用，仅使用中继/P2P 通道",
            LAN_DIRECT_PORT
        ));
        return;
    };

    let udp_shared = shared.clone();
    let udp_cancel = cancel.child_token();
    tokio::spawn(async move {
        let mut buf = [0u8; 256];
        loop {
            let recv = tokio::select! {
                _ = udp_cancel.cancelled() => break,
                r = udp.recv_from(&mut buf) => r,
            };
            let Ok((n, src)) = recv else { continue };
            let Ok(text) = std::str::from_utf8(&buf[..n]) else { continue };
            let mut parts = text.split_whitespace();
            if parts.next() == Some("QD_FIND") {
                let target = parts.next().unwrap_or("");
                let host_id = udp_shared.lock().unwrap().host_id.clone();
                if target == host_id {
                    let reply = format!("QD_HERE {host_id} {LAN_DIRECT_PORT}");
                    let _ = udp.send_to(reply.as_bytes(), src).await;
                }
            }
        }
    });

    loop {
        let accepted = tokio::select! {
            _ = cancel.cancelled() => break,
            r = tcp.accept() => r,
        };
        let Ok((stream, _peer_addr)) = accepted else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let shared_c = shared.clone();
        let cancel_c = cancel.child_token();
        let cb_c = callbacks.clone();
        tokio::spawn(async move {
            let span = Span::new("lan_direct");
            if let Err(e) = handle_peer_tcp_direct(&span, stream, shared_c, cancel_c, &cb_c).await {
                span.error("lan_session_error", &e);
                (cb_c.on_log)(format!("局域网直连会话结束: {e}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::pick_best_refresh_mode;

    #[test]
    fn pick_best_refresh_mode_prefers_60plus_up_to_current_hz() {
        let modes = [
            (1920, 1080, 32, 144),
            (2560, 1440, 16, 60),
            (2560, 1440, 32, 30),
            (2560, 1440, 32, 60),
            (2560, 1440, 32, 120),
            (2560, 1440, 32, 144),
        ];
        assert_eq!(pick_best_refresh_mode(&modes, 2560, 1440, 32, 144), Some(5));
        assert_eq!(pick_best_refresh_mode(&modes, 2560, 1440, 32, 60), Some(3));
        assert_eq!(pick_best_refresh_mode(&modes, 3840, 2160, 32, 144), None);
    }

    #[cfg(feature = "tauri-workspace")]
    #[test]
    #[ignore]
    fn live_display_switch_2k_and_restore() {
        use super::DisplayResolutionGuard;
        use std::mem::size_of;
        use std::sync::Arc;
        use windows_sys::Win32::Graphics::Gdi::{
            EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
        };

        fn current_mode() -> (u32, u32, u32) {
            unsafe {
                let mut dm: DEVMODEW = std::mem::zeroed();
                dm.dmSize = size_of::<DEVMODEW>() as u16;
                assert_ne!(
                    EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm),
                    0
                );
                (dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency)
            }
        }

        let before = current_mode();
        let (guard, dims, switched) = DisplayResolutionGuard::acquire(
            Some((2560, 1440)),
            Arc::new(|msg| eprintln!("[display_guard] {msg}")),
        );
        assert_eq!(dims, Some((2560, 1440)));
        if before.0 != 2560 || before.1 != 1440 {
            assert!(switched);
            assert!(guard.is_some());
        }
        let during = current_mode();
        assert_eq!((during.0, during.1), (2560, 1440));
        drop(guard);
        let after = current_mode();
        assert_eq!(after, before);
    }
}
