use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use prost::Message as ProstMessage;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::config::{ServerConfig, TrustedClient};
use crate::protocol::addr::AddrMangle;
use crate::protocol::crypto::{
    ed25519_pubkey_from_secret, generate_x25519_keypair, hash_password, kx_version_for,
    open_symmetric_key_msg, sign_ed25519_attached, verify_ed25519_detached, KxTranscript,
    KX_VERSION_LATEST,
};
use crate::protocol::proto::*;
use crate::protocol::tunnel::{
    ensure_port, FramedPeerStream, LAN_DIRECT_PORT, RELAY_PORT, RENDEZVOUS_PORT,
};

pub const SHARE_HOST: &str = "__qd_share_v1__";
pub const MAC_HOST: &str = "__qd_mac_v1__";
pub const PAIR_SPECIAL_HOST: &str = "__qd_pair__";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone)]
pub struct ActivePairingCode {
    pub code: String,
    pub expires_at: Instant,
}

pub struct HostRuntimeState {
    pub host_id: String,
    pub host_uuid: Vec<u8>,
    pub host_sk: [u8; 32],
    pub host_pk: [u8; 32],
    pub hostname: String,
    pub allowed_ports: Vec<i32>,
    pub fallback_password: String,
    pub trusted_clients: Vec<TrustedClient>,
    pub active_pair_code: Option<ActivePairingCode>,
}

impl HostRuntimeState {
    pub fn generate_pairing_code(&mut self, ttl_secs: u64) -> String {
        let code = format!("{:06}", rand::random::<u32>() % 1_000_000);
        self.active_pair_code = Some(ActivePairingCode {
            code: code.clone(),
            expires_at: Instant::now() + Duration::from_secs(ttl_secs),
        });
        code
    }

