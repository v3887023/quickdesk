use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::config::{
    decode_key_32, get_computer_name, import_from_local_rustdesk, parse_pair_token,
    parse_rustdesk_config_str, save_config, unix_now_secs, AppConfig, DeviceConfig, ServerConfig,
};
use crate::launcher::{
    install_windows_agent_autostart, launch_device, set_windows_rdp_60fps,
    set_windows_rdp_disconnect_guard, set_windows_rdp_gpu, stop_all_tunnels, stop_device_tunnel,
    ConnPhase, TunnelMap,
};
use crate::platform::{
    apply_mstsc_options, get_user_autostart_info, is_host_service_installed, is_rdp_60fps_enabled,
    is_rdp_disconnect_guard_enabled, is_rdp_gpu_enabled, is_system_dark_mode,
    is_user_autostart_enabled, set_user_autostart, trim_process_working_set, RdpClientOptions,
};
use crate::protocol::host::{
    make_host_runtime_state, run_host_agent, HostCallbacks, HostRuntimeState, HostSessionInfo,
};
use crate::protocol::tunnel::{pair_with_host, query_online_states};
use crate::updater::{
    check_latest_release, current_version, download_and_prepare_update, UpdateInfo,
};

#[derive(Debug, Clone, Serialize)]
pub struct PairCodeInfo {
    pub code: String,
    pub token: String,
    pub remaining_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppSnapshot {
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
    pub autostart_enabled: bool,
    pub current_exe_path: String,
    pub autostart_path: String,
    pub autostart_path_mismatch: bool,
    pub last_update_error: Option<String>,
    pub host_service_installed: bool,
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
    pub rdp_gpu_enabled: bool,
    pub rdp_60fps_enabled: bool,
    pub rdp_disconnect_guard_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ToastPayload {
    kind: String,
    message: String,
}

pub struct AppBackend {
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
        let (autostart_enabled, autostart_path, matches) = get_user_autostart_info();
        let next = SystemFlags {
            autostart_enabled,
            autostart_path,
            autostart_path_mismatch: autostart_enabled && !matches,
            host_service_installed: is_host_service_installed(),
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
            rdp_gpu_enabled: flags.rdp_gpu_enabled,
            rdp_60fps_enabled: flags.rdp_60fps_enabled,
            rdp_disconnect_guard_enabled: flags.rdp_disconnect_guard_enabled,
            app_version: current_version().to_string(),
            latest_update: self.latest_update.lock().unwrap().clone(),
            update_checking: self.update_checking.load(Ordering::SeqCst),
        }
    }

    pub fn shutdown_all(&self) {
        self.bg_cancel.cancel();
        if let Some(c) = self.host_cancel.lock().unwrap().take() {
            c.cancel();
        }
        self.active_host_sessions.lock().unwrap().clear();
        stop_all_tunnels(&self.tunnels);
    }
}

fn next_free_local_port(devices: &[DeviceConfig]) -> u16 {
    let mut port = 13389u16;
    while devices.iter().any(|d| d.local_port == port) {
        port = port.saturating_add(1);
    }
    port
}

pub fn emit_toast(app: &AppHandle, kind: &str, message: impl Into<String>) {
    let _ = app.emit(
        "toast",
        ToastPayload {
            kind: kind.to_string(),
            message: message.into(),
        },
    );
}

pub fn rebuild_tray_menu(app: &AppHandle, snap: &AppSnapshot) {
    let Some(tray) = app.tray_by_id("main-tray") else {
        return;
    };
    let online_count = snap
        .config
        .devices
        .iter()
        .filter(|d| *snap.online.get(&d.peer_id).unwrap_or(&false))
        .count();
    let tooltip = if !snap.active_host_sessions.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for s in &snap.active_host_sessions {
            if !names.contains(&s.client_name) {
                names.push(s.client_name.clone());
            }
        }
        format!("QuickDesk · 正在被「{}」控制", names.join("、"))
    } else if snap.host_online {
        format!("QuickDesk · 本机被控在线 · {} 台设备在线", online_count)
    } else {
        format!("QuickDesk · {} 台设备在线", online_count)
    };
    let _ = tray.set_tooltip(Some(tooltip));
}

