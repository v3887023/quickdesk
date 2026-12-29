use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use prost::Message as ProstMessage;
use std::{
    collections::HashMap,
    future::Future,
    net::{IpAddr, SocketAddr},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::{sleep, timeout};
use tokio_util::codec::{Framed, FramedRead, FramedWrite};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::config::ServerConfig;
use crate::protocol::addr::AddrMangle;
use crate::protocol::codec::BytesCodec;
use crate::protocol::crypto::{
    create_symmetric_key_msg, ed25519_pubkey_from_secret, hash_password, kx_version_for,
    sign_ed25519_detached, verify_ed25519_signed, Encrypt, KxTranscript,
};
use crate::protocol::host::{MAC_HOST, PAIR_SPECIAL_HOST, SHARE_HOST};
use crate::protocol::proto::*;

pub const RENDEZVOUS_PORT: u16 = 21116;
pub const ONLINE_PORT: u16 = 21115;
pub const RELAY_PORT: u16 = 21117;
pub const LAN_DIRECT_PORT: u16 = 21188;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const TCP_DIAL_TIMEOUT: Duration = Duration::from_secs(4);
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const P2P_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
const LAN_DIRECT_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
const DIRECT_UNREACHABLE_TTL: Duration = Duration::from_secs(600);
const SHARE_RETRY_DELAY: Duration = Duration::from_millis(750);

static DIRECT_UNREACHABLE_CACHE: OnceLock<Mutex<HashMap<SocketAddr, Instant>>> = OnceLock::new();

fn direct_unreachable_cache() -> &'static Mutex<HashMap<SocketAddr, Instant>> {
    DIRECT_UNREACHABLE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_direct_addr_cached_unreachable(addr: SocketAddr, now: Instant) -> bool {
    let mut cache = direct_unreachable_cache().lock().unwrap();
    if let Some(&failed_at) = cache.get(&addr) {
        if now.duration_since(failed_at) < DIRECT_UNREACHABLE_TTL {
            return true;
        }
        cache.remove(&addr);
    }
    false
}

fn mark_direct_addr_unreachable(addr: SocketAddr, now: Instant) {
    let mut cache = direct_unreachable_cache().lock().unwrap();
    cache.retain(|_, ts| now.duration_since(*ts) < DIRECT_UNREACHABLE_TTL);
    if cache.len() >= 128 {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, ts)| *ts)
            .map(|(k, _)| *k)
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(addr, now);
}

fn clear_direct_addr_unreachable(addr: SocketAddr) {
    direct_unreachable_cache().lock().unwrap().remove(&addr);
}

pub struct FramedPeerStream {
    framed: Framed<TcpStream, BytesCodec>,
    encrypt: Option<Encrypt>,
}

impl FramedPeerStream {
    pub fn new(stream: TcpStream) -> Self {
        let _ = stream.set_nodelay(true);
        Self {
            framed: Framed::new(stream, BytesCodec::new()),
            encrypt: None,
        }
    }

    pub fn set_encrypt_v0(&mut self, key: [u8; 32]) {
        self.encrypt = Some(Encrypt::new(key));
    }

    pub fn set_encrypt_split(
        &mut self,
        key: [u8; 32],
        is_initiator: bool,
        t: &KxTranscript,
    ) -> Result<()> {
        self.encrypt = Some(Encrypt::new_split(key, is_initiator, t)?);
        Ok(())
    }

    pub fn set_raw(&mut self) {
        self.framed.codec_mut().set_raw();
        self.encrypt = None;
    }

    pub async fn send_proto<M: ProstMessage>(&mut self, msg: &M) -> Result<()> {
        let mut raw = msg.encode_to_vec();
        if let Some(enc) = self.encrypt.as_mut() {
            raw = enc.enc(&raw);
        }
        self.framed.send(Bytes::from(raw)).await?;
        Ok(())
    }

    pub async fn recv_proto<M: ProstMessage + Default>(
        &mut self,
        wait: Duration,
    ) -> Result<Option<M>> {
        let next_item = timeout(wait, self.framed.next()).await.map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "读取服务端/远端响应超时")
        })?;
        match next_item {
            Some(Ok(mut bytes)) => {
                if let Some(enc) = self.encrypt.as_mut() {
                    enc.dec(&mut bytes)?;
                }
                let decoded = M::decode(&bytes[..])?;
                Ok(Some(decoded))
            }
            Some(Err(e)) => Err(anyhow::Error::new(e).context("连接异常关闭")),
            None => Ok(None),
        }
    }

    pub fn into_raw_parts(self) -> (TcpStream, Vec<u8>) {
        let parts = self.framed.into_parts();
        let mut buffered = Vec::new();
        if !parts.read_buf.is_empty() {
            buffered.extend_from_slice(&parts.read_buf);
        }
        (parts.io, buffered)
    }

    pub fn into_encrypted_parts(self) -> Result<(TcpStream, Encrypt, Vec<u8>)> {
        let enc = self
            .encrypt
            .ok_or_else(|| anyhow!("Encrypted peer session is missing cipher state"))?;
        let parts = self.framed.into_parts();
        let mut buffered = Vec::new();
        if !parts.read_buf.is_empty() {
            buffered.extend_from_slice(&parts.read_buf);
        }
        Ok((parts.io, enc, buffered))
    }
}

#[derive(Default)]
pub struct BridgeTraffic {
    pub rx_bytes: std::sync::atomic::AtomicU64,
    pub tx_bytes: std::sync::atomic::AtomicU64,
}

pub enum BridgeEnd {
    PeerClosed,
    LocalClosed { initial_header: Option<[u8; 8]> },
    Cancelled,
}

pub struct EncryptedPeerChannel {
    reader: Option<(
        FramedRead<tokio::net::tcp::OwnedReadHalf, BytesCodec>,
        Encrypt,
    )>,
    writer: Option<(
        FramedWrite<tokio::net::tcp::OwnedWriteHalf, BytesCodec>,
        Encrypt,
    )>,
}

impl EncryptedPeerChannel {
    pub fn from_stream(peer: FramedPeerStream) -> Result<Self> {
        let (peer_tcp, enc, leftover) = peer.into_encrypted_parts()?;
        let (peer_r, peer_w) = peer_tcp.into_split();
        let mut framed_r = FramedRead::new(peer_r, BytesCodec::new());
        if !leftover.is_empty() {
            framed_r.read_buffer_mut().extend_from_slice(&leftover);
        }
        let framed_w = FramedWrite::new(peer_w, BytesCodec::new());
        let enc_r = enc.clone();
        let enc_w = enc;
        Ok(Self {
            reader: Some((framed_r, enc_r)),
            writer: Some((framed_w, enc_w)),
        })
    }