    pub fn current_valid_pair_code(&self) -> Option<(String, u64)> {
        let active = self.active_pair_code.as_ref()?;
        let now = Instant::now();
        if now >= active.expires_at {
            return None;
        }
        Some((active.code.clone(), (active.expires_at - now).as_secs()))
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct HostSessionInfo {
    pub session_id: u64,
    pub client_name: String,
    pub port: i32,
    pub started_ts: u64,
}

#[derive(Clone)]
pub struct HostCallbacks {
    pub on_status: Arc<dyn Fn(bool, String) + Send + Sync>,
    pub on_paired: Arc<dyn Fn(TrustedClient) + Send + Sync>,
    pub on_log: Arc<dyn Fn(String) + Send + Sync>,
    pub on_session_change: Arc<dyn Fn(u64, Option<HostSessionInfo>) + Send + Sync>,
}

/// Start the QuickDesk Host agent loop: registers with `hbbs` over UDP 21116,
/// answers PunchHole / RequestRelay, and serves authenticated PortForward + Pairing.
pub async fn run_host_agent(
    server: ServerConfig,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: HostCallbacks,
) -> Result<()> {
    register_once(
        server,
        shared,
        cancel,
        callbacks,
        super::registration::HEARTBEAT,
    )
    .await
}

pub(super) async fn register_once(
    server: ServerConfig,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: HostCallbacks,
    period: Duration,
) -> Result<()> {
    let signal = crate::diagnostics::Span::new("signal");
    signal.mark("resolve");
    if server.id_server.trim().is_empty() || server.key.trim().is_empty() {
        bail!("未配置服务器地址或 Key");
    }
    let hbbs_addr_str = ensure_port(&server.id_server, RENDEZVOUS_PORT);
    let hbbs_addr: SocketAddr = tokio::net::lookup_host(&hbbs_addr_str)
        .await
        .with_context(|| format!("解析服务器 {} 失败", hbbs_addr_str))?
        .find(|a| a.is_ipv4())
        .or_else(|| {
            std::net::ToSocketAddrs::to_socket_addrs(&hbbs_addr_str)
                .ok()
                .and_then(|mut it| it.next())
        })
        .ok_or_else(|| anyhow!("无法解析服务器地址 {}", hbbs_addr_str))?;

    let udp = Arc::new(UdpSocket::bind("0.0.0.0:0").await?);
    (callbacks.on_status)(false, format!("正在向 {} 注册被控端...", server.id_server));

    signal.mark("register");
    let mut sent = tokio::time::Instant::now();
    // Initial RegisterPeer
    send_register_peer(&udp, hbbs_addr, &shared).await?;

    let mut heartbeat = tokio::time::interval(period);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut confirmed = tokio::time::Instant::now();
    heartbeat.tick().await; // consume immediate tick
    let mut recv_buf = vec![0u8; 65536];

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                (callbacks.on_status)(false, "本机被控已停止".to_string());
                break;
            }
            _ = heartbeat.tick() => {
                signal.event("heartbeat", &[("since_confirm_ms",confirmed.elapsed().as_millis() as i64)]);
                if confirmed.elapsed() >= period * 3 {
                    signal.mark("confirmation_timeout");
                    bail!("信令注册确认超时");
                }
                sent = tokio::time::Instant::now();
                send_register_peer(&udp, hbbs_addr, &shared).await.context("心跳注册失败")?;
            }
            recv_res = udp.recv_from(&mut recv_buf) => {
                let (n, from) = recv_res.context("接收信令失败")?;
                if from != hbbs_addr { continue; }
                let Ok(msg) = RendezvousMessage::decode(&recv_buf[..n]) else {
                    continue;
                };
                match msg.union {
                    Some(rendezvous_message::Union::RegisterPeerResponse(rpr)) => {
                        if rpr.request_pk {
                            send_register_pk(&udp, from, &shared).await?;
                        } else {
                            confirmed = tokio::time::Instant::now();
                            signal.event("confirmed", &[("since_send_ms",sent.elapsed().as_millis() as i64)]);
                            (callbacks.on_status)(true, format!("已在线 · 注册到 {}", server.id_server));
                        }
                    }
                    Some(rendezvous_message::Union::RegisterPkResponse(rpk)) => {
                        if rpk.result == 0 {
                            confirmed = tokio::time::Instant::now();
                            signal.event("confirmed", &[("since_send_ms",sent.elapsed().as_millis() as i64)]);
                            (callbacks.on_status)(true, format!("已在线 · 注册到 {}", server.id_server));
                        } else {
                            signal.event("registration_rejected", &[("code", rpk.result as i64)]);
                            (callbacks.on_status)(false, format!("公钥注册失败 (code={})", rpk.result));
                        }
                    }
                    Some(rendezvous_message::Union::FetchLocalAddr(fla)) => {
                        let host_id = shared.lock().unwrap().host_id.clone();
                        let relay_server = if fla.relay_server.trim().is_empty() {
                            if server.relay_server.trim().is_empty() {
                                server.id_server.clone()
                            } else {
                                server.relay_server.clone()
                            }
                        } else {
                            fla.relay_server.clone()
                        };
                        let hbbs_tcp_addr = hbbs_addr;
                        let on_log = callbacks.on_log.clone();
                        tokio::spawn(async move {
                            if let Ok(Ok(tcp)) =
                                timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(hbbs_tcp_addr)).await
                            {
                                let local_mangled = tcp
                                    .local_addr()
                                    .map(|mut a| {
                                        a.set_port(LAN_DIRECT_PORT);
                                        AddrMangle::encode(a)
                                    })
                                    .unwrap_or_default();
                                let mut s = FramedPeerStream::new(tcp);
                                let reply = RendezvousMessage {
                                    union: Some(rendezvous_message::Union::LocalAddr(LocalAddr {
                                        socket_addr: fla.socket_addr,
                                        local_addr: local_mangled,
                                        relay_server,
                                        id: host_id,
                                        version: "1.5.5".to_string(),
                                        socket_addr_v6: Vec::new(),
                                    })),
                                };
                                if let Err(e) = s.send_proto(&reply).await {
                                    (on_log)(format!("发送 LocalAddr 失败: {}", e));
                                }
                            }
                        });
                    }
                    Some(rendezvous_message::Union::PunchHole(ph)) => {
                        let host_id = shared.lock().unwrap().host_id.clone();
                        let relay_server = if ph.relay_server.trim().is_empty() {
                            if server.relay_server.trim().is_empty() {
                                server.id_server.clone()
                            } else {
                                server.relay_server.clone()
                            }
                        } else {
                            ph.relay_server.clone()
                        };
                        let hbbs_tcp_addr = hbbs_addr;
                        let on_log = callbacks.on_log.clone();
                        tokio::spawn(async move {
                            let reply = RendezvousMessage {
                                union: Some(rendezvous_message::Union::PunchHoleSent(PunchHoleSent {
                                    socket_addr: ph.socket_addr,
                                    id: host_id,
                                    relay_server,
                                    nat_type: NatType::Asymmetric as i32,
                                    version: "1.5.5".to_string(),
                                    upnp_port: 0,
                                    socket_addr_v6: Vec::new(),
                                })),
                            };
                            if let Err(e) = send_hbbs_tcp_msg(hbbs_tcp_addr, &reply).await {
                                (on_log)(format!("发送 PunchHoleSent 失败: {}", e));
                            }
                        });
                    }
                    Some(rendezvous_message::Union::RequestRelay(rr)) => {
                        let host_id = shared.lock().unwrap().host_id.clone();
                        let relay_host = if rr.relay_server.trim().is_empty() {
                            if server.relay_server.trim().is_empty() {
                                server.id_server.clone()
                            } else {
                                server.relay_server.clone()
                            }
                        } else {
                            rr.relay_server.clone()
                        };

                        // 1. Reply RelayResponse to hbbs over TCP 21116 so controller gets notified immediately
                        let hbbs_tcp_addr = hbbs_addr;
                        let reply = RendezvousMessage {
                            union: Some(rendezvous_message::Union::RelayResponse(RelayResponse {
                                socket_addr: rr.socket_addr,
                                uuid: rr.uuid.clone(),
                                relay_server: relay_host.clone(),
                                union: Some(relay_response::Union::Id(host_id.clone())),
                                refuse_reason: String::new(),
                                version: "1.5.5".to_string(),
                                feedback: 0,
                            })),
                        };
                        let span = crate::diagnostics::Span::new("host");
                        span.relay(&rr.uuid);
                        let response = span.clone();
                        let on_log_rr = callbacks.on_log.clone();
                        tokio::spawn(async move {
                            if let Err(e) = send_hbbs_tcp_msg(hbbs_tcp_addr, &reply).await {
                                response.error("signal_reply_error",&e);
                                (on_log_rr)(format!("发送 RelayResponse 失败: {}", e));
                            }
                        });

                        // 2. Spawn relay TCP handler to hbbr
                        let server_c = server.clone();
                        let shared_c = shared.clone();
                        let uuid_c = rr.uuid.clone();
                        let cancel_c = cancel.clone();
                        let session_callbacks = callbacks.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_incoming_relay(
                                &span,
                                server_c,
                                relay_host,
                                uuid_c,
                                shared_c,
                                cancel_c,
                                &session_callbacks,
                            )
                            .await
                            {
                                span.error("setup_error",&e);
                                (session_callbacks.on_log)(format!("被控会话结束: {}", e));
                            }
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(())
}

async fn send_hbbs_tcp_msg(hbbs_addr: SocketAddr, msg: &RendezvousMessage) -> Result<()> {
    let tcp = timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(hbbs_addr))
        .await
        .map_err(|_| anyhow!("连接信令 TCP {} 超时", hbbs_addr))??;
    let mut s = FramedPeerStream::new(tcp);
    s.send_proto(msg).await?;
    Ok(())
}

async fn send_register_peer(
    udp: &UdpSocket,
    hbbs_addr: SocketAddr,
    shared: &Arc<Mutex<HostRuntimeState>>,
) -> Result<()> {
    let host_id = shared.lock().unwrap().host_id.clone();
    let msg = RendezvousMessage {
        union: Some(rendezvous_message::Union::RegisterPeer(RegisterPeer {
            id: host_id,
            serial: 0,
        })),
    };
    udp.send_to(&msg.encode_to_vec(), hbbs_addr).await?;
    Ok(())
}

async fn send_register_pk(
    udp: &UdpSocket,
    hbbs_addr: SocketAddr,
    shared: &Arc<Mutex<HostRuntimeState>>,
) -> Result<()> {
    let (host_id, host_uuid, host_pk) = {
        let g = shared.lock().unwrap();
        (g.host_id.clone(), g.host_uuid.clone(), g.host_pk.to_vec())
    };
    let msg = RendezvousMessage {
        union: Some(rendezvous_message::Union::RegisterPk(RegisterPk {
            id: host_id,
            uuid: host_uuid,
            pk: host_pk,
            old_id: String::new(),
            no_register_device: false,
        })),
    };
    udp.send_to(&msg.encode_to_vec(), hbbs_addr).await?;
    Ok(())
}

async fn handle_incoming_relay(
    span: &crate::diagnostics::Span,
    server: ServerConfig,
    relay_host: String,
    uuid: String,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: &HostCallbacks,
) -> Result<()> {
    let HostCallbacks {
        on_log,
        on_paired,
        on_session_change,
        ..
    } = callbacks;
    let (host_id, host_sk, hostname) = {
        let g = shared.lock().unwrap();
        (g.host_id.clone(), g.host_sk, g.hostname.clone())
    };

    span.mark("relay_connect");
    // Connect to hbbr relay
    let relay_addr = ensure_port(&relay_host, RELAY_PORT);
    let tcp = timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(&relay_addr))
        .await
        .map_err(|_| {
            span.mark("relay_timeout");
            anyhow!("连接中继 {} 超时", relay_addr)
        })??;
    span.mark("relay_connected");
    let mut stream = FramedPeerStream::new(tcp);

    stream
        .send_proto(&RendezvousMessage {
            union: Some(rendezvous_message::Union::RequestRelay(RequestRelay {
                id: host_id,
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

    handle_peer_stream_direct(span, stream, shared, cancel, callbacks, false).await
}

pub async fn handle_peer_tcp_direct(
    span: &crate::diagnostics::Span,
    tcp: TcpStream,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: &HostCallbacks,
) -> Result<()> {
    handle_peer_stream_direct(span, FramedPeerStream::new(tcp), shared, cancel, callbacks, true).await
}

async fn handle_peer_stream_direct(
    span: &crate::diagnostics::Span,
    mut stream: FramedPeerStream,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: &HostCallbacks,
    is_lan_direct: bool,
) -> Result<()> {
    let HostCallbacks {
        on_log,
        on_paired,
        on_session_change,
        ..
    } = callbacks;
    let (host_id, host_sk, hostname) = {
        let g = shared.lock().unwrap();
        (g.host_id.clone(), g.host_sk, g.hostname.clone())
    };

    span.mark("handshake");
    // 1. Peer encryption handshake (Host sends SignedId, Controller replies PublicKey)
    let (eph_sk, eph_pk) = generate_x25519_keypair();
    let id_pk_bytes = IdPk {
        id: host_id.clone(),
        pk: eph_pk.to_vec(),
        dtls_fingerprint: String::new(),
        kx_version: KX_VERSION_LATEST,
    }
    .encode_to_vec();
    let signed_id_bytes = sign_ed25519_attached(&id_pk_bytes, &host_sk);

    stream
        .send_proto(&Message {
            union: Some(message::Union::SignedId(SignedId {
                id: signed_id_bytes,
            })),
        })
        .await?;

    let pk_msg = stream
        .recv_proto::<Message>(HANDSHAKE_TIMEOUT)
        .await?
        .ok_or_else(|| {
            span.mark("setup_peer_eof");
            anyhow!("主控端在密钥交换阶段断开")
        })?;
    let pubkey = match pk_msg.union {
        Some(message::Union::PublicKey(pk)) => pk,
        _ => bail!("主控端未发送 PublicKey"),
    };

    let sym_key =
        open_symmetric_key_msg(&pubkey.symmetric_value, &pubkey.asymmetric_value, &eph_sk)?;
    let picked = kx_version_for(pubkey.kx_version);
    if picked == 0 {
        stream.set_encrypt_v0(sym_key);
    } else {
        stream.set_encrypt_split(
            sym_key,
            false,
            &KxTranscript {
                initiator_pk: &pubkey.asymmetric_value,
                responder_pk: &eph_pk,
                advertised: KX_VERSION_LATEST,
                picked,
            },
        )?;
    }

    // 2. Send Hash challenge
    let salt = format!("{:016x}", rand::random::<u64>());
    let challenge = format!(
        "{:016x}{:016x}",
        rand::random::<u64>(),
        rand::random::<u64>()
    );
    stream
        .send_proto(&Message {
            union: Some(message::Union::Hash(Hash {
                salt: salt.clone(),
                challenge: challenge.clone(),
            })),
        })
        .await?;

    // 3. Receive LoginRequest
    span.mark("await_login");
    let login_msg = stream
        .recv_proto::<Message>(HANDSHAKE_TIMEOUT)
        .await?
        .ok_or_else(|| {
            span.mark("setup_peer_eof");
            anyhow!("主控端在登录阶段断开")
        })?;
    let login = match login_msg.union {
        Some(message::Union::LoginRequest(lr)) => lr,
        _ => bail!("未收到 LoginRequest"),
    };

    let pf = match login.union {
        Some(login_request::Union::PortForward(pf)) => pf,
        _ => {
            send_login_error(&mut stream, "QuickDesk 被控端仅支持加密端口转发与配对").await?;
            bail!("不支持非 PortForward 请求");
        }
    };

    // Branch A: 6-digit Pairing Request
    if pf.host == PAIR_SPECIAL_HOST {
        if login.hwid.len() != 32 {
            send_login_error(&mut stream, "主控端公钥无效").await?;
            bail!("配对请求缺少 32 字节公钥");
        }
        let mut client_pk_arr = [0u8; 32];
        client_pk_arr.copy_from_slice(&login.hwid);

        let pair_ok = {
            let mut g = shared.lock().unwrap();
            if let Some((code, _)) = g.current_valid_pair_code() {
                let expected = hash_password(&code, &salt, &challenge);
                if login.password == expected {
                    g.active_pair_code = None; // one-time code consumed
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };

        if !pair_ok {
            send_login_error(&mut stream, "配对码错误或已过期").await?;
            (on_log)("拒绝了一次无效或过期的配对尝试".to_string());
            return Ok(());
        }

        let client_pk_b64 = BASE64.encode(client_pk_arr);
        let tc = TrustedClient {
            client_id: login.my_id.clone(),
            name: if login.my_name.trim().is_empty() {
                "主控设备".to_string()
            } else {
                login.my_name.clone()
            },
            public_key: client_pk_b64,
        };
        {
            let mut g = shared.lock().unwrap();
            g.trusted_clients.retain(|c| c.public_key != tc.public_key);
            g.trusted_clients.push(tc.clone());
        }
        (on_paired)(tc.clone());
        (on_log)(format!("配对成功：已信任设备「{}」", tc.name));

        send_peer_info(&mut stream, &hostname).await?;
        return Ok(());
    }

    // Branch B: PortForward Authentication (Trusted Ed25519 signature OR optional fallback password)
    let (auth_ok, client_label, allowed_ports) = {
        let g = shared.lock().unwrap();
        let mut ok = false;
        let mut label = login.my_name.clone();

        if login.hwid.len() == 32 && login.password.len() == 64 {
            let mut client_pk_arr = [0u8; 32];
            client_pk_arr.copy_from_slice(&login.hwid);
            let b64 = BASE64.encode(client_pk_arr);
            if let Some(tc) = g.trusted_clients.iter().find(|c| c.public_key == b64) {
                if verify_ed25519_detached(challenge.as_bytes(), &login.password, &client_pk_arr)
                    .is_ok()
                {
                    ok = true;
                    label = tc.name.clone();
                }
            }
        }

        if !ok && pf.host != SHARE_HOST && !g.fallback_password.is_empty() {
            let expected = hash_password(&g.fallback_password, &salt, &challenge);
            if login.password == expected {
                ok = true;
            }
        }

        (ok, label, g.allowed_ports.clone())
    };

    if !auth_ok {
        span.mark("auth_rejected");
        send_login_error(&mut stream, "未配对或认证失败（请先使用 6 位配对码配对）").await?;
        (on_log)("拒绝了一次未授权的连接请求".to_string());
        return Ok(());
    }

    span.mark("authenticated");
    #[cfg(windows)]
    if pf.host == SHARE_HOST && matches!(pf.port,0|1) {
        if !allowed_ports.is_empty() && !allowed_ports.contains(&3389) {
            return send_login_error(&mut stream, "被控端未允许 RDP").await;
        }
        send_peer_info(&mut stream, &hostname).await?;
        if pf.port == 1 {
            return crate::sharing::takeover::reply(stream, &login.hwid).await;
        }
        return tokio::select! {
            _ = cancel.cancelled() => Ok(()),
            result = crate::sharing::host(stream, client_label, callbacks, span, &login.hwid) => result,
        };
    }
    #[cfg(windows)]
    if pf.host == MAC_HOST {
        let requested_display = parse_requested_size(&login.my_platform);
        return tokio::select! {
            _ = cancel.cancelled() => Ok(()),
            result = crate::win_quickview_host::handle_session(
                stream,
                &hostname,
                client_label,
                pf.port,
                is_lan_direct,
                requested_display,
                callbacks,
                span,
                cancel.clone(),
            ) => result,
        };
    }
    #[cfg(target_os = "macos")]
    if pf.host == MAC_HOST {
        return tokio::select! {
            _ = cancel.cancelled() => Ok(()),
            result = crate::mac_host::handle_session(
                stream,
                &hostname,
                client_label,
                pf.port,
                is_lan_direct,
                callbacks,
                span,
                cancel.clone(),
            ) => result,
        };
    }
    #[cfg(target_os = "linux")]
    if pf.host == MAC_HOST {
        return tokio::select! {
            _ = cancel.cancelled() => Ok(()),
            result = crate::linux_host::handle_session(
                stream,
                &hostname,
                client_label,
                pf.port,
                is_lan_direct,
                callbacks,
                span,
                cancel.clone(),
            ) => result,
        };
    }
    let target_host = if pf.host.trim().is_empty() || pf.host == "localhost" {
        "127.0.0.1"
    } else {
        pf.host.trim()
    };
    if target_host != "127.0.0.1" {
        send_login_error(&mut stream, "仅允许转发到被控本机 127.0.0.1").await?;
        bail!("拒绝转发到非本机地址 {}", target_host);
    }
    if !allowed_ports.is_empty() && !allowed_ports.contains(&pf.port) {
        send_login_error(&mut stream, &format!("端口 {} 不在被控端白名单中", pf.port)).await?;
        bail!("端口 {} 不在白名单中", pf.port);
    }

    span.event("target_connect", &[("rdp", (pf.port == 3389) as i64)]);
    let mut local_target = match timeout(
        Duration::from_secs(5),
        TcpStream::connect(format!("127.0.0.1:{}", pf.port)),
    )
    .await
    {
        Ok(Ok(s)) => {
            span.mark("target_connected");
            let _ = s.set_nodelay(true);
            s
        }
        failure => {
            match failure {
                Ok(Err(ref e)) => span.io("target_connect_error", e),
                Err(_) => span.mark("target_timeout"),
                _ => unreachable!(),
            }
            send_login_error(
                &mut stream,
                &format!("无法连接本机端口 {}（请确认对应服务已启动）", pf.port),
            )
            .await?;
            bail!("连接本机端口 {} 失败", pf.port);
        }
    };

    send_peer_info(&mut stream, &hostname).await?;
    stream.set_raw();
    let (mut remote_tcp, leftover) = stream.into_raw_parts();
    if !leftover.is_empty() {
        span.event("prefetched", &[("bytes", leftover.len() as i64)]);
        local_target
            .write_all(&leftover)
            .await
            .inspect_err(|e| span.io("local_write_error", e))?;
    }

    (on_log)(format!("已放行「{}」→ 本机端口 {}", client_label, pf.port));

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
    let started_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (on_session_change)(
        sid,
        Some(HostSessionInfo {
            session_id: sid,
            client_name: client_label.clone(),
            port: pf.port,
            started_ts,
        }),
    );
    let _session_guard = SessionGuard {
        session_id: sid,
        cb: on_session_change.clone(),
    };

    super::forward::copy(&mut local_target, &mut remote_tcp, &cancel, span).await;

    Ok(())
}

pub(crate) fn parse_requested_size(platform: &str) -> Option<(u32, u32, Option<u32>)> {
    for seg in platform.split(';').skip(1) {
        let (wh_part, scale_part) = match seg.trim().split_once('@') {
            Some((wh, s)) => (wh.trim(), Some(s.trim())),
            None => (seg.trim(), None),
        };
        if let Some((ws, hs)) = wh_part.split_once('x') {
            if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                if (640..=7680).contains(&w) && (480..=4320).contains(&h) {
                    let scale = scale_part
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|s| (100..=500).contains(s));
                    return Some((w & !1, h & !1, scale));
                }
            }
        }
    }
    None
}

pub(crate) async fn send_login_error(stream: &mut FramedPeerStream, msg: &str) -> Result<()> {
    stream
        .send_proto(&Message {
            union: Some(message::Union::LoginResponse(LoginResponse {
                union: Some(login_response::Union::Error(msg.to_string())),
            })),
        })
        .await
}

pub(crate) async fn send_peer_info(stream: &mut FramedPeerStream, hostname: &str) -> Result<()> {
    let platform = if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        "Windows"
    };
    stream
        .send_proto(&Message {
            union: Some(message::Union::LoginResponse(LoginResponse {
                union: Some(login_response::Union::PeerInfo(PeerInfo {
                    username: String::new(),
                    hostname: hostname.to_string(),
                    platform: platform.to_string(),
                    version: "quickdesk-2.0".to_string(),
                })),
            })),
        })
        .await
}

pub fn make_host_runtime_state(
    host_id: String,
    host_uuid: Vec<u8>,
    host_sk: [u8; 32],
    hostname: String,
    allowed_ports: Vec<i32>,
    fallback_password: String,
    trusted_clients: Vec<TrustedClient>,
) -> HostRuntimeState {
    let host_pk = ed25519_pubkey_from_secret(&host_sk);
    HostRuntimeState {
        host_id,
        host_uuid,
        host_sk,
        host_pk,
        hostname,
        allowed_ports,
        fallback_password,
        trusted_clients,
        active_pair_code: None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_requested_size;

    #[test]
    fn parse_requested_size_validates_and_rounds_even() {
        assert_eq!(parse_requested_size("Windows"), None);
        assert_eq!(
            parse_requested_size("Windows;2560x1440"),
            Some((2560, 1440, None))
        );
        assert_eq!(
            parse_requested_size("Windows;2560x1440@125"),
            Some((2560, 1440, Some(125)))
        );
        assert_eq!(
            parse_requested_size("Windows;2561x1441@150"),
            Some((2560, 1440, Some(150)))
        );
        assert_eq!(
            parse_requested_size("Windows;2560x1440@50"),
            Some((2560, 1440, None))
        );
        assert_eq!(parse_requested_size("Windows;320x240"), None);
        assert_eq!(parse_requested_size("Windows;9000x1440"), None);
        assert_eq!(
            parse_requested_size("Windows;foo;1920x1080"),
            Some((1920, 1080, None))
        );
    }
}
