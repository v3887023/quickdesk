#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("quickdesk-linux-agent is only supported on Linux");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
mod linux_agent {
    use anyhow::{Context, Result};
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    use quickdesk_relay_core::{
        generate_ed25519_keypair, make_host_runtime_state, maintain_host_agent,
        run_lan_direct_server, set_linux_default_bitrate_kbps, HostCallbacks, HostRuntimeState,
        HostSessionInfo, ServerConfig, TrustedClient,
    };
    use serde::{Deserialize, Serialize};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct HostConfigFile {
        server: ServerConfig,
        host_id: String,
        host_sk_b64: String,
        hostname: String,
        #[serde(default = "default_bitrate")]
        bitrate_kbps: i32,
        #[serde(default)]
        trusted_clients: Vec<TrustedClient>,
    }

    fn default_bitrate() -> i32 {
        0
    }

    #[derive(Debug, Serialize)]
    struct StateEvent {
        event: &'static str,
        online: bool,
        status: String,
        host_id: String,
        hostname: String,
        pair_code: Option<String>,
        pair_ttl_secs: u64,
        bitrate_kbps: i32,
        server: ServerConfig,
        trusted_clients: Vec<TrustedClient>,
        active_sessions: Vec<HostSessionInfo>,
    }

    #[derive(Debug, Serialize)]
    struct LogEvent {
        event: &'static str,
        message: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "cmd", rename_all = "snake_case")]
    enum AgentCommand {
        GetState,
        SetServer {
            id_server: String,
            relay_server: String,
            key: String,
        },
        SetBitrate {
            bitrate_kbps: i32,
        },
        GeneratePairCode,
        RevokeClient {
            public_key: String,
        },
        ImportQuickdeskConfig {
            path: String,
        },
        Quit,
    }

    fn default_config_path() -> PathBuf {
        let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
        PathBuf::from(home)
            .join(".config")
            .join("quickdesk")
            .join("host-config.json")
    }

    fn system_hostname() -> String {
        std::fs::read_to_string("/etc/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::process::Command::new("hostname")
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "QuickDesk Linux".to_string())
    }

    fn load_or_create_config(path: &PathBuf) -> Result<HostConfigFile> {
        if path.is_file() {
            let text = std::fs::read_to_string(path)?;
            if let Ok(mut cfg) = serde_json::from_str::<HostConfigFile>(&text) {
                if cfg.bitrate_kbps < 0 {
                    cfg.bitrate_kbps = default_bitrate();
                }
                return Ok(cfg);
            }
        }
        let (sk, _) = generate_ed25519_keypair();
        let cfg = HostConfigFile {
            server: ServerConfig::default(),
            host_id: format!("qd-linux-{:08x}", rand::random::<u32>()),
            host_sk_b64: BASE64.encode(sk),
            hostname: system_hostname(),
            bitrate_kbps: default_bitrate(),
            trusted_clients: Vec::new(),
        };
        save_config(path, &cfg)?;
        Ok(cfg)
    }

    fn save_config(path: &PathBuf, cfg: &HostConfigFile) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(cfg)?;
        std::fs::write(path, json)?;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Ok(())
    }

    fn decode_sk(b64: &str) -> Result<[u8; 32]> {
        let bytes = BASE64.decode(b64.trim()).context("无效的 host_sk_b64")?;
        if bytes.len() != 32 {
            anyhow::bail!("host_sk_b64 长度必须为 32 字节");
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        Ok(out)
    }

    struct AgentState {
        config_path: PathBuf,
        cfg: HostConfigFile,
        shared: Arc<Mutex<HostRuntimeState>>,
        online: bool,
        status: String,
        sessions: HashMap<u64, HostSessionInfo>,
        agent_cancel: Option<CancellationToken>,
    }

    impl AgentState {
        fn emit_state(&mut self) {
            let (pair_code, pair_ttl_secs, trusted_clients, host_id, hostname) = {
                let g = self.shared.lock().unwrap();
                let (code, ttl) = match g.current_valid_pair_code() {
                    Some((c, t)) => (Some(c), t),
                    None => (None, 0),
                };
                (
                    code,
                    ttl,
                    g.trusted_clients.clone(),
                    g.host_id.clone(),
                    g.hostname.clone(),
                )
            };
            let ev = StateEvent {
                event: "state",
                online: self.online,
                status: self.status.clone(),
                host_id,
                hostname,
                pair_code,
                pair_ttl_secs,
                bitrate_kbps: self.cfg.bitrate_kbps,
                server: self.cfg.server.clone(),
                trusted_clients,
                active_sessions: self.sessions.values().cloned().collect(),
            };
            if let Ok(line) = serde_json::to_string(&ev) {
                println!("{line}");
            }
        }
    }

    fn emit_log(msg: impl Into<String>) {
        let ev = LogEvent {
            event: "log",
            message: msg.into(),
        };
        if let Ok(line) = serde_json::to_string(&ev) {
            println!("{line}");
        }
    }

    fn restart_relay_loop(state: &Arc<Mutex<AgentState>>) {
        let (server, shared, prev_cancel) = {
            let mut g = state.lock().unwrap();
            let prev = g.agent_cancel.take();
            if g.cfg.server.id_server.trim().is_empty() || g.cfg.server.key.trim().is_empty() {
                g.online = false;
                g.status = "未配置中继服务器".to_string();
                g.emit_state();
                if let Some(c) = prev {
                    c.cancel();
                }
                return;
            }
            let cancel = CancellationToken::new();
            g.agent_cancel = Some(cancel.clone());
            g.online = false;
            g.status = "正在连接中继...".to_string();
            g.emit_state();
            (g.cfg.server.clone(), g.shared.clone(), (prev, cancel))
        };

        if let Some(old) = prev_cancel.0 {
            old.cancel();
        }
        let cancel = prev_cancel.1;
        let state_status = state.clone();
        let state_paired = state.clone();
        let state_sess = state.clone();

        let callbacks = HostCallbacks {
            on_status: Arc::new(move |online, status| {
                let mut g = state_status.lock().unwrap();
                g.online = online;
                g.status = status;
                g.emit_state();
            }),
            on_paired: Arc::new(move |tc| {
                let mut g = state_paired.lock().unwrap();
                g.cfg
                    .trusted_clients
                    .retain(|c| c.public_key != tc.public_key);
                g.cfg.trusted_clients.push(tc);
                let _ = save_config(&g.config_path, &g.cfg);
                g.emit_state();
            }),
            on_log: Arc::new(|msg| {
                emit_log(msg);
            }),
            on_session_change: Arc::new(move |sid, info| {
                let mut g = state_sess.lock().unwrap();
                if let Some(i) = info {
                    g.sessions.insert(sid, i);
                } else {
                    g.sessions.remove(&sid);
                }
                g.emit_state();
            }),
        };

        tokio::spawn(async move {
            maintain_host_agent(move || server.clone(), shared, cancel, callbacks).await;
        });
    }

    fn socket_path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("agent.sock")
    }

    fn query_unix_socket(sock_path: &Path, cmd: &str) -> Result<String> {
        let mut stream = UnixStream::connect(sock_path).with_context(|| {
            format!(
                "无法连接 QuickDesk Linux Agent 控制口（请确认服务正在运行）: {}",
                sock_path.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
        stream.write_all(format!("{cmd}\n").as_bytes())?;
        stream.flush()?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        let trimmed = line.trim().to_string();
        if trimmed.is_empty() {
            anyhow::bail!("QuickDesk Linux Agent 未返回响应");
        }
        Ok(trimmed)
    }

    fn start_unix_control_server(sock_path: PathBuf, state: Arc<Mutex<AgentState>>) {
        if let Some(parent) = sock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&sock_path);
        let listener = match UnixListener::bind(&sock_path) {
            Ok(l) => l,
            Err(err) => {
                emit_log(format!("绑定本机控制 socket 失败: {err}"));
                return;
            }
        };
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let cmd = line.trim();
                let resp = if cmd == "pair_code" {
                    let mut g = state.lock().unwrap();
                    let code = {
                        let mut s = g.shared.lock().unwrap();
                        s.generate_pairing_code(180)
                    };
                    g.emit_state();
                    let s = g.shared.lock().unwrap();
                    let ttl = s.current_valid_pair_code().map_or(180, |(_, t)| t);
                    serde_json::json!({
                        "host_id": s.host_id,
                        "pair_code": code,
                        "pair_ttl_secs": ttl,
                        "online": g.online,
                        "status": g.status,
                    })
                } else if cmd == "status" {
                    let g = state.lock().unwrap();
                    let s = g.shared.lock().unwrap();
                    let (code, ttl) = match s.current_valid_pair_code() {
                        Some((c, t)) => (Some(c), t),
                        None => (None, 0),
                    };
                    serde_json::json!({
                        "host_id": s.host_id,
                        "pair_code": code,
                        "pair_ttl_secs": ttl,
                        "online": g.online,
                        "status": g.status,
                        "bitrate_kbps": g.cfg.bitrate_kbps,
                        "trusted_count": s.trusted_clients.len(),
                    })
                } else if let Some(rest) = cmd.strip_prefix("set_bitrate ") {
                    if let Ok(kbps) = rest.trim().parse::<i32>() {
                        let normalized = if kbps <= 0 {
                            0
                        } else {
                            kbps.clamp(1000, 40000)
                        };
                        set_linux_default_bitrate_kbps(normalized);
                        let mut g = state.lock().unwrap();
                        g.cfg.bitrate_kbps = normalized;
                        let _ = save_config(&g.config_path, &g.cfg);
                        g.emit_state();
                        serde_json::json!({ "ok": true, "bitrate_kbps": normalized })
                    } else {
                        serde_json::json!({ "error": "invalid_bitrate" })
                    }
                } else {
                    serde_json::json!({ "error": "unknown_command" })
                };
                let _ = writeln!(stream, "{resp}");
                let _ = stream.flush();
            }
        });
    }

    pub fn run() -> Result<()> {
        let mut args = std::env::args().skip(1);
        let mut config_path = default_config_path();
        let mut import_path: Option<String> = None;
        let mut query_cmd: Option<String> = None;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--config" => {
                    if let Some(p) = args.next() {
                        config_path = PathBuf::from(p);
                    }
                }
                "--import-config" => {
                    import_path = args.next();
                }
                "--pair-code" => {
                    query_cmd = Some("pair_code".to_string());
                }
                "--status" => {
                    query_cmd = Some("status".to_string());
                }
                "--set-bitrate" => {
                    if let Some(v) = args.next() {
                        query_cmd = Some(format!("set_bitrate {v}"));
                    }
                }
                _ => {}
            }
        }
        let sock_path = socket_path_for(&config_path);
        if let Some(cmd) = query_cmd {
            let reply = query_unix_socket(&sock_path, &cmd)?;
            println!("{reply}");
            return Ok(());
        }

        let mut cfg = load_or_create_config(&config_path)?;
        if let Some(p) = import_path {
            let raw = std::fs::read_to_string(&p)
                .with_context(|| format!("读取导入配置失败: {p}"))?;
            let val: serde_json::Value = serde_json::from_str(&raw)?;
            let srv = val.get("server").unwrap_or(&val);
            let parsed: ServerConfig = serde_json::from_value(srv.clone())?;
            cfg.server = parsed;
            save_config(&config_path, &cfg)?;
        }

        set_linux_default_bitrate_kbps(cfg.bitrate_kbps);
        let sk = decode_sk(&cfg.host_sk_b64)?;
        let host_uuid = cfg.host_id.as_bytes().to_vec();
        let shared = Arc::new(Mutex::new(make_host_runtime_state(
            cfg.host_id.clone(),
            host_uuid,
            sk,
            cfg.hostname.clone(),
            vec![],
            String::new(),
            cfg.trusted_clients.clone(),
        )));

        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(async move {
            let lan_cancel = CancellationToken::new();
            let state = Arc::new(Mutex::new(AgentState {
                config_path: config_path.clone(),
                cfg,
                shared,
                online: false,
                status: "正在初始化...".to_string(),
                sessions: HashMap::new(),
                agent_cancel: None,
            }));

            {
                let g = state.lock().unwrap();
                let lan_shared = g.shared.clone();
                let state_paired = state.clone();
                let state_sess = state.clone();
                let lan_callbacks = HostCallbacks {
                    on_status: Arc::new(|_, _| {}),
                    on_paired: Arc::new(move |tc| {
                        let mut g = state_paired.lock().unwrap();
                        g.cfg
                            .trusted_clients
                            .retain(|c| c.public_key != tc.public_key);
                        g.cfg.trusted_clients.push(tc);
                        let _ = save_config(&g.config_path, &g.cfg);
                        g.emit_state();
                    }),
                    on_log: Arc::new(|msg| emit_log(msg)),
                    on_session_change: Arc::new(move |sid, info| {
                        let mut g = state_sess.lock().unwrap();
                        if let Some(i) = info {
                            g.sessions.insert(sid, i);
                        } else {
                            g.sessions.remove(&sid);
                        }
                        g.emit_state();
                    }),
                };
                let lan_token = lan_cancel.clone();
                tokio::spawn(async move {
                    run_lan_direct_server(lan_shared, lan_token, lan_callbacks).await;
                });
            }

            restart_relay_loop(&state);
            start_unix_control_server(sock_path.clone(), state.clone());

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            std::thread::spawn(move || {
                let stdin = std::io::stdin();
                for line in stdin.lock().lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });

            loop {
                let Some(line) = rx.recv().await else {
                    // stdin closed (e.g. systemd /dev/null): keep daemon alive
                    std::future::pending::<()>().await;
                    break;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(cmd) = serde_json::from_str::<AgentCommand>(trimmed) else {
                    emit_log(format!("无法识别的控制指令: {trimmed}"));
                    continue;
                };
                match cmd {
                    AgentCommand::GetState => {
                        state.lock().unwrap().emit_state();
                    }
                    AgentCommand::SetServer {
                        id_server,
                        relay_server,
                        key,
                    } => {
                        {
                            let mut g = state.lock().unwrap();
                            g.cfg.server = ServerConfig {
                                id_server: id_server.trim().to_string(),
                                relay_server: relay_server.trim().to_string(),
                                key: key.trim().to_string(),
                            };
                            let _ = save_config(&g.config_path, &g.cfg);
                        }
                        restart_relay_loop(&state);
                    }
                    AgentCommand::SetBitrate { bitrate_kbps } => {
                        let normalized = if bitrate_kbps <= 0 {
                            0
                        } else {
                            bitrate_kbps.clamp(1000, 40000)
                        };
                        set_linux_default_bitrate_kbps(normalized);
                        let mut g = state.lock().unwrap();
                        g.cfg.bitrate_kbps = normalized;
                        let _ = save_config(&g.config_path, &g.cfg);
                        g.emit_state();
                    }
                    AgentCommand::GeneratePairCode => {
                        let mut g = state.lock().unwrap();
                        {
                            let mut s = g.shared.lock().unwrap();
                            s.generate_pairing_code(180);
                        }
                        g.emit_state();
                    }
                    AgentCommand::RevokeClient { public_key } => {
                        let mut g = state.lock().unwrap();
                        g.cfg
                            .trusted_clients
                            .retain(|c| c.public_key != public_key);
                        {
                            let mut s = g.shared.lock().unwrap();
                            s.trusted_clients
                                .retain(|c| c.public_key != public_key);
                        }
                        let _ = save_config(&g.config_path, &g.cfg);
                        g.emit_state();
                    }
                    AgentCommand::ImportQuickdeskConfig { path } => {
                        if let Ok(raw) = std::fs::read_to_string(&path) {
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                                let srv = val.get("server").unwrap_or(&val);
                                if let Ok(parsed) =
                                    serde_json::from_value::<ServerConfig>(srv.clone())
                                {
                                    {
                                        let mut g = state.lock().unwrap();
                                        g.cfg.server = parsed;
                                        let _ = save_config(&g.config_path, &g.cfg);
                                    }
                                    restart_relay_loop(&state);
                                    continue;
                                }
                            }
                        }
                        emit_log("导入中继配置失败：未找到有效的 server 字段");
                    }
                    AgentCommand::Quit => {
                        lan_cancel.cancel();
                        let cancel = state.lock().unwrap().agent_cancel.take();
                        if let Some(c) = cancel {
                            c.cancel();
                        }
                        let _ = std::fs::remove_file(&sock_path);
                        break;
                    }
                }
            }
            let _ = std::fs::remove_file(&sock_path);
            Ok(())
        })
    }
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux_agent::run()
}
