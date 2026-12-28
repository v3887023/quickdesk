//! 应用状态、快照和前端共享数据。

use crate::config::{decode_key_32, get_computer_name, AppConfig};
use crate::launcher::{stop_all_tunnels, TunnelMap};
use crate::platform::{
    get_user_autostart_info, is_host_service_installed, is_rdp_60fps_enabled,
    is_rdp_disconnect_guard_enabled, is_rdp_gpu_enabled, is_virtual_display_driver_installed,
};
use crate::protocol::host::{make_host_runtime_state, HostRuntimeState, HostSessionInfo};
use crate::updater::{current_version, UpdateInfo};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::State;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct PairCodeInfo {
    pub code: String,
    pub token: String,
    pub remaining_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppSnapshot {
    pub takeovers: Vec<super::TakeoverPrompt>,
    pub config: AppConfig,
    pub online: HashMap<String, bool>,
    pub statuses: HashMap<String, String>,
    pub connected: HashMap<String, bool>,
    pub conn_states: HashMap<String, String>,
    pub modes: HashMap<String, String>,
    pub server_rtt_ms: Option<u64>,
    pub refreshing_online: bool,
    pub host_online: bool,
    pub host_running: bool,
    pub host_status: String,
    pub host_logs: Vec<String>,
    pub active_host_sessions: Vec<HostSessionInfo>,
    pub active_pair_code: Option<PairCodeInfo>,
    pub current_exe_path: String,
    pub last_update_error: Option<String>,
    pub autostart_enabled: bool,
    pub autostart_path: String,
    pub autostart_path_mismatch: bool,
    pub host_service_installed: bool,
    pub host_service_running: bool,
    pub virtual_display_driver_installed: bool,
    pub rdp_gpu_enabled: bool,
    pub rdp_60fps_enabled: bool,
    pub rdp_disconnect_guard_enabled: bool,
    pub app_version: String,
    pub latest_update: Option<UpdateInfo>,
    pub update_checking: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefreshResult {
    pub online_count: usize,
    pub total_count: usize,
    pub rtt_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct SystemFlags {
    pub autostart_enabled: bool,
    pub autostart_path: String,
    pub autostart_path_mismatch: bool,
    pub host_service_installed: bool,
    pub host_service_running: bool,
    pub virtual_display_driver_installed: bool,
    pub rdp_gpu_enabled: bool,
    pub rdp_60fps_enabled: bool,
    pub rdp_disconnect_guard_enabled: bool,
}

pub struct AppBackend {
    pub takeovers: Mutex<Vec<super::Pending>>,
    pub config: Mutex<AppConfig>,
    pub online: Mutex<HashMap<String, bool>>,
    pub statuses: Mutex<HashMap<String, String>>,
    pub connected: Mutex<HashMap<String, bool>>,
    pub conn_states: Mutex<HashMap<String, String>>,
    pub modes: Mutex<HashMap<String, String>>,
    pub server_rtt_ms: Mutex<Option<u64>>,
    pub refreshing_online: AtomicBool,
    pub host_online: AtomicBool,
    pub host_status: Mutex<String>,
    pub host_logs: Mutex<Vec<String>>,
    pub active_host_sessions: Mutex<Vec<HostSessionInfo>>,
    pub host_runtime: Arc<Mutex<HostRuntimeState>>,
    pub host_cancel: Mutex<Option<CancellationToken>>,
    pub bg_cancel: CancellationToken,
    pub tunnels: TunnelMap,
    pub allow_exit: AtomicBool,
    pub resize_save_seq: AtomicU64,
    pub tray_idle_seq: AtomicU64,
    pub pending_maximize: AtomicBool,
    pub want_main_visible: AtomicBool,
    pub last_tray_blur: Mutex<Option<Instant>>,
    pub last_online_refresh: Mutex<Option<Instant>>,
    pub latest_update: Mutex<Option<UpdateInfo>>,
    pub update_checking: AtomicBool,
    pub update_installing: AtomicBool,
    pub last_update_error: Mutex<Option<String>>,
    current_exe_path: String,
    pub sys_flags: Mutex<SystemFlags>,
}

impl AppBackend {
    pub fn new(cfg: AppConfig) -> Self {
        let host_sk = decode_key_32(&cfg.host.host_sk_b64).unwrap_or([0u8; 32]);
        let host_uuid = Uuid::parse_str(&cfg.host.host_uuid)
            .map(|u| u.as_bytes().to_vec())
            .unwrap_or_else(|_| Uuid::new_v4().as_bytes().to_vec());
        let host_runtime = Arc::new(Mutex::new(make_host_runtime_state(
            cfg.host.host_id.clone(),
            host_uuid,
            host_sk,
            get_computer_name(),
            cfg.host.allowed_ports.clone(),
            cfg.host.fallback_password.clone(),
            cfg.host.trusted_clients.clone(),
        )));
        Self {
            takeovers: Mutex::new(Vec::new()),
            config: Mutex::new(cfg),
            online: Mutex::new(HashMap::new()),
            statuses: Mutex::new(HashMap::new()),
            connected: Mutex::new(HashMap::new()),
            conn_states: Mutex::new(HashMap::new()),
            modes: Mutex::new(HashMap::new()),
            server_rtt_ms: Mutex::new(None),
            refreshing_online: AtomicBool::new(false),
            host_online: AtomicBool::new(false),
            host_status: Mutex::new(
                "未启动（开启后本机无需安装 RustDesk 即可被配对远控）".to_string(),
            ),
            host_logs: Mutex::new(Vec::new()),
            active_host_sessions: Mutex::new(Vec::new()),
            host_runtime,
            host_cancel: Mutex::new(None),
            bg_cancel: CancellationToken::new(),
            tunnels: Arc::new(Mutex::new(HashMap::new())),
            allow_exit: AtomicBool::new(false),
            resize_save_seq: AtomicU64::new(0),
            tray_idle_seq: AtomicU64::new(0),
            pending_maximize: AtomicBool::new(false),
            want_main_visible: AtomicBool::new(false),
            last_tray_blur: Mutex::new(None),
            last_online_refresh: Mutex::new(None),
            latest_update: Mutex::new(None),
            update_checking: AtomicBool::new(false),
            update_installing: AtomicBool::new(false),
            last_update_error: Mutex::new(None),
            current_exe_path: std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            sys_flags: Mutex::new(SystemFlags::default()),
        }
    }

    pub fn refresh_system_flags(&self) {
        if crate::edition::DEV {
            return;
        }
        let (autostart_enabled, autostart_path, matches) = get_user_autostart_info();
        let next = SystemFlags {
            autostart_enabled,
            autostart_path,
            autostart_path_mismatch: autostart_enabled && !matches,
            host_service_installed: is_host_service_installed(),
            host_service_running: {
                #[cfg(windows)]
                {
                    crate::agent::query_system_agent("status").is_some()
                }
                #[cfg(not(windows))]
                {
                    false
                }
            },
            virtual_display_driver_installed: is_virtual_display_driver_installed(),
            rdp_gpu_enabled: is_rdp_gpu_enabled(),
            rdp_60fps_enabled: is_rdp_60fps_enabled(),
            rdp_disconnect_guard_enabled: is_rdp_disconnect_guard_enabled(),
        };
        *self.sys_flags.lock().unwrap() = next;
    }

    pub fn snapshot(&self) -> AppSnapshot {
        let cfg = self.config.lock().unwrap().clone();
        let flags = self.sys_flags.lock().unwrap().clone();
        let active_pair_code = self
            .host_runtime
            .lock()
            .unwrap()
            .current_valid_pair_code()
            .map(|(code, remaining_secs)| PairCodeInfo {
                token: format!("QD-{}-{}", cfg.host.host_id, code),
                code,
                remaining_secs,
            });
        AppSnapshot {
            takeovers: self
                .takeovers
                .lock()
                .unwrap()
                .iter()
                .map(|p| p.prompt.clone())
                .collect(),
            config: cfg,
            online: self.online.lock().unwrap().clone(),
            statuses: self.statuses.lock().unwrap().clone(),
            connected: self.connected.lock().unwrap().clone(),
            conn_states: self.conn_states.lock().unwrap().clone(),
            modes: self.modes.lock().unwrap().clone(),
            server_rtt_ms: *self.server_rtt_ms.lock().unwrap(),
            refreshing_online: self.refreshing_online.load(Ordering::SeqCst),
            host_online: self.host_online.load(Ordering::SeqCst),
            host_running: self.host_cancel.lock().unwrap().is_some(),
            host_status: self.host_status.lock().unwrap().clone(),
            host_logs: self.host_logs.lock().unwrap().clone(),
            active_host_sessions: self.active_host_sessions.lock().unwrap().clone(),
            active_pair_code,
            autostart_enabled: flags.autostart_enabled,
            current_exe_path: self.current_exe_path.clone(),
            autostart_path: flags.autostart_path,
            autostart_path_mismatch: flags.autostart_path_mismatch,
            last_update_error: self.last_update_error.lock().unwrap().clone(),
            host_service_installed: flags.host_service_installed,
            host_service_running: flags.host_service_running,
            virtual_display_driver_installed: flags.virtual_display_driver_installed,
            rdp_gpu_enabled: flags.rdp_gpu_enabled,
            rdp_60fps_enabled: flags.rdp_60fps_enabled,
            rdp_disconnect_guard_enabled: flags.rdp_disconnect_guard_enabled,
            app_version: current_version().to_string(),
            latest_update: self.latest_update.lock().unwrap().clone(),
            update_checking: self.update_checking.load(Ordering::SeqCst),
        }
    }

    pub fn shutdown_all(&self) {
        crate::diagnostics::Span::new("process").mark("shutdown_all");
        self.bg_cancel.cancel();
        if let Some(c) = self.host_cancel.lock().unwrap().take() {
            c.cancel();
        }
        self.active_host_sessions.lock().unwrap().clear();
        stop_all_tunnels(&self.tunnels);
    }
}

#[tauri::command]
pub fn get_state(backend: State<'_, Arc<AppBackend>>) -> AppSnapshot {
    backend.snapshot()
}