    pub async fn bridge_until_eof(
        &mut self,
        local: TcpStream,
        cancel: CancellationToken,
        stats: Option<std::sync::Arc<BridgeTraffic>>,
        sniff_initial_header: bool,
    ) -> Result<BridgeEnd> {
        enum RxEnd {
            Stop,
            PeerClosed,
            LocalWriteClosed,
        }
        enum TxEnd {
            Stop,
            LocalEof,
        }

        let _ = local.set_nodelay(true);
        let (mut framed_r, mut enc_r) = self
            .reader
            .take()
            .context("EncryptedPeerChannel reader unavailable")?;
        let (mut framed_w, mut enc_w) = self
            .writer
            .take()
            .context("EncryptedPeerChannel writer unavailable")?;
        let (mut local_r, mut local_w) = local.into_split();

        let rx_cancel = cancel.child_token();
        let tx_cancel = cancel.child_token();
        let rx_stop = rx_cancel.clone();
        let tx_stop = tx_cancel.clone();
        let rx_stats = stats.clone();
        let tx_stats = stats;

        let mut t_rx = tokio::spawn(async move {
            loop {
                let item = tokio::select! {
                    biased;
                    _ = rx_stop.cancelled() => return Ok::<_, anyhow::Error>((framed_r, enc_r, RxEnd::Stop)),
                    res = framed_r.next() => res,
                };
                match item {
                    Some(Ok(mut frame)) => {
                        enc_r.dec(&mut frame)?;
                        if !frame.is_empty() {
                            if let Some(s) = &rx_stats {
                                s.rx_bytes
                                    .fetch_add(frame.len() as u64, std::sync::atomic::Ordering::Relaxed);
                            }
                            if local_w.write_all(&frame).await.is_err() {
                                return Ok((framed_r, enc_r, RxEnd::LocalWriteClosed));
                            }
                        }
                    }
                    Some(Err(e)) => {
                        return Err(anyhow::Error::new(e).context("加密通道读取失败"));
                    }
                    None => return Ok((framed_r, enc_r, RxEnd::PeerClosed)),
                }
            }
        });

        let mut t_tx = tokio::spawn(async move {
            let mut buf = vec![0u8; 64 * 1024];
            let mut hdr_buf = [0u8; 8];
            let mut hdr_len = 0usize;
            loop {
                let read_res = tokio::select! {
                    biased;
                    _ = tx_stop.cancelled() => {
                        let hdr = (hdr_len == 8).then_some(hdr_buf);
                        return Ok::<_, anyhow::Error>((framed_w, enc_w, TxEnd::Stop, hdr));
                    }
                    res = local_r.read(&mut buf) => res,
                };
                match read_res {
                    Ok(0) | Err(_) => {
                        let hdr = (hdr_len == 8).then_some(hdr_buf);
                        return Ok((framed_w, enc_w, TxEnd::LocalEof, hdr));
                    }
                    Ok(n) => {
                        if sniff_initial_header && hdr_len < 8 {
                            let take = (8 - hdr_len).min(n);
                            hdr_buf[hdr_len..hdr_len + take].copy_from_slice(&buf[..take]);
                            hdr_len += take;
                        }
                        if let Some(s) = &tx_stats {
                            s.tx_bytes
                                .fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
                        }
                        let ct = enc_w.enc(&buf[..n]);
                        framed_w.send(Bytes::from(ct)).await?;
                    }
                }
            }
        });

        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                rx_cancel.cancel();
                tx_cancel.cancel();
                let _ = timeout(Duration::from_millis(500), async {
                    let _ = t_rx.await;
                    let _ = t_tx.await;
                }).await;
                Ok(BridgeEnd::Cancelled)
            }
            r = &mut t_rx => {
                match r {
                    Ok(Ok((fr, er, RxEnd::LocalWriteClosed))) => {
                        let tx_res = match timeout(Duration::from_secs(1), &mut t_tx).await {
                            Ok(res) => res,
                            Err(_) => {
                                tx_cancel.cancel();
                                timeout(Duration::from_millis(500), &mut t_tx)
                                    .await
                                    .map_err(|_| anyhow!("等待本地采集发送结束超时"))?
                            }
                        };
                        let (fw, ew, _, hdr) = tx_res.map_err(|e| anyhow!("发送任务异常: {e}"))??;
                        self.reader = Some((fr, er));
                        self.writer = Some((fw, ew));
                        Ok(BridgeEnd::LocalClosed { initial_header: hdr })
                    }
                    Ok(Ok((_, _, RxEnd::PeerClosed))) => {
                        tx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_tx).await;
                        Ok(BridgeEnd::PeerClosed)
                    }
                    Ok(Ok((_, _, RxEnd::Stop))) => {
                        tx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_tx).await;
                        Ok(BridgeEnd::Cancelled)
                    }
                    Ok(Err(e)) => {
                        tx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_tx).await;
                        Err(e)
                    }
                    Err(e) => {
                        tx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_tx).await;
                        Err(anyhow!("接收任务异常: {e}"))
                    }
                }
            }
            r = &mut t_tx => {
                match r {
                    Ok(Ok((fw, ew, TxEnd::LocalEof, hdr))) => {
                        rx_cancel.cancel();
                        let rx_res = timeout(Duration::from_millis(1500), t_rx)
                            .await
                            .map_err(|_| anyhow!("等待对端接收任务暂停超时"))?;
                        let (fr, er, _) = rx_res.map_err(|e| anyhow!("接收任务异常: {e}"))??;
                        self.reader = Some((fr, er));
                        self.writer = Some((fw, ew));
                        Ok(BridgeEnd::LocalClosed { initial_header: hdr })
                    }
                    Ok(Ok((_, _, TxEnd::Stop, _))) => {
                        rx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_rx).await;
                        Ok(BridgeEnd::Cancelled)
                    }
                    Ok(Err(e)) => {
                        rx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_rx).await;
                        Err(e)
                    }
                    Err(e) => {
                        rx_cancel.cancel();
                        let _ = timeout(Duration::from_millis(500), t_rx).await;
                        Err(anyhow!("发送任务异常: {e}"))
                    }
                }
            }
        }
    }
}

pub async fn bridge_encrypted_tcp(
    peer: FramedPeerStream,
    local: TcpStream,
    cancel: CancellationToken,
) -> Result<()> {
    bridge_encrypted_tcp_with_stats(peer, local, cancel, None).await
}

