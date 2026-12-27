//! 无界面被控入口，沿用桌面应用的配置与协议。
use crate::config::{decode_key_32, get_computer_name, load_config, save_config};
use crate::protocol::host::{make_host_runtime_state, HostCallbacks};
use crate::protocol::registration::maintain;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) fn run_headless_agent(args: &[String]) -> i32 {
    let pair_token_file = args
        .windows(2)
        .find(|w| w[0] == "--pair-token-file")
        .map(|w| w[1].clone());

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(async {
        let cfg = load_config();
        let Ok(host_sk) = decode_key_32(&cfg.host.host_sk_b64) else {
            return 1;
        };
        let host_uuid = Uuid::parse_str(&cfg.host.host_uuid)
            .map(|u| u.as_bytes().to_vec())
            .unwrap_or_else(|_| Uuid::new_v4().as_bytes().to_vec());
        let mut state = make_host_runtime_state(
            cfg.host.host_id.clone(),
            host_uuid,
            host_sk,
            get_computer_name(),
            cfg.host.allowed_ports.clone(),
            cfg.host.fallback_password.clone(),
            cfg.host.trusted_clients.clone(),
        );
        if let Some(ref pfile) = pair_token_file {
            let code = state.generate_pairing_code(300);
            let token = format!("QD-{}-{}", cfg.host.host_id, code);
            let _ = std::fs::write(pfile, format!("{}\n", token));
        }
        let shared = Arc::new(Mutex::new(state));

        let cfg_arc = Arc::new(Mutex::new(cfg.clone()));
        let cancel = CancellationToken::new();

        let shared_sync = shared.clone();
        let cfg_sync = cfg_arc.clone();
        let cancel_sync = cancel.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = cancel_sync.cancelled() => break,
                    _ = ticker.tick() => {
                        let fresh = load_config();
                        {
                            let mut s = shared_sync.lock().unwrap();
                            s.trusted_clients = fresh.host.trusted_clients.clone();
                            s.allowed_ports = fresh.host.allowed_ports.clone();
                            s.fallback_password = fresh.host.fallback_password.clone();
                        }
                        *cfg_sync.lock().unwrap() = fresh;
                    }
                }
            }
        });

        let cfg_pair = cfg_arc.clone();
        maintain(
            move || cfg_arc.lock().unwrap().server.clone(),
            shared.clone(),
            cancel.clone(),
            HostCallbacks {
                on_status: Arc::new(|_, _| {}),
                on_paired: Arc::new(move |tc| {
                    let mut g = cfg_pair.lock().unwrap();
                    g.host
                        .trusted_clients
                        .retain(|c| c.public_key != tc.public_key);
                    g.host.trusted_clients.push(tc);
                    let _ = save_config(&g);
                }),
                on_log: Arc::new(|_| {}),
                on_session_change: Arc::new(|_, _| {}),
            },
        )
        .await;
        0
    })
}
