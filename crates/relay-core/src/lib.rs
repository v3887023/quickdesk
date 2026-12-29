//! Portable entry points for the same tunnel implementation used by desktop QuickDesk.
#[allow(dead_code)]
#[path = "../../../src/diagnostics.rs"]
mod diagnostics;
pub mod invitation;
#[cfg(target_os = "macos")]
pub(crate) mod mac_host;
#[cfg(target_os = "linux")]
pub(crate) mod linux_host;
pub fn set_mac_default_bitrate_kbps(kbps: i32) {
    #[cfg(target_os = "macos")]
    mac_host::set_default_bitrate_kbps(kbps);
    #[cfg(not(target_os = "macos"))]
    let _ = kbps;
}
pub fn set_linux_default_bitrate_kbps(kbps: i32) {
    #[cfg(target_os = "linux")]
    linux_host::set_default_bitrate_kbps(kbps);
    #[cfg(not(target_os = "linux"))]
    let _ = kbps;
}
#[cfg(target_os = "macos")]
pub use mac_host::run_lan_direct_server;
#[cfg(target_os = "linux")]
pub use linux_host::run_lan_direct_server;
#[allow(dead_code)]
#[path = "../../../src/protocol/mod.rs"]
mod protocol;

mod edition {
    pub const NAME: &str = "QuickDesk Relay Lab";
}
mod config {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Serialize, Deserialize, Default)]
    pub struct ServerConfig {
        #[serde(default)]
        pub id_server: String,
        #[serde(default)]
        pub relay_server: String,
        #[serde(default)]
        pub key: String,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct TrustedClient {
        pub client_id: String,
        pub name: String,
        pub public_key: String,
    }
}

pub use config::{ServerConfig, TrustedClient};
pub use protocol::crypto::{ed25519_pubkey_from_secret, generate_ed25519_keypair};
pub use protocol::host::{
    make_host_runtime_state, HostCallbacks, HostRuntimeState, HostSessionInfo,
};
pub use protocol::registration::maintain as maintain_host_agent;

#[cfg(windows)]
mod sharing {
    use anyhow::{bail, Result};
    use crate::diagnostics::Span;
    use crate::protocol::{host::HostCallbacks, tunnel::FramedPeerStream};

    pub mod takeover {
        use super::*;
        pub async fn reply(_stream: FramedPeerStream, _client_id: &[u8]) -> Result<()> {
            bail!("sharing takeover is unavailable in quickdesk-relay-core")
        }
    }

    pub async fn host(
        _stream: FramedPeerStream,
        _client_label: String,
        _callbacks: &HostCallbacks,
        _span: &Span,
        _client_id: &[u8],
    ) -> Result<()> {
        bail!("desktop sharing is unavailable in quickdesk-relay-core")
    }
}

#[cfg(windows)]
mod win_quickview_host {
    use anyhow::{bail, Result};
    use crate::diagnostics::Span;
    use crate::protocol::{host::HostCallbacks, tunnel::FramedPeerStream};

    pub async fn handle_session(
        _stream: FramedPeerStream,
        _hostname: &str,
        _client_label: String,
        _requested_bitrate_kbps: i32,
        _is_lan_direct: bool,
        _requested_display: Option<(u32, u32, Option<u32>)>,
        _callbacks: &HostCallbacks,
        _span: &Span,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        bail!("win_quickview_host is unavailable in quickdesk-relay-core")
    }
}

use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use diagnostics::Span;
use protocol::{
    tunnel::{
        bridge_encrypted_tcp_with_stats, login_mac_stream, start_local_forwarder, BridgeTraffic,
        ForwardEvent, PeerAuth,
    },
};
use serde::{Deserialize, Serialize};
use std::sync::{atomic::Ordering, Arc, Mutex};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub struct ControllerProfile {
    pub server: ServerConfig,
    pub client_id: String,
    pub client_key: String,
    pub peer_id: String,
    pub peer_key: String,
}

#[derive(Serialize)]
pub struct ClientIdentity {
    pub client_id: String,
    pub client_key: String,
}