pub fn capture_main_window_geometry(app: &AppHandle, backend: &AppBackend) -> bool {
    let Some(w) = app.get_webview_window("main") else {
        return false;
    };
    if w.is_minimized().unwrap_or(false) {
        return false;
    }
    let is_max = w.is_maximized().unwrap_or(false);
    let mut changed = false;
    let mut g = backend.config.lock().unwrap();
    if g.window_maximized != is_max {
        g.window_maximized = is_max;
        changed = true;
    }
    if !is_max {
        if let (Ok(phys), Ok(scale)) = (w.inner_size(), w.scale_factor()) {
            if scale > 0.0 {
                let lw = (phys.width as f64 / scale).round() as u32;
                let lh = (phys.height as f64 / scale).round() as u32;
                if (820..=3840).contains(&lw) && (580..=2160).contains(&lh) {
                    if g.window_width != lw || g.window_height != lh {
                        g.window_width = lw;
                        g.window_height = lh;
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

pub fn flush_main_window_geometry(app: &AppHandle, backend: &AppBackend) {
    let changed = capture_main_window_geometry(app, backend);
    if changed {
        let cfg = backend.config.lock().unwrap().clone();
        let _ = save_config(&cfg);
    }
}

pub fn resolve_effective_dark(theme: &str) -> bool {
    match theme {
        "dark" => true,
        "light" => false,
        _ => is_system_dark_mode(),
    }
}

pub fn build_init_script(snap: &AppSnapshot) -> String {
    let json = serde_json::to_string(snap)
        .unwrap_or_else(|_| "null".to_string())
        .replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let theme = if resolve_effective_dark(&snap.config.theme) {
        "dark"
    } else {
        "light"
    };
    format!(
        "window.__QUICKDESK_INIT__ = {json};(function(){{var t='{theme}';if(document.documentElement)document.documentElement.setAttribute('data-theme',t);document.addEventListener('DOMContentLoaded',function(){{document.documentElement.setAttribute('data-theme',t);}},{{once:true}});}})();"
    )
}

pub fn reveal_main_window_if_wanted(app: &AppHandle, backend: &AppBackend) {
    if !backend.want_main_visible.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        if backend.pending_maximize.swap(false, Ordering::SeqCst) {
            let _ = w.maximize();
        }
    }
}

pub fn ensure_main_window(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
    show_when_ready: bool,
) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window("main") {
        return Some(w);
    }
    let (saved_w, saved_h, saved_max, theme) = {
        let g = backend.config.lock().unwrap();
        (
            g.window_width,
            g.window_height,
            g.window_maximized,
            g.theme.clone(),
        )
    };
    let width = if (820..=3840).contains(&saved_w) {
        saved_w as f64
    } else {
        980.0
    };
    let height = if (580..=2160).contains(&saved_h) {
        saved_h as f64
    } else {
        700.0
    };
    if saved_max {
        backend.pending_maximize.store(true, Ordering::SeqCst);
    }
    if show_when_ready {
        backend.want_main_visible.store(true, Ordering::SeqCst);
    }
    let bg = if resolve_effective_dark(&theme) {
        tauri::window::Color(23, 23, 23, 255)
    } else {
        tauri::window::Color(246, 247, 249, 255)
    };
    let snap = backend.snapshot();
    let init_js = build_init_script(&snap);
    let win = tauri::WebviewWindowBuilder::new(
        app,
        "main",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("QuickDesk")
    .inner_size(width, height)
    .min_inner_size(820.0, 580.0)
    .decorations(false)
    .shadow(true)
    .center()
    .visible(false)
    .background_color(bg)
    .initialization_script(&init_js)
    .build()
    .ok();

    if show_when_ready && win.is_some() {
        let app_c = app.clone();
        let back_c = backend.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            reveal_main_window_if_wanted(&app_c, &back_c);
        });
    }
    win
}

pub fn schedule_working_set_trim_if_tray_only(app: &AppHandle) {
    let app_c = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        if app_c.webview_windows().is_empty() {
            trim_process_working_set();
        }
    });
}

pub fn schedule_tray_idle_cleanup(app: &AppHandle, backend: &Arc<AppBackend>) {
    let seq = backend.tray_idle_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let app_c = app.clone();
    let back_c = backend.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        if back_c.tray_idle_seq.load(Ordering::SeqCst) != seq {
            return;
        }
        if let Some(w) = app_c.get_webview_window("tray-menu") {
            if !w.is_visible().unwrap_or(false) {
                let _ = w.destroy();
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                if app_c.webview_windows().is_empty() {
                    trim_process_working_set();
                }
            }
        }
    });
}

pub fn trigger_silent_refresh_if_stale(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
    min_age: std::time::Duration,
) {
    if backend.refreshing_online.load(Ordering::SeqCst) {
        return;
    }
    let stale = match *backend.last_online_refresh.lock().unwrap() {
        Some(t) => t.elapsed() >= min_age,
        None => true,
    };
    if !stale {
        return;
    }
    let has_query_target = {
        let g = backend.config.lock().unwrap();
        !g.server.id_server.trim().is_empty() && !g.devices.is_empty()
    };
    if !has_query_target {
        return;
    }
    let app_c = app.clone();
    let back_c = backend.clone();
    tauri::async_runtime::spawn(async move {
        let _ = refresh_online_impl(&app_c, &back_c).await;
    });
}

pub fn show_main_window_impl(app: &AppHandle, backend: &Arc<AppBackend>) {
    if let Some(tray_win) = app.get_webview_window("tray-menu") {
        let _ = tray_win.hide();
        schedule_tray_idle_cleanup(app, backend);
    }
    if let Some(w) = app.get_webview_window("main") {
        backend.want_main_visible.store(false, Ordering::SeqCst);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        if backend.pending_maximize.swap(false, Ordering::SeqCst) {
            let _ = w.maximize();
        }
    } else {
        let _ = ensure_main_window(app, backend, true);
    }
    trigger_silent_refresh_if_stale(app, backend, std::time::Duration::from_secs(5));
}

