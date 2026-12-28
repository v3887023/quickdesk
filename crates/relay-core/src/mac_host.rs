use crate::diagnostics::Span;
use crate::protocol::host::{send_login_error, send_peer_info, HostCallbacks, HostSessionInfo};
use crate::protocol::tunnel::{bridge_encrypted_tcp, FramedPeerStream};
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::process::{Child, Command, Stdio};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

static DEFAULT_BITRATE_KBPS: AtomicI32 = AtomicI32::new(18000);

pub fn set_default_bitrate_kbps(kbps: i32) {
    DEFAULT_BITRATE_KBPS.store(kbps.clamp(1000, 40000), Ordering::Relaxed);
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

    let bitrate = if requested_bitrate_kbps > 0 {
        requested_bitrate_kbps.clamp(1000, 40000)
    } else {
        default_bitrate_kbps()
    };

    let child = Command::new(&quickdesk_bin)
        .args([
            "--host",
            &dir_str,
            "desktop",
            "shows-cursor",
            &format!("bitrate={bitrate}"),
        ])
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
    (callbacks.on_log)(format!(
        "已接入「{}」→ Mac 桌面 ({} Mbps)",
        client_label,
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