#[derive(Serialize)]
pub struct PairResult {
    pub peer_id: String,
    pub hostname: String,
    pub platform: String,
    pub peer_key: String,
}

pub fn generate_client_identity() -> ClientIdentity {
    let (client_key, _) = generate_ed25519_keypair();
    ClientIdentity {
        client_id: format!("qd-android-{:08x}", rand::random::<u32>()),
        client_key: STANDARD.encode(client_key),
    }
}

pub fn pair_device(
    server: ServerConfig,
    client_id: &str,
    client_name: &str,
    client_key_b64: &str,
    peer_id: &str,
    pair_code: &str,
    force_relay: bool,
) -> Result<PairResult> {
    validate_server(&server)?;
    let client_sk = key(client_key_b64)?;
    let ps = Runtime::new()
        .context("启动配对线程")?
        .block_on(protocol::tunnel::pair_with_host(
            &server,
            client_id,
            client_name,
            client_sk,
            peer_id,
            pair_code,
            force_relay,
        ))?;
    Ok(PairResult {
        peer_id: ps.peer_id,
        hostname: ps.hostname,
        platform: ps.platform,
        peer_key: ps.peer_pk_b64,
    })
}

pub fn query_online(
    server: ServerConfig,
    client_id: &str,
    peer_ids: &[String],
) -> Result<std::collections::HashMap<String, bool>> {
    ensure!(!server.id_server.trim().is_empty(), "缺少 ID 服务器地址");
    Runtime::new()
        .context("启动状态查询线程")?
        .block_on(protocol::tunnel::query_online_states(
            &server, client_id, peer_ids,
        ))
}

#[derive(Serialize, Deserialize)]
pub struct LabHost {
    server: ServerConfig,
    id: String,
    uuid: UuidValue,
    key: String,
    trusted: TrustedClient,
}

type UuidValue = [u8; 16];

pub fn provision(server: ServerConfig) -> Result<(LabHost, ControllerProfile)> {
    validate_server(&server)?;
    let (host_key, host_public) = generate_ed25519_keypair();
    let (client_key, client_public) = generate_ed25519_keypair();
    let id = rand::random::<u32>() % 900_000_000 + 100_000_000;
    let client_id = format!("qd-android-{:08x}", rand::random::<u32>());
    let profile = ControllerProfile {
        server: server.clone(),
        client_id: client_id.clone(),
        client_key: STANDARD.encode(client_key),
        peer_id: id.to_string(),
        peer_key: STANDARD.encode(host_public),
    };
    let host = LabHost {
        server,
        id: id.to_string(),
        uuid: *Uuid::new_v4().as_bytes(),
        key: STANDARD.encode(host_key),
        trusted: TrustedClient {
            client_id,
            name: "QuickDesk Android".into(),
            public_key: STANDARD.encode(client_public),
        },
    };
    Ok((host, profile))
}

fn key(value: &str) -> Result<[u8; 32]> {
    STANDARD
        .decode(value)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("无效的设备密钥"))
}

fn validate_server(server: &ServerConfig) -> Result<()> {
    ensure!(
        !server.id_server.is_empty() && !server.relay_server.is_empty(),
        "缺少中继服务器配置"
    );
    key(&server.key)?;
    Ok(())
}

pub struct RelaySession {
    runtime: Option<Runtime>,
    cancel: CancellationToken,
    pub port: u16,
}

impl RelaySession {
    pub fn open(
        profile: ControllerProfile,
        status: impl Fn(String) + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::open_port(profile, 3389, status)
    }

    fn open_port(
        profile: ControllerProfile,
        target_port: u16,
        status: impl Fn(String) + Send + Sync + 'static,
    ) -> Result<Self> {
        validate_server(&profile.server)?;
        let auth = PeerAuth::TrustedKey {
            client_sk: key(&profile.client_key)?,
            client_name: "QuickDesk Android".into(),
            expected_peer_pk: Some(key(&profile.peer_key)?),
        };
        let runtime = Runtime::new().context("启动中继线程")?;
        let cancel = CancellationToken::new();
        let port = runtime.block_on(start_local_forwarder(
            profile.server,
            profile.client_id,
            profile.peer_id,
            auth,
            "127.0.0.1".into(),
            i32::from(target_port),
            "127.0.0.1".into(),
            0,
            true,
            cancel.clone(),
            move |event| match event {
                ForwardEvent::Connected(mode) => status(format!("中继已接通 · {mode}")),
                ForwardEvent::Failed { message, .. } => status(message),
            },
        ))?;
        Ok(Self {
            runtime: Some(runtime),
            cancel,
            port,
        })
    }
}