pub fn emit_state_and_tray(app: &AppHandle, backend: &AppBackend) {
    let snap = backend.snapshot();
    let _ = app.emit("state-changed", &snap);
    rebuild_tray_menu(app, &snap);
}

pub async fn refresh_online_impl(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
) -> Result<RefreshResult, String> {
    if backend
        .refreshing_online
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("正在刷新中".to_string());
    }
    emit_state_and_tray(app, backend);

    let cfg = backend.config.lock().unwrap().clone();
    let peer_ids: Vec<String> = cfg.devices.iter().map(|d| d.peer_id.clone()).collect();
    if peer_ids.is_empty() || cfg.server.id_server.trim().is_empty() {
        backend.refreshing_online.store(false, Ordering::SeqCst);
        emit_state_and_tray(app, backend);
        return Ok(RefreshResult {
            online_count: 0,
            total_count: peer_ids.len(),
            rtt_ms: 0,
        });
    }

    let t0 = Instant::now();
    let res = query_online_states(&cfg.server, &cfg.my_id, &peer_ids).await;
    let rtt_ms = t0.elapsed().as_millis() as u64;
    *backend.last_online_refresh.lock().unwrap() = Some(Instant::now());
    backend.refreshing_online.store(false, Ordering::SeqCst);

    match res {
        Ok(map) => {
            let online_count = map.values().filter(|&&v| v).count();
            *backend.online.lock().unwrap() = map;
            *backend.server_rtt_ms.lock().unwrap() = Some(rtt_ms);
            {
                let conn_states = backend.conn_states.lock().unwrap();
                let mut statuses = backend.statuses.lock().unwrap();
                statuses.retain(|id, _| conn_states.contains_key(id));
            }
            emit_state_and_tray(app, backend);
            Ok(RefreshResult {
                online_count,
                total_count: peer_ids.len(),
                rtt_ms,
            })
        }
        Err(e) => {
            *backend.server_rtt_ms.lock().unwrap() = None;
            emit_state_and_tray(app, backend);
            Err(format!("{}", e))
        }
    }
}

pub fn spawn_connect_device(app: &AppHandle, backend: &Arc<AppBackend>, dev_id: &str) {
    let (cfg, maybe_dev) = {
        let mut g = backend.config.lock().unwrap();
        if let Some(d) = g.devices.iter_mut().find(|d| d.id == dev_id) {
            d.last_connected_ts = unix_now_secs();
        }
        let _ = save_config(&g);
        let dev = g.devices.iter().find(|d| d.id == dev_id).cloned();
        (g.clone(), dev)
    };
    let Some(dev) = maybe_dev else {
        return;
    };

    backend
        .statuses
        .lock()
        .unwrap()
        .insert(dev.id.clone(), "正在建立连接...".to_string());
    backend
        .conn_states
        .lock()
        .unwrap()
        .insert(dev.id.clone(), "connecting".to_string());
    backend.connected.lock().unwrap().insert(dev.id.clone(), false);
    emit_toast(app, "info", format!("正在连接「{}」...", dev.name));
    emit_state_and_tray(app, backend);

    let app_n = app.clone();
    let back_n = backend.clone();
    let notify = Arc::new(
        move |id: String, msg: String, phase: ConnPhase, mode: Option<String>| {
            let was_conn = *back_n.connected.lock().unwrap().get(&id).unwrap_or(&false);
            back_n
                .statuses
                .lock()
                .unwrap()
                .insert(id.clone(), msg.clone());
            match phase {
                ConnPhase::Connecting => {
                    back_n
                        .conn_states
                        .lock()
                        .unwrap()
                        .insert(id.clone(), "connecting".to_string());
                    back_n.connected.lock().unwrap().insert(id.clone(), false);
                }
                ConnPhase::Connected => {
                    back_n
                        .conn_states
                        .lock()
                        .unwrap()
                        .insert(id.clone(), "connected".to_string());
                    back_n.connected.lock().unwrap().insert(id.clone(), true);
                    if let Some(m) = mode {
                        back_n.modes.lock().unwrap().insert(id, m);
                    }
                    if !was_conn {
                        emit_toast(&app_n, "success", msg);
                    }
                }
                ConnPhase::Idle => {
                    back_n.conn_states.lock().unwrap().remove(&id);
                    back_n.connected.lock().unwrap().insert(id.clone(), false);
                    back_n.modes.lock().unwrap().remove(&id);
                    if msg.starts_with("连接失败") {
                        emit_toast(&app_n, "error", msg);
                    } else if was_conn {
                        emit_toast(&app_n, "info", msg);
                    }
                }
            }
            emit_state_and_tray(&app_n, &back_n);
        },
    );

    let app_e = app.clone();
    let back_e = backend.clone();
    let tunnels = backend.tunnels.clone();
    let id_c = dev.id.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = launch_device(cfg, dev, tunnels, notify).await {
            let msg = format!("连接失败: {:#}", e);
            back_e
                .statuses
                .lock()
                .unwrap()
                .insert(id_c.clone(), msg.clone());
            back_e.conn_states.lock().unwrap().remove(&id_c);
            back_e.connected.lock().unwrap().insert(id_c.clone(), false);
            back_e.modes.lock().unwrap().remove(&id_c);
            emit_toast(&app_e, "error", msg);
            emit_state_and_tray(&app_e, &back_e);
        }
    });
}

