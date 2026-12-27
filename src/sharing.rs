//! Request access to the current interactive desktop. Only the local Windows
//! sharing component chooses the target socket. The peer never supplies a port.
use crate::{
    config::{decode_key_32, unix_now_secs, AppConfig, DeviceConfig},
    desktop_components::{executable, Component},
    diagnostics::Span,
    launcher::{ConnPhase, Notify},
    protocol::{
        host::{HostCallbacks, HostSessionInfo},
        tunnel::{login_shared_desktop, FramedPeerStream, PeerAuth},
    },
};
use anyhow::{bail, ensure, Context, Result};
use std::{net::SocketAddrV4, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, ChildStdout, Command},
    sync::Semaphore,
    time::timeout,
};

mod background;
pub(crate) mod takeover;

trait Transport: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Transport for T {}

struct Offer {
    child: Option<Child>,
    transport: Box<dyn Transport>,
    ticket: String,
}

static DESKTOP: Semaphore = Semaphore::const_new(1);

#[derive(prost::Message, Clone, PartialEq)]
struct Invitation {
    #[prost(string, tag = "1")]
    ticket: String,
    #[prost(string, tag = "2")]
    error: String,
    #[prost(string, tag = "3")]
    nonce: String,
}

async fn start(role: &str, input: &str) -> Result<(Child, BufReader<ChildStdout>)> {
    let mut child = Command::new(executable(Component::Share)?)
        .arg(role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("无法启动 Windows 桌面共享组件")?;
    let line = format!("{}\n{}\n", std::process::id(), input);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(line.as_bytes())
        .await?;
    let stdout = BufReader::new(child.stdout.take().unwrap());
    Ok((child, stdout))
}

fn ticket_parts(line: &str) -> Result<(&str, &str)> {
    let (password, xml) = line.split_once(' ').context("无效的共享邀请")?;
    ensure!(
        password.len() == 32
            && password.bytes().all(|b| b.is_ascii_hexdigit())
            && !xml.is_empty()
            && xml.len() <= 49152
            && xml
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')),
        "无效的共享邀请"
    );
    Ok((password, xml))
}

fn check_response(line: &str) -> Result<()> {
    match line.trim() {
        "INACTIVE" => bail!("没有活动的远程桌面，请先登录"),
        "DENIED" => bail!("对方拒绝或未及时确认"),
        "NOIP" => bail!("当前桌面没有可用的 IPv4 地址"),
        _ => (),
    }
    Ok(())
}

fn sharing_theme(theme: &str) -> &'static str {
    match theme {
        "dark" => "dark",
        "light" => "light",
        _ => "system",
    }
}

async fn offer(label: &str) -> Result<Offer> {
    let label: String = label.chars().filter(|c| !c.is_control()).take(24).collect();
    let theme = std::fs::read(crate::config::config_file_path())
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
        .map_or("system", |config| {
            sharing_theme(config["theme"].as_str().unwrap_or_default())
        });
    let request = format!("{label}\n{theme}");
    if background::in_service_session()? {
        return background::offer(&request).await;
    }
    let (child, mut output) = start("host", &request).await?;
    let mut line = String::new();
    output.read_line(&mut line).await?;
    check_response(&line)?;
    let (address, ticket) = line
        .trim()
        .split_once(' ')
        .context("Windows 未能创建共享邀请")?;
    ticket_parts(ticket)?;
    let address: SocketAddrV4 = address.parse()?;
    ensure!(
        !address.ip().is_unspecified() && address.port() != 0,
        "共享地址无效"
    );
    // Bind locally first. A malformed/non-local address must never be dialled.
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind(SocketAddrV4::new(*address.ip(), 0).into())?;
    let tcp = socket
        .connect(address.into())
        .await
        .context("无法连接 Windows 共享桌面")?;
    Ok(Offer {
        child: Some(child),
        transport: Box::new(tcp),
        ticket: ticket.to_owned(),
    })
}

struct Presence<'a>(&'a HostCallbacks, u64);
impl Drop for Presence<'_> {
    fn drop(&mut self) {
        (self.0.on_session_change)(self.1, None);
    }
}

