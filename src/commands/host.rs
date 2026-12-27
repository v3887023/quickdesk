//! 桌面应用的被控生命周期、授权和开机选项。

use super::state::{AppBackend, PairCodeInfo};
use super::windows::{emit_state_and_tray, emit_toast};
use crate::config::save_config;
use crate::launcher::install_windows_agent_autostart;
use crate::protocol::{host::HostCallbacks, registration::maintain};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tokio_util::sync::CancellationToken;

pub fn start_host_impl(app: &AppHandle, backend: &Arc<AppBackend>) -> Result<(), String> {
    crate::edition::require_standard()?;
    stop_host_impl(app, backend, false);
    let server = {
        let mut g = backend.config.lock().unwrap();
        if g.server.id_server.trim().is_empty() || g.server.key.trim().is_empty() {
            drop(g); // emit_state_and_tray takes the config lock again in snapshot().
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
    let status_cancel = cancel.clone();
    let app_sess = app.clone();
    let back_sess = backend.clone();
    let host_rt = backend.host_runtime.clone();

    tauri::async_runtime::spawn(async move {
        maintain(
            move || server.clone(),
            host_rt,
            cancel,
            HostCallbacks {
                on_status: Arc::new(move |online, msg| {
                    if status_cancel.is_cancelled() {
                        return;
                    }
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
                    emit_toast(
                        &app_p,
                        "success",
                        format!("新设备「{}」已完成信任配对", cname),
                    );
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
    });

    Ok(())
}

pub fn stop_host_impl(app: &AppHandle, backend: &AppBackend, persist_disabled: bool) {
    if let Some(c) = backend.host_cancel.lock().unwrap().take() {
        crate::diagnostics::Span::new("host").mark(if persist_disabled {
            "stop_requested"
        } else {
            "restart_requested"
        });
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
    crate::edition::require_standard()?;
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
    crate::edition::require_standard()?;
    let msg = tokio::task::spawn_blocking(move || install_windows_agent_autostart(install))
        .await
        .map_err(|e| format!("{}", e))?
        .map_err(|e| format!("{}", e))?;
    backend.refresh_system_flags();
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}
