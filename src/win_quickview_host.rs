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
    let host_exe = executable(Component::QuickViewHost)?;
    if !host_exe.is_file() {
        send_login_error(&mut stream, "被控端缺少 QuickViewHost.exe 组件").await?;
        bail!("缺少 QuickViewHost.exe");
    }

    let disable_audio = (requested_bitrate_kbps & FLAG_DISABLE_AUDIO) != 0;
    let raw_kbps = requested_bitrate_kbps & 0x1FFF_FFFF;
    let effective_raw = if raw_kbps == 3389 || raw_kbps == 22 { 0 } else { raw_kbps };
    let (bitrate, mode_desc) = if effective_raw > 0 {
        (effective_raw.clamp(1000, 40000), "指定")
    } else if is_lan_direct {
        (28000, "自动·直连")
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