pub async fn bridge_encrypted_tcp_with_stats(
    peer: FramedPeerStream,
    local: TcpStream,
    cancel: CancellationToken,
    stats: Option<std::sync::Arc<BridgeTraffic>>,
) -> Result<()> {
    let _ = local.set_nodelay(true);
    let (peer_tcp, enc, leftover) = peer.into_encrypted_parts()?;
    let (peer_r, peer_w) = peer_tcp.into_split();
    let mut framed_r = FramedRead::new(peer_r, BytesCodec::new());
    if !leftover.is_empty() {
        framed_r.read_buffer_mut().extend_from_slice(&leftover);
    }
    let mut framed_w = FramedWrite::new(peer_w, BytesCodec::new());
    let mut enc_r = enc.clone();
    let mut enc_w = enc;
    let (mut local_r, mut local_w) = local.into_split();

    let rx_cancel = cancel.child_token();
    let tx_cancel = cancel.child_token();
    let rx_stop = rx_cancel.clone();
    let tx_stop = tx_cancel.clone();
    let rx_stats = stats.clone();
    let tx_stats = stats;

    let mut t_rx = tokio::spawn(async move {
        loop {
            let item = tokio::select! {
                biased;
                _ = rx_stop.cancelled() => return Ok::<(), anyhow::Error>(()),
                res = framed_r.next() => res,
            };
            match item {
                Some(Ok(mut frame)) => {
                    enc_r.dec(&mut frame)?;
                    if !frame.is_empty() {
                        if let Some(s) = &rx_stats {
                            s.rx_bytes
                                .fetch_add(frame.len() as u64, std::sync::atomic::Ordering::Relaxed);
                        }
                        local_w.write_all(&frame).await?;
                    }
                }
                Some(Err(e)) => return Err(anyhow::Error::new(e).context("加密通道读取失败")),
                None => return Ok(()),
            }
        }
    });

    let mut t_tx = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let read_res = tokio::select! {
                biased;
                _ = tx_stop.cancelled() => return Ok::<(), anyhow::Error>(()),
                res = local_r.read(&mut buf) => res,
            };
            match read_res {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    if let Some(s) = &tx_stats {
                        s.tx_bytes
                            .fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
                    }
                    let ct = enc_w.enc(&buf[..n]);
                    framed_w.send(Bytes::from(ct)).await?;
                }
                Err(e) => return Err(anyhow::Error::new(e).context("本地连接读取失败")),
            }
        }
    });

    let res = tokio::select! {
        _ = cancel.cancelled() => Ok(()),
        r = &mut t_rx => r.unwrap_or(Ok(())),
        r = &mut t_tx => r.unwrap_or(Ok(())),
    };
    rx_cancel.cancel();
    tx_cancel.cancel();
    t_rx.abort();
    t_tx.abort();
    res
}

pub fn ensure_port(host: &str, default_port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains(':') && (!trimmed.starts_with('[') || trimmed.contains("]:")) {
        trimmed.to_string()
    } else {
        format!("{}:{}", trimmed, default_port)
    }
}

pub fn decode_server_pubkey(key_b64: &str) -> Result<[u8; 32]> {
    let decoded = BASE64
        .decode(key_b64.trim())
        .context("服务器 Key 不是有效的 Base64")?;
    if decoded.len() != 32 {
        bail!(
            "服务器 Key 长度错误（期望 32 字节，实际 {}）",
            decoded.len()
        );
    }
    let mut pk = [0u8; 32];
    pk.copy_from_slice(&decoded);
    Ok(pk)
}

pub fn decode_online_states(ids: &[String], states: &[u8]) -> HashMap<String, bool> {
    let mut map = HashMap::with_capacity(ids.len());
    for (i, id) in ids.iter().enumerate() {
        let byte_idx = i / 8;
        let bit_mask = 0x01u8 << (7 - (i % 8));
        let online = states.get(byte_idx).map_or(false, |b| (b & bit_mask) != 0);
        map.insert(id.clone(), online);
    }
    map
}

pub async fn query_online_states(
    server: &ServerConfig,
    my_id: &str,
    peer_ids: &[String],
) -> Result<HashMap<String, bool>> {
    if peer_ids.is_empty() || server.id_server.trim().is_empty() {
        return Ok(HashMap::new());
    }
    let addr = ensure_port(&server.id_server, ONLINE_PORT);
    let tcp = timeout(Duration::from_secs(5), TcpStream::connect(&addr))
        .await
        .map_err(|_| anyhow!("连接服务器 {} 超时", addr))??;
    let mut stream = FramedPeerStream::new(tcp);

    let msg = RendezvousMessage {
        union: Some(rendezvous_message::Union::OnlineRequest(OnlineRequest {
            id: my_id.to_string(),
            peers: peer_ids.to_vec(),
        })),
    };
    stream.send_proto(&msg).await?;

    for _ in 0..2 {
        if let Some(resp) = stream
            .recv_proto::<RendezvousMessage>(Duration::from_secs(5))
            .await?
        {
            match resp.union {
                Some(rendezvous_message::Union::KeyExchange(_)) => continue,
                Some(rendezvous_message::Union::OnlineResponse(or)) => {
                    return Ok(decode_online_states(peer_ids, &or.states));
                }
                _ => break,
            }
        } else {
            break;
        }
    }
    bail!("未收到有效的在线状态响应")
}

async fn recv_non_kx(stream: &mut FramedPeerStream, wait: Duration) -> Result<RendezvousMessage> {
    for _ in 0..2 {
        match stream.recv_proto::<RendezvousMessage>(wait).await? {
            Some(msg) => match &msg.union {
                Some(rendezvous_message::Union::KeyExchange(_)) => continue,
                _ => return Ok(msg),
            },
            None => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "服务器主动断开了连接",
                )
                .into())
            }
        }
    }
    bail!("未收到有效信令响应")
}

fn extract_peer_ed25519_pk(
    ph_pk: &[u8],
    rs_pk: &[u8; 32],
    peer_id: &str,
) -> Result<Option<[u8; 32]>> {
    if ph_pk.is_empty() {
        return Ok(None);
    }
    // hbbs signs IdPk with rs_pk when key auth is active; fallback to raw 32-byte pk if unsigned
    if let Ok(raw) = verify_ed25519_signed(ph_pk, rs_pk) {
        if let Ok(id_pk) = IdPk::decode(raw) {
            if !id_pk.id.is_empty() && id_pk.id != peer_id {
                bail!(
                    "服务器返回的设备 ID ({}) 与目标 ({}) 不一致",
                    id_pk.id,
                    peer_id
                );
            }
            if id_pk.pk.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&id_pk.pk);
                return Ok(Some(arr));
            }
        }
        if raw.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(raw);
            return Ok(Some(arr));
        }
    }
    if ph_pk.len() == 32 {
        let mut arr = [0u8; 32];
        arr.copy_from_slice(ph_pk);
        return Ok(Some(arr));
    }
    Ok(None)
}

#[derive(Clone)]
pub enum PeerAuth {
    Password(String),
    TrustedKey {
        client_sk: [u8; 32],
        client_name: String,
        expected_peer_pk: Option<[u8; 32]>,
    },
}

#[derive(Debug, Clone)]
pub struct PairSuccess {
    pub peer_id: String,
    pub hostname: String,
    pub platform: String,
    pub peer_pk_b64: String,
}

async fn receive_handshake(
    span: &crate::diagnostics::Span,
    stream: &mut FramedPeerStream,
) -> Result<Message> {
    // A clean TCP FIN before the first message is still an incomplete handshake.
    // Preserve the I/O kind for retry policy, without retrying bad identities or login.
    Ok(stream
        .recv_proto::<Message>(HANDSHAKE_TIMEOUT)
        .await?
        .ok_or_else(|| {
            span.mark("setup_peer_eof");
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "远端在握手阶段断开了连接",
            )
        })?)
}

