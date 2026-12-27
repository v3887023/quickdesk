//! 在线检查、配对和端到端诊断。无界面被控入口单独放在 agent.rs。
use crate::config;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::config::{
    decode_key_32, default_host_id, import_from_local_rustdesk, load_config, save_config,
};
use crate::protocol::crypto::generate_ed25519_keypair;
use crate::protocol::host::{make_host_runtime_state, run_host_agent, HostCallbacks};
use crate::protocol::tunnel::{
    connect_port_forward, pair_with_host, query_online_states, PeerAuth,
};

pub(crate) fn run_check_online_cli() -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let arg_id = std::env::args()
        .skip_while(|a| a != "--check-online")
        .nth(1);
    let res = rt.block_on(async {
        let cfg = load_config();
        let (server, maybe_local_id) = match import_from_local_rustdesk() {
            Ok((s, id)) => (s, id),
            Err(_) => (cfg.server.clone(), None),
        };
        if server.id_server.trim().is_empty() {
            anyhow::bail!("No server config found in quickdesk.json or local RustDesk config");
        }
        let target_id = arg_id
            .or(maybe_local_id)
            .or_else(|| cfg.devices.first().map(|d| d.peer_id.clone()))
            .ok_or_else(|| anyhow::anyhow!("No peer ID available for online smoke test"))?;
        let states =
            query_online_states(&server, &cfg.my_id, std::slice::from_ref(&target_id)).await?;
        let online = *states.get(&target_id).unwrap_or(&false);
        Ok::<_, anyhow::Error>(serde_json::json!({
            "server": server.id_server,
            "queried_id_suffix": target_id.chars().rev().take(3).collect::<String>().chars().rev().collect::<String>(),
            "online": online
        }))
    });

    match res {
        Ok(val) => {
            println!("{}", serde_json::to_string_pretty(&val).unwrap());
            0
        }
        Err(e) => {
            eprintln!("check-online failed: {}", e);
            1
        }
    }
}

/// Live end-to-end test over the real hbbs/hbbr server.
pub(crate) fn run_self_test_e2e() -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let res = rt.block_on(async {
        let cfg = load_config();
        let server = match import_from_local_rustdesk() {
            Ok((s, _)) => s,
            Err(_) => cfg.server.clone(),
        };
        if server.id_server.trim().is_empty() || server.key.trim().is_empty() {
            anyhow::bail!("No server config found for E2E test");
        }

        let echo_listener = TcpListener::bind("127.0.0.1:0").await?;
        let echo_port = echo_listener.local_addr()?.port() as i32;
        tokio::spawn(async move {
            if let Ok((mut s, _)) = echo_listener.accept().await {
                let mut buf = [0u8; 256];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                    let _ = s.flush().await;
                }
            }
        });

        let host_id = default_host_id();
        let (host_sk, _) = generate_ed25519_keypair();
        let mut host_state = make_host_runtime_state(
            host_id.clone(),
            Uuid::new_v4().as_bytes().to_vec(),
            host_sk,
            "QuickDesk-E2E-Host".to_string(),
            vec![echo_port],
            String::new(),
            Vec::new(),
        );
        let pair_code = host_state.generate_pairing_code(120);
        let host_shared = Arc::new(Mutex::new(host_state));
        let cancel = CancellationToken::new();

        let (online_tx, online_rx) = tokio::sync::oneshot::channel::<()>();
        let online_tx = Arc::new(Mutex::new(Some(online_tx)));
        let host_task = tokio::spawn(run_host_agent(
            server.clone(),
            host_shared.clone(),
            cancel.clone(),
            HostCallbacks {
                on_status: Arc::new(move |is_online, _msg| {
                    if is_online {
                        if let Some(tx) = online_tx.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                    }
                }),
                on_paired: Arc::new(|_| {}),
                on_log: Arc::new(|line| {
                    eprintln!("[host] {}", line);
                }),
                on_session_change: Arc::new(|_, _| {}),
            },
        ));

        tokio::time::timeout(Duration::from_secs(10), online_rx)
            .await
            .map_err(|_| anyhow::anyhow!("Host registration timed out"))??;

        let states =
            query_online_states(&server, "qd-e2e-ctrl", std::slice::from_ref(&host_id)).await?;
        let is_online = *states.get(&host_id).unwrap_or(&false);
        if !is_online {
            anyhow::bail!("Host registered but OnlineRequest returned offline");
        }

        let (client_sk, _) = generate_ed25519_keypair();
        let pair_res = pair_with_host(
            &server,
            "qd-e2e-ctrl",
            "QuickDesk-E2E-Client",
            client_sk,
            &host_id,
            &pair_code,
            true,
        )
        .await
        .map_err(|e| anyhow::anyhow!("pair_with_host failed: {:#}", e))?;

        let peer_pk = decode_key_32(&pair_res.peer_pk_b64)?;

        let auth = PeerAuth::TrustedKey {
            client_sk,
            client_name: "QuickDesk-E2E-Client".to_string(),
            expected_peer_pk: Some(peer_pk),
        };
        let (mut tunnel_stream, leftover, mode) = connect_port_forward(
            &crate::diagnostics::Span::new("controller"),
            &server,
            "qd-e2e-ctrl",
            &host_id,
            &auth,
            ("127.0.0.1", echo_port),
            true,
        )
        .await?;

        let payload = b"QUICKDESK_E2E_OK";
        tunnel_stream.write_all(payload).await?;
        tunnel_stream.flush().await?;

        let mut received = leftover;
        let mut tmp = [0u8; 64];
        while received.len() < payload.len() {
            let n = tokio::time::timeout(Duration::from_secs(5), tunnel_stream.read(&mut tmp))
                .await
                .map_err(|_| anyhow::anyhow!("Timed out reading echoed payload"))??;
            if n == 0 {
                break;
            }
            received.extend_from_slice(&tmp[..n]);
        }

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), host_task).await;

        if received != payload {
            anyhow::bail!(
                "Echo mismatch: got {:?}",
                String::from_utf8_lossy(&received)
            );
        }

        Ok::<_, anyhow::Error>(serde_json::json!({
            "server": server.id_server,
            "host_online_check": is_online,
            "paired_hostname": pair_res.hostname,
            "tunnel_mode": mode,
            "echo_verified": true
        }))
    });

    match res {
        Ok(val) => {
            println!("{}", serde_json::to_string_pretty(&val).unwrap());
            0
        }
        Err(e) => {
            eprintln!("E2E self-test failed: {:#}", e);
            1
        }
    }
}

