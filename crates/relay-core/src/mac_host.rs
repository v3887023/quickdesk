use crate::diagnostics::Span;
use crate::protocol::host::{
    handle_peer_tcp_direct, send_login_error, send_peer_info, HostCallbacks, HostRuntimeState,
    HostSessionInfo,
};
use crate::protocol::tunnel::{bridge_encrypted_tcp, FramedPeerStream, LAN_DIRECT_PORT};
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::process::{Child, Command, Stdio};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

const FLAG_SHOWS_CURSOR: i32 = 1 << 30;
const FLAG_DISABLE_AUDIO: i32 = 1 << 29;
// 0 = Auto (LAN direct 28 Mbps / Relay 7 Mbps); >0 = explicit user override in kbps.
static DEFAULT_BITRATE_KBPS: AtomicI32 = AtomicI32::new(0);

pub fn set_default_bitrate_kbps(kbps: i32) {
    let val = if kbps <= 0 { 0 } else { kbps.clamp(1000, 40000) };
    DEFAULT_BITRATE_KBPS.store(val, Ordering::Relaxed);
}

pub fn default_bitrate_kbps() -> i32 {
    DEFAULT_BITRATE_KBPS.load(Ordering::Relaxed)
}

fn locate_quickdesk_executable() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("无法获取当前程序路径")?;
    let parent = exe.parent().context("无效的 helper 路径")?;
    let candidate = parent
        .parent()
        .map(|contents| contents.join("MacOS").join("QuickDesk"))
        .filter(|p| p.is_file());
    if let Some(p) = candidate {
        return Ok(p);
    }
    let sibling = parent.join("QuickDesk");
    if sibling.is_file() {
        return Ok(sibling);
    }
    bail!("未找到同包内的 QuickDesk 主程序")
}

fn create_private_session_dir() -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    for _ in 0..8 {
        let suffix: u32 = rand::random();
        let dir = PathBuf::from(format!("/tmp/quickview.{suffix:08x}"));
        if !dir.exists() {
            std::fs::create_dir(&dir)?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            std::fs::write(dir.join("pulse"), b"")?;
            return Ok(dir);
        }
    }
    bail!("无法创建临时共享目录")
}

fn read_ready_file(dir: &Path) -> Option<(u16, String)> {
    let content = std::fs::read_to_string(dir.join("ready")).ok()?;
    let mut parts = content.split_whitespace();
    let port = parts.next()?.parse::<u16>().ok()?;
    let token = parts.next()?.to_string();
    if port != 0 && token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some((port, token))
    } else {
        None
    }
}

struct DirCleanup {
    dir: PathBuf,
    child: Option<Child>,
}

impl Drop for DirCleanup {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("stop"), b"");
        if let Some(mut child) = self.child.take() {
            let dir = self.dir.clone();
            std::thread::spawn(move || {
                for _ in 0..15 {
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_dir_all(&dir);
            });
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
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
    let quickdesk_bin = locate_quickdesk_executable()?;
    let dir = create_private_session_dir()?;
    let dir_str = dir
        .to_str()
        .ok_or_else(|| anyhow!("临时共享目录路径包含非 UTF-8 字符"))?
        .to_string();

    let shows_cursor = (requested_bitrate_kbps & FLAG_SHOWS_CURSOR) != 0;
    let disable_audio = (requested_bitrate_kbps & FLAG_DISABLE_AUDIO) != 0;
    let raw_kbps = requested_bitrate_kbps & 0x1FFF_FFFF;
    let effective_raw = if raw_kbps == 3389 || raw_kbps == 22 { 0 } else { raw_kbps };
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

    let mut args = vec![
        "--host".to_string(),
        dir_str,
        "desktop".to_string(),
        "retina".to_string(),
        format!("bitrate={bitrate}"),
    ];
    if shows_cursor {
        args.push("shows-cursor".to_string());
    } else {
        args.push("cursor-stream".to_string());
        if !disable_audio {
            args.push("audio".to_string());
        }
    }

    let child = Command::new(&quickdesk_bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动 Mac 采集进程失败: {}", quickdesk_bin.display()))?;

    let mut cleanup = DirCleanup {
        dir: dir.clone(),
        child: Some(child),
    };

    let mut ready_pair = None;
    for _ in 0..120 {
        if let Some(pair) = read_ready_file(&dir) {
            ready_pair = Some(pair);
            break;
        }
        if let Ok(log) = std::fs::read_to_string(dir.join("host.log")) {
            if log.contains("screen=0") || log.contains("accessibility=0") {
                send_login_error(&mut stream, "请在被控 Mac 上授予 QuickDesk 录屏与辅助功能权限").await?;
                bail!("被控 Mac 缺少录屏或辅助功能权限");
            }
            if log.lines().any(|l| l.trim() == "disabled") {
                send_login_error(&mut stream, "被控 Mac 未开启远程控制开关").await?;
                bail!("被控 Mac 未开启远程控制");
            }
        }
        if let Some(c) = cleanup.child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                send_login_error(&mut stream, &format!("Mac 采集进程提前退出 ({status})")).await?;
                bail!("Mac 采集进程提前退出: {status}");
            }
        }
        sleep(Duration::from_millis(100)).await;
    }

    let Some((local_port, token)) = ready_pair else {
        send_login_error(&mut stream, "等待 Mac 画面采集就绪超时").await?;
        bail!("等待 Mac 画面采集就绪超时");
    };
    span.mark("mac_capture_ready");

    let mut local_tcp = timeout(
        Duration::from_secs(5),
        TcpStream::connect(("127.0.0.1", local_port)),
    )
    .await
    .context("连接 Mac 本机视频流超时")??;
    let _ = local_tcp.set_nodelay(true);
    local_tcp.write_all(token.as_bytes()).await?;

    send_peer_info(&mut stream, hostname).await?;
    let channel_desc = if is_lan_direct { "局域网直连" } else { "公网中继" };
    (callbacks.on_log)(format!(
        "已接入「{}」→ Mac 桌面 ({} · {} {} Mbps)",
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

    let pulse_path = dir.join("pulse");
    let pulse_cancel = cancel.child_token();
    let pulse_token = pulse_cancel.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = pulse_token.cancelled() => break,
                _ = tick.tick() => {
                    let _ = std::fs::write(&pulse_path, b"alive");
                }
            }
        }
    });

    let res = bridge_encrypted_tcp(stream, local_tcp, cancel).await;
    pulse_cancel.cancel();
    drop(cleanup);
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