struct PunchHoleResult {
    ph: PunchHoleResponse,
    rs_pk: [u8; 32],
    peer_ed25519_pk: [u8; 32],
}

async fn punch_hole_query(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    peer_id: &str,
    force_relay: bool,
    expected_peer_pk: Option<[u8; 32]>,
) -> Result<PunchHoleResult> {
    let id_addr = ensure_port(&server.id_server, RENDEZVOUS_PORT);
    let rs_pk = decode_server_pubkey(&server.key)?;

    span.mark("signal_connect");
    let punch_tcp = timeout(TCP_DIAL_TIMEOUT, TcpStream::connect(&id_addr))
        .await
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("连接信令服务器 {} 超时", id_addr),
            )
        })??;
    span.mark("signal_connected");
    let mut punch_stream = FramedPeerStream::new(punch_tcp);

    let req = RendezvousMessage {
        union: Some(rendezvous_message::Union::PunchHoleRequest(
            PunchHoleRequest {
                id: peer_id.to_string(),
                nat_type: NatType::Asymmetric as i32,
                licence_key: server.key.trim().to_string(),
                conn_type: ConnType::PortForward as i32,
                token: String::new(),
                version: "1.5.5".to_string(),
                udp_port: 0,
                force_relay,
                upnp_port: 0,
                socket_addr_v6: Vec::new(),
                switch_code: String::new(),
                webrtc_sdp_offer: String::new(),
            },
        )),
    };
    punch_stream.send_proto(&req).await?;

    let ph_msg = recv_non_kx(&mut punch_stream, SIGNAL_TIMEOUT).await?;
    let ph = match ph_msg.union {
        Some(rendezvous_message::Union::PunchHoleResponse(ph)) => ph,
        _ => bail!("信令服务器返回了意外的响应类型"),
    };

    if ph.socket_addr.is_empty() && ph.socket_addr_v6.is_empty() && ph.relay_server.is_empty() {
        if !ph.other_failure.is_empty() {
            bail!("{}", ph.other_failure);
        }
        match ph.failure {
            0 => bail!("目标设备 ID 不存在"),
            2 => bail!("目标设备当前离线"),
            3 => bail!("服务器 Key 不匹配（请检查服务器配置）"),
            4 => bail!("服务器授权超出限制"),
            code => bail!("连接被拒绝 (错误码 {})", code),
        }
    }
    if ph.socket_addr.is_empty() && !ph.other_failure.is_empty() {
        bail!("{}", ph.other_failure);
    }

    let server_peer_pk = extract_peer_ed25519_pk(&ph.pk, &rs_pk, peer_id)?;
    let peer_ed25519_pk = match (expected_peer_pk, server_peer_pk) {
        (Some(exp), Some(got)) => {
            if exp != got {
                bail!("目标设备公钥与已配对指纹不一致（拒绝连接）");
            }
            exp
        }
        (Some(exp), None) => exp,
        (None, Some(got)) => got,
        (None, None) => rs_pk,
    };

    Ok(PunchHoleResult {
        ph,
        rs_pk,
        peer_ed25519_pk,
    })
}

async fn connect_after_punch(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    peer_id: &str,
    force_relay: bool,
    punch: PunchHoleResult,
) -> Result<(FramedPeerStream, [u8; 32], &'static str)> {
    let id_addr = ensure_port(&server.id_server, RENDEZVOUS_PORT);
    let PunchHoleResult {
        ph,
        rs_pk,
        peer_ed25519_pk,
    } = punch;

    let mut peer_stream: Option<FramedPeerStream> = None;
    let mut mode_label: &'static str = "中继";

    if !force_relay && !ph.socket_addr.is_empty() {
        let direct_addr = AddrMangle::decode(&ph.socket_addr);
        let is_private_v4 = matches!(direct_addr.ip(), IpAddr::V4(v4) if v4.is_private());
        if is_private_v4 {
            span.mark("lan_direct_connect");
            if let Ok(Ok(tcp)) = timeout(
                LAN_DIRECT_CONNECT_TIMEOUT,
                TcpStream::connect((direct_addr.ip(), LAN_DIRECT_PORT)),
            )
            .await
            {
                let _ = tcp.set_nodelay(true);
                peer_stream = Some(FramedPeerStream::new(tcp));
                mode_label = "局域网直连";
            }
        }
        if peer_stream.is_none()
            && !direct_addr.ip().is_unspecified()
            && direct_addr.port() != 0
            && !(is_private_v4 && direct_addr.port() == LAN_DIRECT_PORT)
        {
            if is_direct_addr_cached_unreachable(direct_addr, Instant::now()) {
                span.mark("direct_skipped_cached");
            } else {
                span.mark("direct_connect");
                match timeout(P2P_CONNECT_TIMEOUT, TcpStream::connect(direct_addr)).await {
                    Ok(Err(e)) => {
                        mark_direct_addr_unreachable(direct_addr, Instant::now());
                        span.io("direct_error", &e);
                    }
                    Err(_) => {
                        mark_direct_addr_unreachable(direct_addr, Instant::now());
                        span.mark("direct_timeout");
                    }
                    Ok(Ok(tcp)) => {
                        clear_direct_addr_unreachable(direct_addr);
                        let _ = tcp.set_nodelay(true);
                        peer_stream = Some(FramedPeerStream::new(tcp));
                        mode_label = "P2P直连";
                    }
                }
            }
        }
    }

    if peer_stream.is_none() {
        let relay_host = if !ph.relay_server.trim().is_empty() {
            ph.relay_server.clone()
        } else if !server.relay_server.trim().is_empty() {
            server.relay_server.clone()
        } else {
            server.id_server.clone()
        };

        let uuid = Uuid::new_v4().to_string();
        span.relay(&uuid);
        let req_relay_tcp = timeout(TCP_DIAL_TIMEOUT, TcpStream::connect(&id_addr))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "请求中继连接超时"))??;
        let mut req_relay_stream = FramedPeerStream::new(req_relay_tcp);

        req_relay_stream
            .send_proto(&RendezvousMessage {
                union: Some(rendezvous_message::Union::RequestRelay(RequestRelay {
                    id: peer_id.to_string(),
                    uuid: uuid.clone(),
                    socket_addr: Vec::new(),
                    relay_server: relay_host.clone(),
                    secure: true,
                    licence_key: String::new(),
                    conn_type: 0,
                    token: String::new(),
                })),
            })
            .await?;

        let rr_msg = recv_non_kx(&mut req_relay_stream, SIGNAL_TIMEOUT).await?;
        let final_relay_host = match rr_msg.union {
            Some(rendezvous_message::Union::RelayResponse(rr)) => {
                if !rr.refuse_reason.is_empty() {
                    bail!("中继被拒绝: {}", rr.refuse_reason);
                }
                if !rr.relay_server.trim().is_empty() {
                    rr.relay_server
                } else {
                    relay_host
                }
            }
            _ => bail!("中继协商返回了意外响应"),
        };

        let relay_addr = ensure_port(&final_relay_host, RELAY_PORT);
        span.mark("relay_connect");
        let relay_tcp = timeout(TCP_DIAL_TIMEOUT, TcpStream::connect(&relay_addr))
            .await
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("连接中继服务器 {} 超时", relay_addr),
                )
            })??;
        span.mark("relay_connected");
        let mut relay_stream = FramedPeerStream::new(relay_tcp);
        relay_stream
            .send_proto(&RendezvousMessage {
                union: Some(rendezvous_message::Union::RequestRelay(RequestRelay {
                    id: peer_id.to_string(),
                    uuid,
                    socket_addr: Vec::new(),
                    relay_server: String::new(),
                    secure: false,
                    licence_key: server.key.trim().to_string(),
                    conn_type: ConnType::PortForward as i32,
                    token: String::new(),
                })),
            })
            .await?;
        peer_stream = Some(relay_stream);
        mode_label = "中继";
    }

    let stream = handshake_encrypted_peer(
        span,
        peer_stream.unwrap(),
        peer_id,
        peer_ed25519_pk,
        Some(rs_pk),
    )
    .await?;

    Ok((stream, peer_ed25519_pk, mode_label))
}

