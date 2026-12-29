use crate::diagnostics::Span;
use crate::protocol::host::{
    handle_peer_tcp_direct, send_login_error, send_peer_info, HostCallbacks, HostRuntimeState,
    HostSessionInfo,
};
use crate::protocol::tunnel::{bridge_encrypted_tcp, FramedPeerStream, LAN_DIRECT_PORT};
use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const FLAG_DISABLE_AUDIO: i32 = 1 << 29;
static DEFAULT_BITRATE_KBPS: AtomicI32 = AtomicI32::new(0);

pub fn set_default_bitrate_kbps(kbps: i32) {
    let val = if kbps <= 0 {
        0
    } else {
        kbps.clamp(1000, 40000)
    };
    DEFAULT_BITRATE_KBPS.store(val, Ordering::Relaxed);
}

pub fn default_bitrate_kbps() -> i32 {
    DEFAULT_BITRATE_KBPS.load(Ordering::Relaxed)
}

fn locate_quickview_host_executable() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("无法获取当前程序路径")?;
    let parent = exe.parent().context("无效的程序路径")?;
    let sibling = parent.join("quickdesk-linux-host");
    if sibling.is_file() {
        return Ok(sibling);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let fallback = PathBuf::from(home)
            .join(".local/lib/quickdesk/quickdesk-linux-host");
        if fallback.is_file() {
            return Ok(fallback);
        }
    }
    bail!("未找到 quickdesk-linux-host（请确认已编译到同目录或 ~/.local/lib/quickdesk/）")
}

fn detect_x11_env() -> Option<(String, Option<String>)> {
    let env_disp = std::env::var("DISPLAY").ok().filter(|s| !s.trim().is_empty());
    let env_xauth = std::env::var("XAUTHORITY")
        .ok()
        .filter(|s| !s.trim().is_empty());
    if let Some(d) = env_disp {
        return Some((d, env_xauth));
    }

    let my_uid = std::fs::metadata("/proc/self")
        .ok()
        .map(|m| {
            use std::os::unix::fs::MetadataExt;
            m.uid()
        })?;

    let entries = std::fs::read_dir("/proc").ok()?;
    let mut best: Option<(u8, String, Option<String>)> = None;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let proc_dir = entry.path();
        let Ok(meta) = std::fs::metadata(&proc_dir) else {
            continue;
        };
        {
            use std::os::unix::fs::MetadataExt;
            if meta.uid() != my_uid {
                continue;
            }
        }
        let Ok(comm) = std::fs::read_to_string(proc_dir.join("comm")) else {
            continue;
        };
        let comm = comm.trim();
        let rank = match comm {
            "gnome-shell" => 1,
            "Xorg" | "Xorg.bin" => 2,
            "xfce4-session" | "kwin_x11" | "mate-session" | "cinnamon" => 3,
            _ => continue,
        };
        let Ok(raw_env) = std::fs::read(proc_dir.join("environ")) else {
            continue;
        };
        let mut disp = None;
        let mut xauth = None;
        for part in raw_env.split(|&b| b == 0) {
            if let Ok(s) = std::str::from_utf8(part) {
                if let Some(v) = s.strip_prefix("DISPLAY=") {
                    if !v.is_empty() {
                        disp = Some(v.to_string());
                    }
                } else if let Some(v) = s.strip_prefix("XAUTHORITY=") {
                    if !v.is_empty() {
                        xauth = Some(v.to_string());
                    }
                }
            }
        }
        if let Some(d) = disp {
            if best.as_ref().map_or(true, |(r, _, _)| rank < *r) {
                best = Some((rank, d, xauth));
            }
        }
    }

    best.map(|(_, d, x)| (d, x))
}

