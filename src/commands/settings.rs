//! 本地偏好、服务器配置和系统设置。

use super::connections::refresh_online_impl;
use super::host::start_host_impl;
use super::state::AppBackend;
use super::windows::{emit_state_and_tray, resolve_effective_dark};
use crate::config::{
    import_from_local_rustdesk, parse_rustdesk_config_str, save_config, ServerConfig,
};
use crate::launcher::{
    set_windows_rdp_60fps, set_windows_rdp_disconnect_guard, set_windows_rdp_gpu,
};
use crate::platform::{apply_mstsc_options, set_user_autostart, RdpClientOptions};
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub async fn set_rdp_gpu(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    enabled: bool,
) -> Result<String, String> {
    crate::edition::require_standard()?;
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
    crate::edition::require_standard()?;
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
    crate::edition::require_standard()?;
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
    crate::edition::require_standard()?;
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
    crate::edition::require_standard()?;
    let result = if crate::platform::is_user_autostart_enabled() {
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
    if !crate::edition::DEV
        && (autostart != flags.autostart_enabled || (autostart && flags.autostart_path_mismatch))
    {
        set_user_autostart(autostart).map_err(|e| format!("{}", e))?;
        backend.refresh_system_flags();
    }
    let audio = if rdp_audio_mode <= 2 {
        rdp_audio_mode
    } else {
        0
    };
    {
        let mut g = backend.config.lock().unwrap();
        g.minimize_to_tray = minimize_to_tray;
        g.auto_refresh_online = auto_refresh_online;
        g.auto_check_update = !crate::edition::DEV && auto_check_update;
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
    crate::workspace::refresh_theme();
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
pub fn set_default_rdp_client(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    client: Option<crate::rdp::Client>,
) -> Result<(), String> {
    {
        let mut config = backend.config.lock().unwrap();
        let previous = config.default_rdp_client;
        config.default_rdp_client = client;
        if let Err(error) = save_config(&config) {
            config.default_rdp_client = previous;
            return Err(error.to_string());
        }
    }
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn set_rdp_keep_animations(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    enabled: bool,
) -> Result<(), String> {
    {
        let mut config = backend.config.lock().unwrap();
        let previous = config.rdp_keep_animations;
        config.rdp_keep_animations = enabled;
        if let Err(error) = save_config(&config) {
            config.rdp_keep_animations = previous;
            return Err(error.to_string());
        }
    }
    emit_state_and_tray(&app, &backend);
    Ok(())
}

#[tauri::command]
pub fn read_clipboard() -> Result<String, String> {
    crate::edition::require_standard()?;
    crate::platform::read_clipboard_text().map_err(|e| format!("{}", e))
}