async fn establish_encrypted_peer(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    peer_id: &str,
    force_relay: bool,
    expected_peer_pk: Option<[u8; 32]>,
) -> Result<(FramedPeerStream, [u8; 32], &'static str)> {
    let punch = punch_hole_query(span, server, peer_id, force_relay, expected_peer_pk).await?;
    connect_after_punch(span, server, peer_id, force_relay, punch).await
}

async fn handshake_encrypted_peer(
    span: &crate::diagnostics::Span,
    mut stream: FramedPeerStream,
    peer_id: &str,
    primary_pk: [u8; 32],
    fallback_pk: Option<[u8; 32]>,
) -> Result<FramedPeerStream> {
    span.mark("handshake");
    // 3. Peer cryptographic handshake (SignedId -> PublicKey)
    let first_msg = receive_handshake(span, &mut stream).await?;

    let signed_id = match first_msg.union {
        Some(message::Union::SignedId(s)) => s,
        _ => bail!("远端未发送 SignedId 握手包"),
    };

    let raw_id_pk = verify_ed25519_signed(&signed_id.id, &primary_pk)
        .or_else(|err| match fallback_pk {
            Some(fb) => verify_ed25519_signed(&signed_id.id, &fb),
            None => Err(err),
        })
        .context("远端身份签名校验失败")?;
    let id_pk = IdPk::decode(raw_id_pk).context("解析远端 IdPk 失败")?;
    if id_pk.id != peer_id {
        bail!(
            "远端返回的设备 ID ({}) 与目标 ({}) 不一致",
            id_pk.id,
            peer_id
        );
    }
    if id_pk.pk.len() != 32 {
        bail!("远端临时公钥长度无效");
    }
    let mut their_pk_b = [0u8; 32];
    their_pk_b.copy_from_slice(&id_pk.pk);

    let (asymmetric_value, symmetric_value, sym_key) = create_symmetric_key_msg(their_pk_b)?;
    let picked = kx_version_for(id_pk.kx_version);

    stream
        .send_proto(&Message {
            union: Some(message::Union::PublicKey(PublicKey {
                asymmetric_value: asymmetric_value.clone(),
                symmetric_value,
                kx_version: picked,
            })),
        })
        .await?;

    if picked == 0 {
        stream.set_encrypt_v0(sym_key);
    } else {
        stream.set_encrypt_split(
            sym_key,
            true,
            &KxTranscript {
                initiator_pk: &asymmetric_value,
                responder_pk: &their_pk_b,
                advertised: id_pk.kx_version,
                picked,
            },
        )?;
    }

    Ok(stream)
}

pub async fn pair_with_host(
    server: &ServerConfig,
    my_id: &str,
    my_name: &str,
    client_sk: [u8; 32],
    peer_id: &str,
    pair_code: &str,
    force_relay: bool,
) -> Result<PairSuccess> {
    let (mut stream, peer_ed25519_pk, _) = establish_encrypted_peer(
        &crate::diagnostics::Span::new("pair"),
        server,
        peer_id,
        force_relay,
        None,
    )
    .await?;
    let client_pk = ed25519_pubkey_from_secret(&client_sk);

    loop {
        let msg = stream
            .recv_proto::<Message>(CONNECT_TIMEOUT)
            .await?
            .ok_or_else(|| anyhow!("远端在配对阶段断开了连接"))?;

        match msg.union {
            Some(message::Union::TestDelay(td)) => {
                stream
                    .send_proto(&Message {
                        union: Some(message::Union::TestDelay(td)),
                    })
                    .await?;
            }
            Some(message::Union::Hash(h)) => {
                let hashed_code = hash_password(pair_code.trim(), &h.salt, &h.challenge);
                let login = LoginRequest {
                    username: peer_id.to_string(),
                    password: hashed_code,
                    my_id: my_id.to_string(),
                    my_name: my_name.to_string(),
                    union: Some(login_request::Union::PortForward(PortForward {
                        host: PAIR_SPECIAL_HOST.to_string(),
                        port: 0,
                        multiplex: false,
                    })),
                    session_id: rand::random(),
                    version: "1.5.5".to_string(),
                    my_platform: "Windows".to_string(),
                    hwid: client_pk.to_vec(),
                };
                stream
                    .send_proto(&Message {
                        union: Some(message::Union::LoginRequest(login)),
                    })
                    .await?;
            }
            Some(message::Union::LoginResponse(lr)) => match lr.union {
                Some(login_response::Union::Error(err)) => {
                    bail!("{}", err);
                }
                Some(login_response::Union::PeerInfo(pi)) => {
                    return Ok(PairSuccess {
                        peer_id: peer_id.to_string(),
                        hostname: if pi.hostname.trim().is_empty() {
                            peer_id.to_string()
                        } else {
                            pi.hostname
                        },
                        platform: pi.platform,
                        peer_pk_b64: BASE64.encode(peer_ed25519_pk),
                    });
                }
                None => bail!("远端返回空的配对响应"),
            },
            _ => {}
        }
    }
}

pub async fn connect_port_forward(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
    (remote_host, remote_port): (&str, i32),
    force_relay: bool,
) -> Result<(TcpStream, Vec<u8>, &'static str)> {
    let (mut stream, mode) = login_forward(
        span,
        server,
        my_id,
        peer_id,
        auth,
        (remote_host, remote_port),
        force_relay,
    )
    .await?;
    stream.set_raw();
    let (tcp, leftover) = stream.into_raw_parts();
    Ok((tcp, leftover, mode))
}