struct ChildGuard {
    child: Option<Child>,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || {
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

pub async fn handle_session(
    mut stream: FramedPeerStream,
    hostname: &str,
    client_label: String,
    requested_bitrate_kbps: i32,
    is_lan_direct: bool,
    callbacks: &HostCallbacks,
    span: &Span,
    cancel: CancellationToken,
) -> Result<()> {
    let host_bin = locate_quickview_host_executable()?;
    let _ = requested_bitrate_kbps & FLAG_DISABLE_AUDIO;
    let raw_kbps = requested_bitrate_kbps & 0x1FFF_FFFF;
    let effective_raw = if raw_kbps == 3389 || raw_kbps == 22 {
        0
    } else {
        raw_kbps
    };
    let configured = default_bitrate_kbps();
    let (bitrate, mode_desc) = if effective_raw > 0 {
        (effective_raw.clamp(1000, 40000), "指定")
    } else if configured > 0 {
        (configured.clamp(1000, 40000), "手动")
    } else if is_lan_direct {
        (28000, "自动·直连")
    } else {
        (10000, "自动·中继")
    };

    let mut cmd = Command::new(&host_bin);
    cmd.arg("--bitrate")
        .arg(bitrate.to_string())
        .arg("--parent-pid")
        .arg(std::process::id().to_string());

    if let Some((disp, xauth)) = detect_x11_env() {
        cmd.arg("--display").arg(&disp);
        if let Some(xa) = xauth {
            cmd.arg("--xauthority").arg(&xa);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let log_dir = PathBuf::from(home).join(".config/quickdesk/logs");
        let _ = std::fs::create_dir_all(&log_dir);
        cmd.arg("--log-file")
            .arg(log_dir.join("quickview-linux-host.log"));
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("启动 Linux 采集进程失败: {}", host_bin.display()))?;
    let stdout = child.stdout.take().context("无法读取 Linux 采集进程输出")?;
    let _guard_child = ChildGuard { child: Some(child) };

    let ready_res = tokio::task::spawn_blocking(move || -> Result<(u16, String)> {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                bail!("Linux 采集进程提前退出");
            }
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("QUICKVIEW_HOST_READY ") {
                let mut parts = rest.split_whitespace();
                let port = parts
                    .next()
                    .and_then(|s| s.parse::<u16>().ok())
                    .context("Linux 采集端口无效")?;
                let token = parts.next().context("Linux 采集令牌缺失")?.to_string();
                return Ok((port, token));
            }
        }
    });

    let (local_port, token) = match timeout(Duration::from_secs(10), ready_res).await {
        Ok(Ok(Ok(pair))) => pair,
        Ok(Ok(Err(e))) => {
            send_login_error(&mut stream, &format!("Linux 画面采集启动失败: {e}")).await?;
            return Err(e);
        }
        Ok(Err(e)) => {
            send_login_error(&mut stream, "Linux 画面采集任务异常").await?;
            bail!("Linux 画面采集任务异常: {e}");
        }
        Err(_) => {
            send_login_error(&mut stream, "等待 Linux 画面采集就绪超时").await?;
            bail!("等待 Linux 画面采集就绪超时");
        }
    };
    span.mark("linux_capture_ready");

    let mut local_tcp = timeout(
        Duration::from_secs(5),
        TcpStream::connect(("127.0.0.1", local_port)),
    )
    .await
    .context("连接 Linux 本机视频流超时")??;
    let _ = local_tcp.set_nodelay(true);
    local_tcp.write_all(token.as_bytes()).await?;

    send_peer_info(&mut stream, hostname).await?;
    let channel_desc = if is_lan_direct {
        "局域网直连"
    } else {
        "公网中继"
    };
    (callbacks.on_log)(format!(
        "已接入「{}」→ Linux 桌面 ({} · {} {} Mbps)",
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
    let _session_guard = SessionGuard {
        session_id: sid,
        cb: callbacks.on_session_change.clone(),
    };

    bridge_encrypted_tcp(stream, local_tcp, cancel).await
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
            let Ok(text) = std::str::from_utf8(&buf[..n]) else {
                continue;
            };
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
