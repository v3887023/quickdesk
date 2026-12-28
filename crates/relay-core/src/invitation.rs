//! One-use bootstrap over a dedicated, port-restricted QuickDesk peer.
use crate::{key, provision, run_host, ControllerProfile, LabHost, RelaySession, ServerConfig};
use anyhow::{ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use crypto_secretbox::{
    aead::{Aead, KeyInit},
    Nonce, XSalsa20Poly1305,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream as AsyncStream},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const TTL: Duration = Duration::from_secs(2 * 60 * 60);
const IO_WAIT: Duration = Duration::from_secs(20);
const MAX_PROFILE: usize = 16_384;
const REQUEST: &[u8] = b"QuickDesk invite claim v1";
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;

#[derive(Serialize, Deserialize)]
struct Invitation {
    version: u8,
    relay: ControllerProfile,
    port: u16,
    key: String,
    expires: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Issuer {
    host: LabHost,
    port: u16,
    key: String,
    expires: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn cipher(secret: &str) -> Result<XSalsa20Poly1305> {
    let raw = Zeroizing::new(key(secret)?);
    XSalsa20Poly1305::new_from_slice(raw.as_ref()).map_err(|_| anyhow::anyhow!("无效邀请"))
}

pub fn issue(server: ServerConfig, port: u16) -> Result<(Issuer, String)> {
    ensure!(port >= 1024 && port != 3389, "Invalid invitation port");
    let (host, relay) = provision(server)?;
    let secret = STANDARD.encode(rand::random::<[u8; 32]>());
    let expires = now() + TTL.as_secs();
    let invitation = Invitation {
        version: 1,
        relay,
        port,
        key: secret.clone(),
        expires,
    };
    let token = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&invitation)?);
    Ok((
        Issuer {
            host,
            port,
            key: secret,
            expires,
        },
        token,
    ))
}

pub fn claim(token: &str) -> Result<String> {
    ensure!((80..=4096).contains(&token.len()), "邀请链接不完整");
    let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(token).context("邀请链接格式错误")?);
    let invitation: Invitation = serde_json::from_slice(&bytes).context("无法读取邀请链接")?;
    ensure!(
        invitation.version == 1 && invitation.port >= 1024 && invitation.port != 3389,
        "邀请版本无效"
    );
    ensure!(now() < invitation.expires, "邀请已过期");
    let secret = cipher(&invitation.key)?;
    let tunnel = RelaySession::open_port(invitation.relay, invitation.port, |_| {})?;
    let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port)).context("连接邀请中继失败")?;
    stream.set_read_timeout(Some(IO_WAIT))?;
    stream.set_write_timeout(Some(IO_WAIT))?;
    let challenge = rand::random::<[u8; NONCE_BYTES]>();
    let proof = secret
        .encrypt(&Nonce::from(challenge), REQUEST)
        .map_err(|_| anyhow::anyhow!("邀请签发验证失败"))?;
    stream.write_all(&[challenge.as_slice(), &proof].concat())?;
    let mut header = [0; NONCE_BYTES + 4];
    stream
        .read_exact(&mut header)
        .context("邀请已领取，或测试机离线")?;
    let response_nonce: [u8; NONCE_BYTES] = header[..NONCE_BYTES].try_into()?;
    ensure!(response_nonce != challenge, "邀请响应无效");
    let size = u32::from_be_bytes(header[NONCE_BYTES..].try_into()?) as usize;
    ensure!(
        (TAG_BYTES..=MAX_PROFILE + TAG_BYTES).contains(&size),
        "邀请响应大小无效"
    );
    let mut response = vec![0; size];
    stream.read_exact(&mut response).context("邀请传输中断")?;
    let profile = secret
        .decrypt(&Nonce::from(response_nonce), response.as_ref())
        .map_err(|_| anyhow::anyhow!("邀请响应校验失败"))?;
    String::from_utf8(profile).context("配置编码无效")
}

pub fn serve(issuer: Issuer, profile_file: &Path) -> Result<()> {
    let lifetime = issuer.expires.saturating_sub(now()).min(TTL.as_secs());
    ensure!(lifetime != 0, "Invitation expired");
    let secret = cipher(&issuer.key)?;
    let profile = Zeroizing::new(fs::read(profile_file)?);
    ensure!(
        !profile.is_empty() && profile.len() <= MAX_PROFILE,
        "Invalid profile size"
    );
    tokio::runtime::Runtime::new()?.block_on(async move {
        let listener = TcpListener::bind(("127.0.0.1", issuer.port)).await?;
        let cancel = CancellationToken::new();
        let registry = run_host(issuer.host, issuer.port, cancel.clone());
        let claim = timeout(Duration::from_secs(lifetime), async {
            loop {
                let (mut stream, _) = listener.accept().await?;
                if let Ok(Ok(challenge)) =
                    timeout(Duration::from_secs(4), verify(&mut stream, &secret)).await
                {
                    // Delete the only durable copy before returning credentials. A restarted issuer cannot reissue it.
                    fs::remove_file(profile_file).context("Retiring the one-use invitation")?;
                    timeout(
                        Duration::from_secs(4),
                        send(&mut stream, &secret, challenge, &profile),
                    )
                    .await??;
                    // A completed shutdown lets the forwarder drain the response before registration is stopped.
                    return Ok::<_, anyhow::Error>(());
                }
            }
        });
        let result = tokio::select! {
            result = claim => result.context("Invitation expired")?,
            result = registry => result.and_then(|()| anyhow::bail!("Invitation relay stopped")),
        };
        cancel.cancel();
        result
    })
}

async fn verify(stream: &mut AsyncStream, cipher: &XSalsa20Poly1305) -> Result<[u8; NONCE_BYTES]> {
    let mut request = [0; NONCE_BYTES + REQUEST.len() + TAG_BYTES];
    stream.read_exact(&mut request).await?;
    let nonce: [u8; NONCE_BYTES] = request[..NONCE_BYTES].try_into()?;
    let proof = cipher
        .decrypt(&Nonce::from(nonce), &request[NONCE_BYTES..])
        .map_err(|_| anyhow::anyhow!("Invitation proof invalid"))?;
    ensure!(proof == REQUEST, "Unexpected invitation proof");
    Ok(nonce)
}

async fn send(
    stream: &mut AsyncStream,
    cipher: &XSalsa20Poly1305,
    challenge: [u8; NONCE_BYTES],
    profile: &[u8],
) -> Result<()> {
    let nonce = rand::random::<[u8; NONCE_BYTES]>();
    ensure!(nonce != challenge, "Unexpected nonce collision");
    let data = cipher
        .encrypt(&Nonce::from(nonce), profile)
        .map_err(|_| anyhow::anyhow!("Invitation response failed"))?;
    stream.write_all(&nonce).await?;
    stream.write_all(&(data.len() as u32).to_be_bytes()).await?;
    stream.write_all(&data).await?;
    stream.shutdown().await?;
    // Wait for the receiver to close its end so the relay has read the full response.
    let mut end = [0];
    let _ = timeout(Duration::from_secs(2), stream.read(&mut end)).await;
    Ok(())
}