impl Drop for RelaySession {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

pub struct QuickViewSession {
    runtime: Option<Runtime>,
    cancel: CancellationToken,
    pub port: u16,
    pub mode: String,
    traffic: Arc<BridgeTraffic>,
}

impl QuickViewSession {
    pub fn open(
        profile: ControllerProfile,
        bitrate_kbps: i32,
        req_display: Option<(u32, u32, Option<u32>)>,
        status: impl Fn(String) + Send + Sync + 'static,
    ) -> Result<Self> {
        validate_server(&profile.server)?;
        let auth = PeerAuth::TrustedKey {
            client_sk: key(&profile.client_key)?,
            client_name: "QuickDesk Android".into(),
            expected_peer_pk: Some(key(&profile.peer_key)?),
        };
        let runtime = Runtime::new().context("启动 QuickView 线程")?;
        let cancel = CancellationToken::new();
        let traffic = Arc::new(BridgeTraffic::default());
        let span = Span::new("android_quickview");

        let (port, mode_label) = runtime.block_on(async {
            let (peer_stream, mode_label) = login_mac_stream(
                &span,
                &profile.server,
                &profile.client_id,
                &profile.peer_id,
                &auth,
                bitrate_kbps,
                req_display,
                false,
            )
            .await?;
            status(format!("已连接 · {mode_label}"));

            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = listener.local_addr()?.port();
            let cancel_c = cancel.clone();
            let traffic_c = Arc::clone(&traffic);
            tokio::spawn(async move {
                let accept_res = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    listener.accept(),
                )
                .await;
                if let Ok(Ok((local_tcp, _))) = accept_res {
                    let _ = local_tcp.set_nodelay(true);
                    let _ = bridge_encrypted_tcp_with_stats(
                        peer_stream,
                        local_tcp,
                        cancel_c,
                        Some(traffic_c),
                    )
                    .await;
                }
            });
            Ok::<_, anyhow::Error>((port, mode_label))
        })?;

        Ok(Self {
            runtime: Some(runtime),
            cancel,
            port,
            mode: mode_label.to_string(),
            traffic,
        })
    }

    pub fn traffic_bytes(&self) -> (u64, u64) {
        (
            self.traffic.rx_bytes.load(Ordering::Relaxed),
            self.traffic.tx_bytes.load(Ordering::Relaxed),
        )
    }
}

impl Drop for QuickViewSession {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

pub fn serve(host: LabHost, lifetime: std::time::Duration) -> Result<()> {
    Runtime::new()?.block_on(async move {
        let cancel = CancellationToken::new();
        let deadline = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(lifetime).await;
            deadline.cancel();
        });
        run_host(host, 3389, cancel).await
    })
}

async fn run_host(host: LabHost, port: u16, cancel: CancellationToken) -> Result<()> {
    validate_server(&host.server)?;
    let shared = Arc::new(Mutex::new(make_host_runtime_state(
        host.id,
        host.uuid.to_vec(),
        key(&host.key)?,
        "QuickDesk-Win11-Test".into(),
        vec![i32::from(port)],
        String::new(),
        vec![host.trusted],
    )));
    protocol::registration::maintain(
        move || host.server.clone(),
        shared,
        cancel,
        HostCallbacks {
            on_status: Arc::new(|online, _| eprintln!("relay-host online={online}")),
            on_paired: Arc::new(|_| {}),
            on_log: Arc::new(|_| {}),
            on_session_change: Arc::new(|_, session| {
                eprintln!("relay-host session={}", session.is_some())
            }),
        },
    )
    .await;
    Ok(())
}