pub fn disconnect_device_impl(app: &AppHandle, backend: &AppBackend, dev_id: &str) {
    stop_device_tunnel(dev_id, &backend.tunnels);
    backend
        .statuses
        .lock()
        .unwrap()
        .insert(dev_id.to_string(), "已手动断开".to_string());
    backend.conn_states.lock().unwrap().remove(dev_id);
    backend
        .connected
        .lock()
        .unwrap()
        .insert(dev_id.to_string(), false);
    backend.modes.lock().unwrap().remove(dev_id);
    emit_toast(app, "info", "已断开远程连接");
    emit_state_and_tray(app, backend);
}

pub fn start_host_impl(app: &AppHandle, backend: &Arc<AppBackend>) -> Result<(), String> {
    stop_host_impl(app, backend, false);
    let server = {
        let mut g = backend.config.lock().unwrap();
        if g.server.id_server.trim().is_empty() || g.server.key.trim().is_empty() {
            *backend.host_status.lock().unwrap() = "请先在「设置」中配置服务器".to_string();
            emit_state_and_tray(app, backend);
            return Err("请先在「设置」中配置服务器".to_string());
        }
        g.host.enabled = true;
        let _ = save_config(&g);
        g.server.clone()
    };

    let cancel = CancellationToken::new();
    *backend.host_cancel.lock().unwrap() = Some(cancel.clone());
    emit_state_and_tray(app, backend);

    let app_s = app.clone();
    let back_s = backend.clone();
    let app_p = app.clone();
    let back_p = backend.clone();
    let app_l = app.clone();
    let back_l = backend.clone();
    let app_e = app.clone();
    let back_e = backend.clone();
    let app_sess = app.clone();
    let back_sess = backend.clone();
    let host_rt = backend.host_runtime.clone();

    tauri::async_runtime::spawn(async move {
        let res = run_host_agent(
            server,
            host_rt,
            cancel,
            HostCallbacks {
                on_status: Arc::new(move |online, msg| {
                    back_s.host_online.store(online, Ordering::SeqCst);
                    *back_s.host_status.lock().unwrap() = msg;
                    emit_state_and_tray(&app_s, &back_s);
                }),
                on_paired: Arc::new(move |tc| {
                    let cname = tc.name.clone();
                    {
                        let mut g = back_p.config.lock().unwrap();
                        g.host
                            .trusted_clients
                            .retain(|c| c.public_key != tc.public_key);
                        g.host.trusted_clients.push(tc);
                        let _ = save_config(&g);
                    }
                    emit_toast(&app_p, "success", format!("新设备「{}」已完成信任配对", cname));
                    emit_state_and_tray(&app_p, &back_p);
                }),
                on_log: Arc::new(move |line| {
                    {
                        let mut logs = back_l.host_logs.lock().unwrap();
                        logs.push(line);
                        if logs.len() > 20 {
                            logs.remove(0);
                        }
                    }
                    emit_state_and_tray(&app_l, &back_l);
                }),
                on_session_change: Arc::new(move |sid, maybe_info| {
                    {
                        let mut list = back_sess.active_host_sessions.lock().unwrap();
                        list.retain(|s| s.session_id != sid);
                        if let Some(info) = maybe_info {
                            list.push(info);
                        }
                    }
                    emit_state_and_tray(&app_sess, &back_sess);
                }),
            },
        )
        .await;
        if let Err(e) = res {
            back_e.host_online.store(false, Ordering::SeqCst);
            *back_e.host_status.lock().unwrap() = format!("被控端错误: {}", e);
            *back_e.host_cancel.lock().unwrap() = None;
            emit_toast(&app_e, "error", format!("被控端启动失败: {}", e));
            emit_state_and_tray(&app_e, &back_e);
        }
    });

    Ok(())
}

pub fn stop_host_impl(app: &AppHandle, backend: &AppBackend, persist_disabled: bool) {
    if let Some(c) = backend.host_cancel.lock().unwrap().take() {
        c.cancel();
    }
    backend.active_host_sessions.lock().unwrap().clear();
    backend.host_online.store(false, Ordering::SeqCst);
    *backend.host_status.lock().unwrap() = "已停止".to_string();
    if persist_disabled {
        let mut g = backend.config.lock().unwrap();
        g.host.enabled = false;
        let _ = save_config(&g);
    }
    emit_state_and_tray(app, backend);
}

#[tauri::command]
pub fn get_state(backend: State<'_, Arc<AppBackend>>) -> AppSnapshot {
    backend.snapshot()
}