pub type DisplayPref = (u32, u32, Option<u32>);

fn format_client_platform(req: Option<DisplayPref>) -> String {
    if let Some((w, h, scale_opt)) = req {
        if (640..=7680).contains(&w) && (480..=4320).contains(&h) {
            let w = w & !1;
            let h = h & !1;
            if let Some(scale) = scale_opt.filter(|s| (100..=500).contains(s)) {
                return format!("Windows;{w}x{h}@{scale}");
            }
            return format!("Windows;{w}x{h}");
        }
    }
    "Windows".to_string()
}

async fn discover_lan_direct_peer(peer_id: &str, max_wait: Duration) -> Option<(IpAddr, u16)> {
    let udp = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    let _ = udp.set_broadcast(true);
    let query = format!("QD_FIND {peer_id}");
    let target = format!("255.255.255.255:{LAN_DIRECT_PORT}");
    let _ = udp.send_to(query.as_bytes(), &target).await;
    let mut buf = [0u8; 256];
    let deadline = tokio::time::Instant::now() + max_wait;
    let mut resend = tokio::time::Instant::now() + Duration::from_millis(30);
    while tokio::time::Instant::now() < deadline {
        let wait_until = resend.min(deadline);
        tokio::select! {
            res = udp.recv_from(&mut buf) => {
                if let Ok((n, src)) = res {
                    if let Ok(line) = std::str::from_utf8(&buf[..n]) {
                        let mut parts = line.split_whitespace();
                        if parts.next() == Some("QD_HERE") && parts.next() == Some(peer_id) {
                            if let Some(Ok(tcp_port)) = parts.next().map(str::parse::<u16>) {
                                if tcp_port != 0 {
                                    return Some((src.ip(), tcp_port));
                                }
                            }
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(wait_until) => {
                if tokio::time::Instant::now() < deadline {
                    let _ = udp.send_to(query.as_bytes(), &target).await;
                    resend = deadline;
                }
            }
        }
    }
    None
}

async fn connect_lan_direct_mac(
    span: &crate::diagnostics::Span,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
    peer_pk: [u8; 32],
    (ip, tcp_port): (IpAddr, u16),
    bitrate_kbps: i32,
    req_display: Option<DisplayPref>,
) -> Option<FramedPeerStream> {
    span.mark("lan_direct_connect");
    let tcp = timeout(
        Duration::from_millis(350),
        TcpStream::connect((ip, tcp_port)),
    )
    .await
    .ok()?
    .ok()?;
    let stream = handshake_encrypted_peer(span, FramedPeerStream::new(tcp), peer_id, peer_pk, None)
        .await
        .ok()?;
    authenticate_forward(
        span,
        stream,
        my_id,
        peer_id,
        auth,
        (MAC_HOST, bitrate_kbps),
        req_display,
    )
    .await
    .ok()
}

pub async fn login_mac_stream(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
    bitrate_kbps: i32,
    req_display: Option<DisplayPref>,
    force_relay: bool,
) -> Result<(FramedPeerStream, &'static str)> {
    if !force_relay {
        if let Some(peer_pk) = expected_peer_key(auth) {
            let discover = discover_lan_direct_peer(peer_id, Duration::from_millis(120));
            let punch = punch_hole_query(span, server, peer_id, force_relay, Some(peer_pk));
            tokio::pin!(discover);
            tokio::pin!(punch);

            tokio::select! {
                biased;
                lan_res = &mut discover => {
                    if let Some(addr) = lan_res {
                        if let Some(stream) = connect_lan_direct_mac(
                            span, my_id, peer_id, auth, peer_pk, addr, bitrate_kbps, req_display,
                        ).await {
                            span.mark("lan_direct_ready");
                            return Ok((stream, "局域网直连"));
                        }
                    }
                    let punch_res = punch.await?;
                    let (stream, _, mode) =
                        connect_after_punch(span, server, peer_id, force_relay, punch_res).await?;
                    let stream = authenticate_forward(
                        span,
                        stream,
                        my_id,
                        peer_id,
                        auth,
                        (MAC_HOST, bitrate_kbps),
                        req_display,
                    )
                    .await?;
                    return Ok((stream, mode));
                }
                punch_res = &mut punch => {
                    if let Ok(Some(addr)) = timeout(Duration::from_millis(20), &mut discover).await {
                        if let Some(stream) = connect_lan_direct_mac(
                            span, my_id, peer_id, auth, peer_pk, addr, bitrate_kbps, req_display,
                        ).await {
                            span.mark("lan_direct_ready");
                            return Ok((stream, "局域网直连"));
                        }
                    }
                    let (stream, _, mode) =
                        connect_after_punch(span, server, peer_id, force_relay, punch_res?).await?;
                    let stream = authenticate_forward(
                        span,
                        stream,
                        my_id,
                        peer_id,
                        auth,
                        (MAC_HOST, bitrate_kbps),
                        req_display,
                    )
                    .await?;
                    return Ok((stream, mode));
                }
            }
        }
    }
    login_forward_with_size(
        span,
        server,
        my_id,
        peer_id,
        auth,
        (MAC_HOST, bitrate_kbps),
        req_display,
        force_relay,
    )
    .await
}

pub(crate) async fn login_shared_desktop(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
) -> Result<(FramedPeerStream, &'static str)> {
    let (stream, _, mode) = retry_share_transport(span, || {
        establish_encrypted_peer(span, server, peer_id, true, expected_peer_key(auth))
    })
    .await?;
    // Once LoginRequest can reach the host, it may show the consent prompt.
    // Keep login and invitation handling outside the retry.
    let stream =
        authenticate_forward(span, stream, my_id, peer_id, auth, (SHARE_HOST, 0), None).await?;
    Ok((stream, mode))
}

async fn retry_share_transport<T, F>(
    span: &crate::diagnostics::Span,
    mut connect: impl FnMut() -> F,
) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    match connect().await {
        Err(ref error) if temporary_io(error) => {
            span.error("share_transport_retry", error);
            sleep(SHARE_RETRY_DELAY).await;
            connect().await
        }
        result => result,
    }
}

fn expected_peer_key(auth: &PeerAuth) -> Option<[u8; 32]> {
    match auth {
        PeerAuth::TrustedKey {
            expected_peer_pk, ..
        } => *expected_peer_pk,
        _ => None,
    }
}

pub(crate) async fn login_forward(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
    (remote_host, remote_port): (&str, i32),
    force_relay: bool,
) -> Result<(FramedPeerStream, &'static str)> {
    login_forward_with_size(
        span,
        server,
        my_id,
        peer_id,
        auth,
        (remote_host, remote_port),
        None,
        force_relay,
    )
    .await
}

async fn login_forward_with_size(
    span: &crate::diagnostics::Span,
    server: &ServerConfig,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
    (remote_host, remote_port): (&str, i32),
    req_display: Option<DisplayPref>,
    force_relay: bool,
) -> Result<(FramedPeerStream, &'static str)> {
    let (stream, _, mode) =
        establish_encrypted_peer(span, server, peer_id, force_relay, expected_peer_key(auth))
            .await?;
    let stream = authenticate_forward(
        span,
        stream,
        my_id,
        peer_id,
        auth,
        (remote_host, remote_port),
        req_display,
    )
    .await?;
    Ok((stream, mode))
}

async fn authenticate_forward(
    span: &crate::diagnostics::Span,
    mut stream: FramedPeerStream,
    my_id: &str,
    peer_id: &str,
    auth: &PeerAuth,
    (remote_host, remote_port): (&str, i32),
    req_display: Option<DisplayPref>,
) -> Result<FramedPeerStream> {
    span.mark("authenticate");

    loop {
        let msg = stream
            .recv_proto::<Message>(CONNECT_TIMEOUT)
            .await?
            .ok_or_else(|| {
                span.mark("setup_peer_eof");
                anyhow!("远端在认证阶段断开了连接")
            })?;

        match msg.union {
            Some(message::Union::TestDelay(td)) => {
                stream
                    .send_proto(&Message {
                        union: Some(message::Union::TestDelay(td)),
                    })
                    .await?;
            }
            Some(message::Union::Hash(h)) => {
                let (pw_bytes, hwid_bytes, my_name) = match auth {
                    PeerAuth::Password(pw) => (
                        hash_password(pw, &h.salt, &h.challenge),
                        Vec::new(),
                        "QuickDesk".to_string(),
                    ),
                    PeerAuth::TrustedKey {
                        client_sk,
                        client_name,
                        ..
                    } => {
                        let client_pk = ed25519_pubkey_from_secret(client_sk);
                        let sig = sign_ed25519_detached(h.challenge.as_bytes(), client_sk);
                        (sig, client_pk.to_vec(), client_name.clone())
                    }
                };

                let login = LoginRequest {
                    username: peer_id.to_string(),
                    password: pw_bytes,
                    my_id: my_id.to_string(),
                    my_name,
                    union: Some(login_request::Union::PortForward(PortForward {
                        host: remote_host.to_string(),
                        port: remote_port,
                        multiplex: false,
                    })),
                    session_id: rand::random(),
                    version: "1.5.5".to_string(),
                    my_platform: format_client_platform(req_display),
                    hwid: hwid_bytes,
                };
                stream
                    .send_proto(&Message {
                        union: Some(message::Union::LoginRequest(login)),
                    })
                    .await?;
            }
            Some(message::Union::LoginResponse(lr)) => match lr.union {
                Some(login_response::Union::Error(err)) => {
                    bail!("远端认证失败: {}", err);
                }
                Some(login_response::Union::PeerInfo(_)) => {
                    return Ok(stream);
                }
                None => bail!("远端返回空的登录响应"),
            },
            _ => {}
        }
    }
}

fn temporary_io(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind::*;
    error.downcast_ref::<std::io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            ConnectionAborted
                | ConnectionRefused
                | ConnectionReset
                | BrokenPipe
                | UnexpectedEof
                | TimedOut
                | NotConnected
                | NetworkDown
                | NetworkUnreachable
                | HostUnreachable
        )
    })
}