pub(crate) fn run_pair_cli(token: &str) -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let res = rt.block_on(async {
        let mut cfg = load_config();
        let (peer_id, code) = config::parse_pair_token(token)?;
        let client_sk = decode_key_32(&cfg.client_sk_b64)?;
        let pair_res = pair_with_host(
            &cfg.server,
            &cfg.my_id,
            &cfg.client_name,
            client_sk,
            &peer_id,
            &code,
            true,
        )
        .await?;
        let next_port = cfg
            .devices
            .iter()
            .filter_map(|d| {
                if d.local_port >= 13389 {
                    Some(d.local_port)
                } else {
                    None
                }
            })
            .max()
            .map(|p| p + 1)
            .unwrap_or(13389);
        cfg.devices.retain(|d| d.peer_id != pair_res.peer_id);
        let dev = config::DeviceConfig {
            id: format!("dev_{}", rand::random::<u32>()),
            name: pair_res.hostname.clone(),
            os: "windows".to_string(),
            mode: "rdp".to_string(),
            peer_id: pair_res.peer_id.clone(),
            auth_mode: "trusted_key".to_string(),
            peer_pk_b64: pair_res.peer_pk_b64.clone(),
            password: String::new(),
            remote_host: "127.0.0.1".to_string(),
            remote_port: 3389,
            local_port: next_port,
            force_relay: true,
            rdp_preset: "fullscreen_auto".to_string(),
            rdp_client: Default::default(),
            rdp_username: String::new(),
            rdp_domain: String::new(),
            rdp_width: 0,
            rdp_height: 0,
            rdp_fullscreen: true,
            custom_cmd: String::new(),
            pinned: false,
            group: String::new(),
            last_connected_ts: 0,
        };
        cfg.devices.push(dev);
        save_config(&cfg)?;
        Ok::<_, anyhow::Error>(serde_json::json!({
            "paired": true,
            "peer_id": pair_res.peer_id,
            "hostname": pair_res.hostname,
            "local_port": next_port
        }))
    });
    match res {
        Ok(val) => {
            println!("{}", serde_json::to_string_pretty(&val).unwrap());
            0
        }
        Err(e) => {
            eprintln!("Pair failed: {:#}", e);
            1
        }
    }
}
