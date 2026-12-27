//! 主窗口、托盘、界面事件和退出流程。

use super::connections::refresh_online_impl;
use super::state::{AppBackend, AppSnapshot};
use crate::config::save_config;
use crate::platform::{is_system_dark_mode, trim_process_working_set};
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Debug, Clone, Serialize)]
struct ToastPayload {
    kind: String,
    message: String,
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
    let tooltip = tooltip.replacen("QuickDesk", crate::edition::NAME, 1);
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
    let dev = crate::edition::DEV;
    let quickview = crate::edition::QUICKVIEW;
    let remember_rdp = cfg!(windows);
    let workspace_shortcuts = cfg!(all(windows, feature = "tauri-workspace"));
    format!(
        "window.__QUICKDESK_DEV__ = {dev};window.__QUICKDESK_QUICKVIEW__ = {quickview};window.__QUICKDESK_REMEMBER_RDP__ = {remember_rdp};window.__QUICKDESK_WORKSPACE_SHORTCUTS__ = {workspace_shortcuts};window.__QUICKDESK_INIT__ = {json};(function(){{var t='{theme}';if(document.documentElement)document.documentElement.setAttribute('data-theme',t);document.addEventListener('DOMContentLoaded',function(){{document.documentElement.setAttribute('data-theme',t);}},{{once:true}});}})();"
    )
}

pub fn reveal_main_window_if_wanted(app: &AppHandle, backend: &AppBackend) {
    let Some(w) = app.get_webview_window("main") else {
        // A delayed ready notification can arrive between destroying and recreating the window.
        return;
    };
    if !backend.want_main_visible.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    if backend.pending_maximize.swap(false, Ordering::SeqCst) {
        let _ = w.maximize();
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
    let win = crate::edition::webview(app, "main", "index.html")
        .title(crate::edition::NAME)
        .inner_size(width, height)
        .min_inner_size(820.0, 580.0)
        .decorations(false)
        .shadow(true)
        .center()
        .visible(false)
        .background_color(bg)
        .initialization_script(&init_js)
        .build()
        .inspect_err(|e| {
            if crate::edition::DEV {
                let log = crate::config::config_file_path().with_file_name("window-error.log");
                let _ = std::fs::write(log, format!("创建主窗口失败: {e:?}"));
            }
        })
        .ok();

    #[cfg(windows)]
    if let Some(window) = &win {
        if let Ok(hwnd) = window.hwnd() {
            let app = app.clone();
            let backend = backend.clone();
            let old = hwnd.0 as isize;
            crate::webview_recovery::watch(window, move || {
                recover_main_window(app, backend, old);
            });
        }
    }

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

#[cfg(windows)]
fn recover_main_window(app: AppHandle, backend: Arc<AppBackend>, old: isize) {
    tauri::async_runtime::spawn(async move {
        use crate::webview_recovery::RETRY_DELAYS;
        let log = crate::diagnostics::Span::new("main_window_recovery");
        for (attempt, delay) in RETRY_DELAYS.into_iter().enumerate() {
            tokio::time::sleep(delay).await;
            let (tx, rx) = tokio::sync::oneshot::channel();
            let handle = app.clone();
            let backend = backend.clone();
            if app.run_on_main_thread(move || {
                let previous = handle.get_webview_window("main");
                let result = if let Some(window) = previous {
                    if window.hwnd().is_ok_and(|h| h.0 as isize == old) {
                        let visible = window.is_visible().unwrap_or(false)
                            && !window.is_minimized().unwrap_or(false);
                        backend.want_main_visible.store(visible, Ordering::SeqCst);
                        if window.destroy().is_err() {
                            let _ = tx.send(false);
                            return;
                        }
                        if !visible {
                            let _ = tx.send(true);
                            return;
                        }
                        // Let Tauri remove the old label before creating its replacement.
                        false
                    } else {
                        true
                    }
                } else {
                    let show = backend.want_main_visible.load(Ordering::SeqCst);
                    show && ensure_main_window(&handle, &backend, show).is_some()
                };
                let _ = tx.send(result);
            }).is_err() {
                break;
            }
            if rx.await.unwrap_or(false) {
                log.event("recovered", &[("attempt", attempt as i64 + 1)]);
                return;
            }
        }
        log.mark("recovery_failed");
    });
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