pub enum ForwardEvent {
    Connected(&'static str),
    Failed { message: String, transient: bool },
}

pub async fn start_local_forwarder(
    server: ServerConfig,
    my_id: String,
    peer_id: String,
    auth: PeerAuth,
    remote_host: String,
    remote_port: i32,
    bind_ip: String,
    local_port: u16,
    force_relay: bool,
    cancel: CancellationToken,
    on_event: impl Fn(ForwardEvent) + Send + Sync + 'static,
) -> Result<u16> {
    let listener_span = crate::diagnostics::Span::new("listener");
    let bind_host = if bind_ip.trim().is_empty() {
        "127.0.0.1".to_string()
    } else {
        bind_ip.trim().to_string()
    };
    let listener = match TcpListener::bind(format!("{}:{}", bind_host, local_port)).await {
        Ok(l) => l,
        Err(first_err) if local_port != 0 => TcpListener::bind(format!("{}:0", bind_host))
            .await
            .with_context(|| {
                format!(
                    "绑定本地端口 {}:{} 失败 ({})，且回退随机端口也失败",
                    bind_host, local_port, first_err
                )
            })?,
        Err(err) => {
            return Err(err)
                .with_context(|| format!("绑定本地端口 {}:{} 失败", bind_host, local_port));
        }
    };
    let bound_port = listener.local_addr()?.port();
    listener_span.event("listening", &[("local_port", bound_port as i64)]);
    let on_event = std::sync::Arc::new(on_event);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    listener_span.mark("cancelled");
                    break;
                }
                res = listener.accept() => {
                    let (mut local_tcp, _) = match res {
                        Ok(pair) => pair,
                        Err(e) => {listener_span.io("accept_error",&e);break;}
                    };
                    let span=crate::diagnostics::Span::new("controller");
                    span.event("accepted",&[("local_port",bound_port as i64),("listener",listener_span.id() as i64)]);
                    let _ = local_tcp.set_nodelay(true);
                    let server = server.clone();
                    let my_id = my_id.clone();
                    let peer_id = peer_id.clone();
                    let auth = auth.clone();
                    let remote_host = remote_host.clone();
                    let child_cancel = cancel.clone();
                    let on_event = on_event.clone();

                    tokio::spawn(async move {
                        match connect_port_forward(
                            &span,
                            &server,
                            &my_id,
                            &peer_id,
                            &auth,
                            (&remote_host, remote_port),
                            force_relay,
                        )
                        .await
                        {
                            Ok((mut remote_tcp, leftover, mode)) => {
                                span.mark(if mode=="中继" {"relay_ready"} else {"direct_ready"});
                                on_event(ForwardEvent::Connected(mode));
                                if !leftover.is_empty() {
                                    span.event("prefetched",&[("bytes",leftover.len() as i64)]);
                                    if let Err(e)=local_tcp.write_all(&leftover).await {
                                        span.io("local_write_error",&e);
                                        return;
                                    }
                                }
                                super::forward::copy(&mut local_tcp, &mut remote_tcp, &child_cancel, &span).await;
                            }
                            Err(e) => {
                                span.error("setup_error",&e);
                                span.event("retry_policy",&[("transient",temporary_io(&e) as i64)]);
                                // 不根据对端的文本决定是否重试，拒绝、证书或配对错误必须立即结束。
                                on_event(ForwardEvent::Failed {
                                    transient: temporary_io(&e),
                                    message: format!("连接失败: {}", e),
                                });
                            }
                        }
                    });
                }
            }
        }
    });

    Ok(bound_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retry_recognized_transport_errors() {
        assert!(temporary_io(
            &anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
                .context("relay")
        ));
        assert!(!temporary_io(&anyhow!("连接超时")));
        assert!(!temporary_io(&anyhow!("未配对或认证失败")));
    }

    #[tokio::test]
    async fn sharing_retries_clean_eof_before_first_handshake_message() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            first.shutdown().await.unwrap();
            let (second, _) = listener.accept().await.unwrap();
            FramedPeerStream::new(second)
                .send_proto(&Message {
                    union: Some(message::Union::SignedId(SignedId::default())),
                })
                .await
                .unwrap();
        });
        let span = crate::diagnostics::Span::new("test");
        let result = retry_share_transport(&span, || async {
            let mut stream = FramedPeerStream::new(TcpStream::connect(addr).await?);
            receive_handshake(&span, &mut stream).await
        })
        .await
        .unwrap();
        assert!(matches!(result.union, Some(message::Union::SignedId(_))));
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn sharing_retries_transport_only_once() {
        use std::future::ready;

        let span = crate::diagnostics::Span::new("test");
        let mut attempts = 0;
        let result = retry_share_transport(&span, || {
            attempts += 1;
            let result = if attempts == 1 {
                Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into())
            } else {
                Ok("connected")
            };
            ready(result)
        })
        .await;
        assert_eq!(result.unwrap(), "connected");
        assert_eq!(attempts, 2);

        let mut attempts = 0;
        let result = retry_share_transport(&span, || {
            attempts += 1;
            ready(Err::<(), _>(
                std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
            ))
        })
        .await;
        assert!(temporary_io(&result.unwrap_err()));
        assert_eq!(attempts, 2);
    }

    #[tokio::test]
    async fn sharing_does_not_retry_peer_identity_failure() {
        let span = crate::diagnostics::Span::new("test");
        let mut attempts = 0;
        let result = retry_share_transport(&span, || {
            attempts += 1;
            std::future::ready(Err::<(), _>(anyhow!("远端身份签名校验失败")))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn format_client_platform_encodes_valid_even_dimensions() {
        assert_eq!(format_client_platform(None), "Windows");
        assert_eq!(
            format_client_platform(Some((2560, 1440, None))),
            "Windows;2560x1440"
        );
        assert_eq!(
            format_client_platform(Some((2560, 1440, Some(125)))),
            "Windows;2560x1440@125"
        );
        assert_eq!(
            format_client_platform(Some((2561, 1441, Some(150)))),
            "Windows;2560x1440@150"
        );
        assert_eq!(format_client_platform(Some((320, 240, Some(125)))), "Windows");
        assert_eq!(format_client_platform(Some((9000, 1440, None))), "Windows");
    }

    #[test]
    fn test_online_states_msb_bit_order() {
        let ids = vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "d".to_string(),
            "e".to_string(),
            "f".to_string(),
            "g".to_string(),
            "h".to_string(),
            "i".to_string(),
        ];
        let states = [0b1010_0001u8, 0b1000_0000u8];
        let map = decode_online_states(&ids, &states);
        assert_eq!(map["a"], true);
        assert_eq!(map["b"], false);
        assert_eq!(map["c"], true);
        assert_eq!(map["d"], false);
        assert_eq!(map["h"], true);
        assert_eq!(map["i"], true);
    }

    #[tokio::test]
    async fn encrypted_peer_channel_hot_swaps_local_streams_without_desync() {
        let peer_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = peer_listener.local_addr().unwrap();

        let key = [7u8; 32];
        let client_task = tokio::spawn(async move {
            let tcp = TcpStream::connect(peer_addr).await.unwrap();
            let mut framed = FramedPeerStream::new(tcp);
            framed.set_encrypt_v0(key);
            let (peer_tcp, enc, _) = framed.into_encrypted_parts().unwrap();
            let (pr, pw) = peer_tcp.into_split();
            let mut fr = FramedRead::new(pr, BytesCodec::new());
            let mut fw = FramedWrite::new(pw, BytesCodec::new());
            let mut enc_r = enc.clone();
            let mut enc_w = enc;

            let mut f1 = fr.next().await.unwrap().unwrap();
            enc_r.dec(&mut f1).unwrap();
            assert_eq!(&f1[..], b"HDR12345part1");

            fw.send(Bytes::from(enc_w.enc(b"ping2"))).await.unwrap();
            let mut f2 = fr.next().await.unwrap().unwrap();
            enc_r.dec(&mut f2).unwrap();
            assert_eq!(&f2[..], b"part2-from-new-host");
        });

        let (peer_srv_tcp, _) = peer_listener.accept().await.unwrap();
        let mut peer_stream = FramedPeerStream::new(peer_srv_tcp);
        peer_stream.set_encrypt_v0(key);
        let mut channel = EncryptedPeerChannel::from_stream(peer_stream).unwrap();

        let local1_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local1_addr = local1_listener.local_addr().unwrap();
        let l1_task = tokio::spawn(async move {
            let (mut s, _) = local1_listener.accept().await.unwrap();
            s.write_all(b"HDR12345part1").await.unwrap();
            s.shutdown().await.unwrap();
        });
        let local1 = TcpStream::connect(local1_addr).await.unwrap();
        let cancel = CancellationToken::new();
        let end1 = channel
            .bridge_until_eof(local1, cancel.clone(), None, true)
            .await
            .unwrap();
        assert!(matches!(
            end1,
            BridgeEnd::LocalClosed {
                initial_header: Some(hdr)
            } if &hdr == b"HDR12345"
        ));
        l1_task.await.unwrap();

        let local2_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local2_addr = local2_listener.local_addr().unwrap();
        let l2_task = tokio::spawn(async move {
            let (mut s, _) = local2_listener.accept().await.unwrap();
            let mut buf = [0u8; 5];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"ping2");
            s.write_all(b"part2-from-new-host").await.unwrap();
            s.shutdown().await.unwrap();
        });
        let local2 = TcpStream::connect(local2_addr).await.unwrap();
        let end2 = channel
            .bridge_until_eof(local2, cancel, None, false)
            .await
            .unwrap();
        assert!(matches!(end2, BridgeEnd::LocalClosed { .. }));
        l2_task.await.unwrap();
        client_task.await.unwrap();
    }

    #[test]
    fn direct_unreachable_cache_respects_ttl_and_clears_on_success() {
        let addr: SocketAddr = "203.0.113.42:21188".parse().unwrap();
        clear_direct_addr_unreachable(addr);
        let t0 = Instant::now();
        assert!(!is_direct_addr_cached_unreachable(addr, t0));
        mark_direct_addr_unreachable(addr, t0);
        assert!(is_direct_addr_cached_unreachable(addr, t0 + Duration::from_secs(60)));
        assert!(!is_direct_addr_cached_unreachable(
            addr,
            t0 + DIRECT_UNREACHABLE_TTL + Duration::from_secs(1)
        ));
        mark_direct_addr_unreachable(addr, t0);
        clear_direct_addr_unreachable(addr);
        assert!(!is_direct_addr_cached_unreachable(addr, t0));
    }
}