#[tauri::command]
pub async fn refresh_online(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<RefreshResult, String> {
    refresh_online_impl(&app, &backend).await
}

#[tauri::command]
pub fn connect_device(app: AppHandle, backend: State<'_, Arc<AppBackend>>, dev_id: String) {
    spawn_connect_device(&app, &backend, &dev_id);
}

#[tauri::command]
pub fn disconnect_device(app: AppHandle, backend: State<'_, Arc<AppBackend>>, dev_id: String) {
    disconnect_device_impl(&app, &backend, &dev_id);
}

#[tauri::command]
pub fn set_device_preset(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    dev_id: String,
    preset: String,
    width: Option<u32>,
    height: Option<u32>,
    fullscreen: Option<bool>,
) -> Result<(), String> {
    let mut g = backend.config.lock().unwrap();
    if let Some(d) = g.devices.iter_mut().find(|d| d.id == dev_id) {
        d.rdp_preset = preset;
        if let Some(w) = width {
            d.rdp_width = w;
        }
        if let Some(h) = height {
            d.rdp_height = h;
        }
        if let Some(fs) = fullscreen {
            d.rdp_fullscreen = fs;
        }
    }
    save_config(&g).map_err(|e| format!("{}", e))?;
    drop(g);
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn toggle_device_pin(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    dev_id: String,
) -> Result<bool, String> {
    let mut pinned_now = false;
    {
        let mut g = backend.config.lock().unwrap();
        if let Some(d) = g.devices.iter_mut().find(|d| d.id == dev_id) {
            d.pinned = !d.pinned;
            pinned_now = d.pinned;
        }
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    emit_state_and_tray(&app, &backend);
    Ok(pinned_now)
}

#[tauri::command]
pub fn save_device(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    mut device: DeviceConfig,
) -> Result<(), String> {
    if device.peer_id.trim().is_empty() {
        return Err("请填写设备 9 位 ID".to_string());
    }
    device.peer_id = device.peer_id.trim().to_string();
    device.name = if device.name.trim().is_empty() {
        "未命名设备".to_string()
    } else {
        device.name.trim().to_string()
    };
    device.group = device.group.trim().to_string();
    device.custom_cmd = device.custom_cmd.trim().to_string();

    {
        let mut g = backend.config.lock().unwrap();
        if device.id.trim().is_empty() {
            device.id = format!("dev_{}", rand::random::<u32>());
        }
        if device.local_port == 0 && device.mode != "rustdesk" {
            device.local_port = next_free_local_port(&g.devices);
        }
        if !device.group.is_empty() && !g.groups.iter().any(|grp| grp == &device.group) {
            g.groups.push(device.group.clone());
        }
        if let Some(ex) = g.devices.iter_mut().find(|d| d.id == device.id) {
            *ex = device;
        } else {
            g.devices.push(device);
        }
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    emit_state_and_tray(&app, &backend);

    let app_c = app.clone();
    let back_c = backend.inner().clone();
    tauri::async_runtime::spawn(async move {
        let _ = refresh_online_impl(&app_c, &back_c).await;
    });
    Ok(())
}

#[tauri::command]
pub fn delete_device(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    dev_id: String,
) -> Result<(), String> {
    stop_device_tunnel(&dev_id, &backend.tunnels);
    {
        let mut g = backend.config.lock().unwrap();
        g.devices.retain(|d| d.id != dev_id);
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    backend.conn_states.lock().unwrap().remove(&dev_id);
    backend.connected.lock().unwrap().remove(&dev_id);
    backend.statuses.lock().unwrap().remove(&dev_id);
    backend.modes.lock().unwrap().remove(&dev_id);
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub async fn pair_device(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    token_or_id: String,
    code: String,
    alias: String,
    group: String,
    mode: String,
    force_relay: bool,
) -> Result<String, String> {
    let (peer_id, pair_code) = if code.trim().is_empty() {
        parse_pair_token(&token_or_id).map_err(|e| format!("{}", e))?
    } else {
        (token_or_id.trim().to_string(), code.trim().to_string())
    };
    if peer_id.is_empty() || pair_code.len() != 6 {
        return Err("请填写完整的设备 ID 与 6 位配对码".to_string());
    }

    let cfg = backend.config.lock().unwrap().clone();
    if cfg.server.id_server.trim().is_empty() || cfg.server.key.trim().is_empty() {
        return Err("请先在「设置」中配置服务器".to_string());
    }
    let client_sk = decode_key_32(&cfg.client_sk_b64).map_err(|e| format!("{}", e))?;

    let ps = pair_with_host(
        &cfg.server,
        &cfg.my_id,
        &cfg.client_name,
        client_sk,
        &peer_id,
        &pair_code,
        force_relay,
    )
    .await
    .map_err(|e| format!("{}", e))?;

    let name = if !alias.trim().is_empty() {
        alias.trim().to_string()
    } else {
        ps.hostname.clone()
    };

    {
        let mut g = backend.config.lock().unwrap();
        let local_port = next_free_local_port(&g.devices);
        let (os, remote_port) = match mode.as_str() {
            "vnc" => ("macos".to_string(), 5900),
            "ssh" => ("linux".to_string(), 22),
            _ => {
                let os_guess = if ps.platform.to_lowercase().contains("mac") {
                    "macos"
                } else {
                    "windows"
                };
                (os_guess.to_string(), 3389)
            }
        };
        let grp_name = group.trim().to_string();
        if !grp_name.is_empty() && !g.groups.iter().any(|grp| grp == &grp_name) {
            g.groups.push(grp_name.clone());
        }
        let new_dev = DeviceConfig {
            id: format!("dev_{}", rand::random::<u32>()),
            name: name.clone(),
            os,
            mode,
            peer_id: ps.peer_id.clone(),
            auth_mode: "trusted_key".to_string(),
            peer_pk_b64: ps.peer_pk_b64,
            password: String::new(),
            remote_host: "127.0.0.1".to_string(),
            remote_port,
            local_port,
            force_relay,
            rdp_preset: "2k_fullscreen".to_string(),
            rdp_width: 0,
            rdp_height: 0,
            rdp_fullscreen: true,
            custom_cmd: String::new(),
            pinned: false,
            group: grp_name,
            last_connected_ts: 0,
        };
        g.devices.retain(|d| d.peer_id != new_dev.peer_id);
        g.devices.push(new_dev);
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    backend.online.lock().unwrap().insert(ps.peer_id, true);
    emit_state_and_tray(&app, &backend);
    Ok(name)
}

#[tauri::command]
pub fn start_host(app: AppHandle, backend: State<'_, Arc<AppBackend>>) -> Result<(), String> {
    start_host_impl(&app, &backend)
}

#[tauri::command]
pub fn stop_host(app: AppHandle, backend: State<'_, Arc<AppBackend>>) {
    stop_host_impl(&app, &backend, true);
}

#[tauri::command]
pub fn generate_pair_code(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<PairCodeInfo, String> {
    let has_server = {
        let g = backend.config.lock().unwrap();
        !g.server.id_server.trim().is_empty() && !g.server.key.trim().is_empty()
    };
    if has_server && backend.host_cancel.lock().unwrap().is_none() {
        let _ = start_host_impl(&app, &backend);
    }
    let code = backend
        .host_runtime
        .lock()
        .unwrap()
        .generate_pairing_code(300);
    let host_id = backend.config.lock().unwrap().host.host_id.clone();
    let info = PairCodeInfo {
        token: format!("QD-{}-{}", host_id, code),
        code,
        remaining_secs: 300,
    };
    emit_state_and_tray(&app, &backend);
    Ok(info)
}

#[tauri::command]
pub fn remove_trusted_client(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    public_key: String,
) -> Result<(), String> {
    {
        let mut g = backend.config.lock().unwrap();
        g.host
            .trusted_clients
            .retain(|c| c.public_key != public_key);
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    backend
        .host_runtime
        .lock()
        .unwrap()
        .trusted_clients
        .retain(|c| c.public_key != public_key);
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub async fn install_host_autostart(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    install: bool,
) -> Result<String, String> {
    let msg = tokio::task::spawn_blocking(move || install_windows_agent_autostart(install))
        .await
        .map_err(|e| format!("{}", e))?
        .map_err(|e| format!("{}", e))?;
    backend.refresh_system_flags();
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}

#[tauri::command]
pub async fn set_rdp_gpu(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    enabled: bool,
) -> Result<String, String> {
    let msg = tokio::task::spawn_blocking(move || set_windows_rdp_gpu(enabled))
        .await
        .map_err(|e| format!("{}", e))?
        .map_err(|e| format!("{}", e))?;
    backend.refresh_system_flags();
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}

#[tauri::command]
pub async fn set_rdp_disconnect_guard(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    enabled: bool,
) -> Result<String, String> {
    let msg = tokio::task::spawn_blocking(move || set_windows_rdp_disconnect_guard(enabled))
        .await
        .map_err(|e| format!("{}", e))?
        .map_err(|e| format!("{}", e))?;
    backend.refresh_system_flags();
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}

#[tauri::command]
pub async fn set_rdp_60fps(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    enabled: bool,
) -> Result<String, String> {
    let msg = tokio::task::spawn_blocking(move || set_windows_rdp_60fps(enabled))
        .await
        .map_err(|e| format!("{}", e))?
        .map_err(|e| format!("{}", e))?;
    backend.refresh_system_flags();
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}

#[tauri::command]
pub fn parse_rustdesk_config(encoded: String) -> Result<ServerConfig, String> {
    parse_rustdesk_config_str(&encoded).map_err(|e| format!("{}", e))
}

#[tauri::command]
pub fn import_local_rustdesk() -> Result<ServerConfig, String> {
    import_from_local_rustdesk()
        .map(|(srv, _)| srv)
        .map_err(|e| format!("{}", e))
}

#[tauri::command]
pub fn save_server_settings(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    server: ServerConfig,
    rustdesk_exe_path: String,
) -> Result<(), String> {
    let was_host_on = backend.host_cancel.lock().unwrap().is_some();
    {
        let mut g = backend.config.lock().unwrap();
        g.server = ServerConfig {
            id_server: server.id_server.trim().to_string(),
            relay_server: server.relay_server.trim().to_string(),
            key: server.key.trim().to_string(),
        };
        g.rustdesk_exe_path = rustdesk_exe_path.trim().to_string();
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    emit_state_and_tray(&app, &backend);
    if was_host_on {
        let _ = start_host_impl(&app, &backend);
    }
    let app_c = app.clone();
    let back_c = backend.inner().clone();
    tauri::async_runtime::spawn(async move {
        let _ = refresh_online_impl(&app_c, &back_c).await;
    });
    Ok(())
}

#[tauri::command]
pub fn sync_autostart_path(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<(), String> {
    let result = if is_user_autostart_enabled() {
        set_user_autostart(true).map_err(|e| e.to_string())
    } else {
        Err("开机自启未开启".to_string())
    };
    backend.refresh_system_flags();
    emit_state_and_tray(&app, &backend);
    result
}

#[tauri::command]
pub fn open_install_dir() -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败: {}", e))?;
        let dir = exe.parent().ok_or("无法定位程序目录")?;
        std::process::Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("打开目录失败: {}", e))?;
        Ok(())
    }
    #[cfg(not(windows))]
    Err("当前平台不支持打开安装目录".to_string())
}

#[tauri::command]
pub fn update_general_settings(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    minimize_to_tray: bool,
    auto_refresh_online: bool,
    auto_check_update: bool,
    hide_rdp_bar: bool,
    rdp_audio_mode: u8,
    rdp_redirect_clipboard: bool,
    theme: String,
    autostart: bool,
) -> Result<(), String> {
    let flags = backend.sys_flags.lock().unwrap().clone();
    if autostart != flags.autostart_enabled || (autostart && flags.autostart_path_mismatch) {
        set_user_autostart(autostart).map_err(|e| format!("{}", e))?;
        backend.refresh_system_flags();
    }
    let audio = if rdp_audio_mode <= 2 { rdp_audio_mode } else { 0 };
    {
        let mut g = backend.config.lock().unwrap();
        g.minimize_to_tray = minimize_to_tray;
        g.auto_refresh_online = auto_refresh_online;
        g.auto_check_update = auto_check_update;
        g.hide_rdp_bar = hide_rdp_bar;
        g.rdp_audio_mode = audio;
        g.rdp_redirect_clipboard = rdp_redirect_clipboard;
        g.theme = match theme.trim() {
            "dark" => "dark".to_string(),
            "light" => "light".to_string(),
            _ => "system".to_string(),
        };
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    if let Some(w) = app.get_webview_window("main") {
        let bg = if resolve_effective_dark(&theme) {
            tauri::window::Color(23, 23, 23, 255)
        } else {
            tauri::window::Color(246, 247, 249, 255)
        };
        let _ = w.set_background_color(Some(bg));
    }
    let _ = apply_mstsc_options(RdpClientOptions {
        hide_bar: hide_rdp_bar,
        audio_mode: audio,
        redirect_clipboard: rdp_redirect_clipboard,
    });
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn add_group(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    name: String,
) -> Result<(), String> {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        return Err("分组名称不能为空".to_string());
    }
    {
        let mut g = backend.config.lock().unwrap();
        if !g.groups.iter().any(|grp| grp == &trimmed) {
            g.groups.push(trimmed);
            save_config(&g).map_err(|e| format!("{}", e))?;
        }
    }
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn rename_group(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    old_name: String,
    new_name: String,
) -> Result<(), String> {
    let old_t = old_name.trim().to_string();
    let new_t = new_name.trim().to_string();
    if new_t.is_empty() {
        return Err("分组名称不能为空".to_string());
    }
    if old_t == new_t {
        return Ok(());
    }
    {
        let mut g = backend.config.lock().unwrap();
        let mut updated_groups = Vec::with_capacity(g.groups.len() + 1);
        let mut replaced = false;
        for grp in &g.groups {
            if grp.trim() == old_t {
                if !replaced && !updated_groups.iter().any(|x: &String| x == &new_t) {
                    updated_groups.push(new_t.clone());
                }
                replaced = true;
            } else if !updated_groups.iter().any(|x: &String| x == grp) {
                updated_groups.push(grp.clone());
            }
        }
        if !replaced && !updated_groups.iter().any(|x: &String| x == &new_t) {
            updated_groups.push(new_t.clone());
        }
        g.groups = updated_groups;
        for d in &mut g.devices {
            if d.group.trim() == old_t {
                d.group = new_t.clone();
            }
        }
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn delete_group(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    name: String,
) -> Result<(), String> {
    let trimmed = name.trim();
    {
        let mut g = backend.config.lock().unwrap();
        g.groups.retain(|grp| grp != trimmed);
        for d in &mut g.devices {
            if d.group.trim() == trimmed {
                d.group.clear();
            }
        }
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn read_clipboard() -> Result<String, String> {
    crate::platform::read_clipboard_text().map_err(|e| format!("{}", e))
}

#[tauri::command]
pub fn show_main_window(app: AppHandle, backend: State<'_, Arc<AppBackend>>) {
    show_main_window_impl(&app, &backend);
}

#[tauri::command]
pub fn hide_tray_menu(app: AppHandle, backend: State<'_, Arc<AppBackend>>) {
    if let Some(w) = app.get_webview_window("tray-menu") {
        let _ = w.hide();
        schedule_tray_idle_cleanup(&app, &backend);
    }
}

pub async fn check_update_impl(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
    silent: bool,
) -> Result<UpdateInfo, String> {
    if backend
        .update_checking
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("正在检查更新中".to_string());
    }
    emit_state_and_tray(app, backend);

    let (mirror_mode, custom_mirror) = {
        let g = backend.config.lock().unwrap();
        (g.update_mirror_mode.clone(), g.update_mirror_url.clone())
    };
    let res = tokio::task::spawn_blocking(move || check_latest_release(&mirror_mode, &custom_mirror))
        .await
        .map_err(|e| format!("检查更新任务异常: {}", e))
        .and_then(|r| r.map_err(|e| format!("{}", e)));

    backend.update_checking.store(false, Ordering::SeqCst);
    match res {
        Ok(info) => {
            *backend.latest_update.lock().unwrap() = Some(info.clone());
            emit_state_and_tray(app, backend);
            if !info.has_update && !silent {
                emit_toast(
                    app,
                    "success",
                    format!("当前已是最新版本 v{}", info.current_version),
                );
            }
            Ok(info)
        }
        Err(e) => {
            emit_state_and_tray(app, backend);
            if !silent {
                emit_toast(app, "error", format!("检查更新失败: {}", e));
            }
            Err(e)
        }
    }
}

#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<UpdateInfo, String> {
    check_update_impl(&app, backend.inner(), false).await
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<(), String> {
    let info = backend
        .latest_update
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "请先检查更新".to_string())?;
    if !info.has_update {
        return Err("当前已是最新版本".to_string());
    }
    if info.download_url.trim().is_empty() {
        return Err("该版本未提供可直接下载的 Windows 安装包，请前往 Release 页面手动下载".to_string());
    }
    if backend
        .update_installing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("正在下载更新中".to_string());
    }

    let (mirror_mode, custom_mirror) = {
        let g = backend.config.lock().unwrap();
        (g.update_mirror_mode.clone(), g.update_mirror_url.clone())
    };
    let app_p = app.clone();
    let dl_url = info.download_url.clone();
    let expected_size = info.asset_size;
    let expected_sha256 = info.asset_sha256.clone();
    let res = tokio::task::spawn_blocking(move || {
        download_and_prepare_update(
            &dl_url,
            expected_size,
            &expected_sha256,
            &mirror_mode,
            &custom_mirror,
            move |progress| {
                let _ = app_p.emit("update-progress", &progress);
            },
        )
    })
    .await
    .map_err(|e| format!("更新任务异常: {}", e))
    .and_then(|r| r.map_err(|e| format!("{}", e)));

    backend.update_installing.store(false, Ordering::SeqCst);
    match res {
        Ok(_) => {
            flush_main_window_geometry(&app, &backend);
            backend.allow_exit.store(true, Ordering::SeqCst);
            backend.shutdown_all();
            app.exit(0);
            Ok(())
        }
        Err(e) => {
            emit_toast(&app, "error", format!("下载更新失败: {}", e));
            Err(e)
        }
    }
}

#[tauri::command]
pub fn save_update_mirror(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    mode: String,
    custom_url: String,
) -> Result<(), String> {
    let m = match mode.trim() {
        "direct" => "direct".to_string(),
        "custom" => "custom".to_string(),
        _ => "auto".to_string(),
    };
    let trimmed_url = custom_url.trim().to_string();
    if m == "custom" && !trimmed_url.starts_with("https://") {
        return Err("自定义镜像地址必须以 https:// 开头".to_string());
    }
    if !trimmed_url.is_empty() && !trimmed_url.starts_with("https://") {
        return Err("镜像地址必须以 https:// 开头".to_string());
    }
    {
        let mut g = backend.config.lock().unwrap();
        g.update_mirror_mode = m;
        g.update_mirror_url = trimmed_url;
        save_config(&g).map_err(|e| format!("{}", e))?;
    }
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return Err("仅支持打开 HTTPS 链接".to_string());
    }
    #[cfg(windows)]
    {
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .spawn()
            .map_err(|e| format!("打开链接失败: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
pub fn main_window_ready(app: AppHandle, backend: State<'_, Arc<AppBackend>>) {
    reveal_main_window_if_wanted(&app, &backend);
}

#[tauri::command]
pub fn quit_app(app: AppHandle, backend: State<'_, Arc<AppBackend>>) {
    flush_main_window_geometry(&app, &backend);
    backend.allow_exit.store(true, Ordering::SeqCst);
    backend.shutdown_all();
    app.exit(0);
}