pub async fn host(
    mut stream: FramedPeerStream,
    label: String,
    callbacks: &HostCallbacks,
    span: &Span,
    client: &[u8],
) -> Result<()> {
    let prepare = async {
        let permit = DESKTOP
            .try_acquire()
            .context("已有共享会话或请求正在等待确认")?;
        let offered = timeout(Duration::from_secs(40), offer(&label))
            .await
            .context("对方未及时确认")??;
        Ok::<_, anyhow::Error>((permit, offered))
    };
    let result = tokio::select! {
        _ = stream.recv_proto::<Invitation>(Duration::from_secs(44)) => return Ok(()),
        result = prepare => result
    };
    let (
        _permit,
        Offer {
            mut child,
            transport: mut tcp,
            ticket,
        },
    ) = match result {
        Ok(v) => v,
        Err(e) => {
            return stream
                .send_proto(&Invitation {
                    ticket: String::new(),
                    error: e.to_string(),
                    nonce: String::new(),
                })
                .await
        }
    };
    let watch = takeover::Watch::begin(client);
    stream
        .send_proto(&Invitation {
            nonce: watch.as_ref().map(|w| w.nonce.clone()).unwrap_or_default(),
            ticket,
            error: String::new(),
        })
        .await?;
    span.mark("share_accepted");
    let guard = Presence(callbacks, rand::random());
    (callbacks.on_session_change)(
        guard.1,
        Some(HostSessionInfo {
            session_id: guard.1,
            client_name: label,
            port: 0,
            started_ts: unix_now_secs(),
        }),
    );
    stream.set_raw();
    let (mut raw, rest) = stream.into_raw_parts();
    tcp.write_all(&rest).await?;
    // The sharing stream cannot be used after either peer leaves. Waiting for
    // both directions to reach EOF can leave the consent slot held by an idle pipe.
    let relay = async {
        let (mut desktop_read, mut desktop_write) = tokio::io::split(&mut tcp);
        let (mut peer_read, mut peer_write) = raw.split();
        tokio::select! {
            result = tokio::io::copy(&mut desktop_read, &mut peer_write) => result,
            result = tokio::io::copy(&mut peer_read, &mut desktop_write) => result,
        }
    };
    tokio::select! {
        result = relay => {
            // The native sharing control can reset the socket when its window closes.
            if let Err(e) = result { span.io("share_transport_closed", &e); }
        },
        result = async {
            match child.as_mut() {
                Some(child) => child.wait().await,
                None => std::future::pending().await,
            }
        } => { result?; },
    }
    span.mark("share_closed");
    drop(raw);
    drop(tcp);
    drop(child);
    drop(guard);
    if let Some(watch) = watch {
        watch.finish(span).await;
    }
    Ok(())
}

pub async fn join(
    cfg: &AppConfig,
    d: &DeviceConfig,
    notify: &Notify,
    span: &Span,
) -> Result<String> {
    let auth = PeerAuth::TrustedKey {
        client_sk: decode_key_32(&cfg.client_sk_b64)?,
        client_name: cfg.client_name.clone(),
        expected_peer_pk: Some(decode_key_32(&d.peer_pk_b64)?),
    };
    let (mut stream, route) =
        login_shared_desktop(span, &cfg.server, &cfg.my_id, d.peer_id.trim(), &auth).await?;
    notify(
        d.id.clone(),
        "等待对方同意".into(),
        ConnPhase::Connecting,
        None,
    );
    let invitation = stream
        .recv_proto::<Invitation>(Duration::from_secs(45))
        .await?
        .context("被控端已取消共享")?;
    ensure!(invitation.error.is_empty(), "{}", invitation.error);
    span.mark("share_invited");
    ticket_parts(&invitation.ticket)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let device: String = d.name.chars().filter(|c| !c.is_control()).take(80).collect();
    let input = format!(
        "{} {}\n{}\n{}",
        listener.local_addr()?.port(),
        invitation.ticket,
        sharing_theme(&cfg.theme),
        device,
    );
    let (mut child, mut output) = start("view", &input).await?;
    let (mut local, _) = tokio::select! {
        result = timeout(Duration::from_secs(15),listener.accept())=>result.context("等待桌面共享窗口超时")??,
        _ = child.wait()=>bail!("无法打开 Windows 桌面共享窗口"),
    };
    drop(listener);
    stream.set_raw();
    let (mut raw, rest) = stream.into_raw_parts();
    local.set_nodelay(true)?;
    local.write_all(&rest).await?;
    let transfer = tokio::io::copy_bidirectional(&mut local, &mut raw);
    tokio::pin!(transfer);
    let mut status = String::new();
    tokio::select! {
        _ = &mut transfer => bail!("共享连接已关闭"),
        result = timeout(Duration::from_secs(25),output.read_line(&mut status))=>{result.context("共享桌面连接超时")??;},
    }
    ensure!(status.trim() == "READY", "Windows 无法显示共享桌面");
    span.mark("share_ready");
    notify(
        d.id.clone(),
        "已加入现有会话".into(),
        ConnPhase::Connected,
        Some(format!("{route} · 同屏")),
    );
    let mut end = String::new();
    let closed_by_user = tokio::select! {
        biased;
        result = output.read_line(&mut end) => result.is_ok() && end.trim() == "USER_CLOSED",
        _ = &mut transfer => false,
    };
    if closed_by_user {
        // Give the native viewer a chance to flush its disconnect message.
        let _ = timeout(Duration::from_millis(500), &mut transfer).await;
        Ok(String::new())
    } else {
        Ok(invitation.nonce)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tickets_are_single_line_and_bounded() {
        let key = "a".repeat(32);
        assert!(ticket_parts(&format!("{key} YWJj")).is_ok());
        for bad in ["", "a b", "YWJj\n", "aaa\rdef", &"a".repeat(49153)] {
            assert!(ticket_parts(&format!("{key} {bad}")).is_err());
        }
    }
}
