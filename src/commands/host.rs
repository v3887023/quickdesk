//! 桌面应用的被控生命周期、授权和开机选项。

use super::state::{AppBackend, PairCodeInfo};
use super::windows::{emit_state_and_tray, emit_toast};
use crate::config::save_config;
use crate::launcher::{install_parsec_virtual_display_driver, install_windows_agent_autostart};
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

    let callbacks = HostCallbacks {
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
    };

    #[cfg(windows)]
    if !crate::edition::DEV {
        let service_installed = crate::platform::is_host_service_installed();
        let agent_alive = crate::agent::query_system_agent("status").is_some();
        if agent_alive || service_installed {
            let app_poll = app.clone();
            let back_poll = backend.clone();
            let poll_cancel = cancel.clone();
            let fallback_server = server.clone();
            let fallback_rt = host_rt.clone();
            let fallback_cb = callbacks.clone();
            tauri::async_runtime::spawn(async move {
                let mut ready = agent_alive;
                if !ready {
                    *back_poll.host_status.lock().unwrap() = "等待 SYSTEM 服务就绪…".to_string();
                    emit_state_and_tray(&app_poll, &back_poll);
                    for _ in 0..24 {
                        tokio::select! {
                            _ = poll_cancel.cancelled() => return,
                            _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
                        }
                        if tokio::task::spawn_blocking(|| crate::agent::query_system_agent("status"))
                            .await
                            .ok()
                            .flatten()
                            .is_some()
                        {
                            ready = true;
                            break;
                        }
                    }
                }
                if !ready {
                    let fallback_cancel = poll_cancel.child_token();
                    let orig_status = fallback_cb.on_status.clone();
                    let mut fallback_cb_wrapped = fallback_cb.clone();
                    fallback_cb_wrapped.on_status = Arc::new(move |online: bool, status: String| {
                        let text = if online && !status.starts_with("降级模式") {
                            format!("降级模式（无锁屏权限）· {status}")
                        } else {
                            status
                        };
                        (orig_status)(online, text);
                    });

                    let lan_shared = fallback_rt.clone();
                    let lan_cancel = fallback_cancel.clone();
                    let lan_callbacks = fallback_cb_wrapped.clone();
                    tauri::async_runtime::spawn(async move {
                        crate::win_quickview_host::run_lan_direct_server(
                            lan_shared,
                            lan_cancel,
                            lan_callbacks,
                        )
                        .await;
                    });
                    let maintain_cancel = fallback_cancel.clone();
                    let maintain_server = fallback_server.clone();
                    let maintain_rt = fallback_rt.clone();
                    let maintain_cb = fallback_cb_wrapped;
                    tauri::async_runtime::spawn(async move {
                        maintain(
                            move || maintain_server.clone(),
                            maintain_rt,
                            maintain_cancel,
                            maintain_cb,
                        )
                        .await;
                    });

                    let mut probe = tokio::time::interval(std::time::Duration::from_secs(5));
                    probe.tick().await;
                    let mut handed_over = false;
                    loop {
                        tokio::select! {
                            _ = poll_cancel.cancelled() => {
                                fallback_cancel.cancel();
                                break;
                            }
                            _ = probe.tick() => {
                                if tokio::task::spawn_blocking(|| crate::agent::query_system_agent("status"))
                                    .await
                                    .ok()
                                    .flatten()
                                    .is_some()
                                {
                                    fallback_cancel.cancel();
                                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                                    handed_over = true;
                                    break;
                                }
                            }
                        }
                    }
                    if !handed_over {
                        return;
                    }
                }

                let _ = tokio::task::spawn_blocking(|| crate::agent::query_system_agent("start"))
                    .await;
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
                loop {
                    tokio::select! {
                        _ = poll_cancel.cancelled() => break,
                        _ = ticker.tick() => {
                            let resp = tokio::task::spawn_blocking(|| crate::agent::query_system_agent("status"))
                                .await
                                .ok()
                                .flatten();
                            if let Some(v) = resp {
                                let online = v.get("online").and_then(|b| b.as_bool()).unwrap_or(false);
                                let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
                                let logs: Vec<String> = v
                                    .get("logs")
                                    .and_then(|a| serde_json::from_value(a.clone()).ok())
                                    .unwrap_or_default();
                                let sessions = v
                                    .get("sessions")
                                    .and_then(|a| serde_json::from_value(a.clone()).ok())
                                    .unwrap_or_default();
                                back_poll.host_online.store(online, Ordering::SeqCst);
                                if !status.is_empty() {
                                    *back_poll.host_status.lock().unwrap() = status;
                                }
                                *back_poll.host_logs.lock().unwrap() = logs;
                                *back_poll.active_host_sessions.lock().unwrap() = sessions;
                                emit_state_and_tray(&app_poll, &back_poll);
                            }
                        }
                    }
                }
            });
            return Ok(());
        }
    }

    #[cfg(windows)]
    if !crate::edition::DEV {
        let lan_shared = host_rt.clone();
        let lan_cancel = cancel.clone();
        let lan_callbacks = callbacks.clone();
        tauri::async_runtime::spawn(async move {
            crate::win_quickview_host::run_lan_direct_server(lan_shared, lan_cancel, lan_callbacks)
                .await;
        });
    }

    tauri::async_runtime::spawn(async move {
        maintain(move || server.clone(), host_rt, cancel, callbacks).await;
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
        #[cfg(windows)]
        if !crate::edition::DEV {
            let _ = crate::agent::query_system_agent("stop");
        }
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
    #[cfg(windows)]
    if !crate::edition::DEV {
        if let Some(v) = crate::agent::query_system_agent("pair_code") {
            if let (Some(code), Some(token), Some(remaining_secs)) = (
                v.get("code").and_then(|x| x.as_str()),
                v.get("token").and_then(|x| x.as_str()),
                v.get("remaining_secs").and_then(|x| x.as_u64()),
            ) {
                backend.host_runtime.lock().unwrap().active_pair_code =
                    Some(crate::protocol::host::ActivePairingCode {
                        code: code.to_string(),
                        expires_at: std::time::Instant::now()
                            + std::time::Duration::from_secs(remaining_secs),
                    });
                let info = PairCodeInfo {
                    token: token.to_string(),
                    code: code.to_string(),
                    remaining_secs,
                };
                emit_state_and_tray(&app, &backend);
                return Ok(info);
            }
        }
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
    #[cfg(windows)]
    if !crate::edition::DEV {
        let _ = crate::agent::query_system_agent("reload");
    }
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
    let was_running = backend.host_cancel.lock().unwrap().is_some()
        || backend.config.lock().unwrap().host.enabled;
    if install {
        stop_host_impl(&app, &backend, false);
    }
    let res = tokio::task::spawn_blocking(move || install_windows_agent_autostart(install))
        .await
        .map_err(|e| format!("{}", e))?;
    let msg = match res {
        Ok(m) => m,
        Err(e) => {
            if install && was_running {
                let _ = start_host_impl(&app, &backend);
            }
            return Err(format!("{}", e));
        }
    };
    backend.refresh_system_flags();
    if install {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let _ = start_host_impl(&app, &backend);
    } else if was_running {
        let _ = start_host_impl(&app, &backend);
    }
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}

#[tauri::command]
pub fn set_host_privacy_options(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    privacy_screen: Option<bool>,
    lock_on_disconnect: Option<bool>,
    virtual_display: Option<bool>,
) -> Result<String, String> {
    crate::edition::require_standard()?;
    let msg = {
        let mut g = backend.config.lock().unwrap();
        let mut parts = Vec::new();
        if let Some(v) = privacy_screen {
            g.host.quickview_privacy_screen = v;
            parts.push(if v {
                "已开启 QuickView 隐私屏（远控时实体屏黑屏）"
            } else {
                "已关闭 QuickView 隐私屏"
            });
        }
        if let Some(v) = lock_on_disconnect {
            g.host.quickview_lock_on_disconnect = v;
            parts.push(if v {
                "已开启 QuickView 断开后自动锁屏"
            } else {
                "已关闭 QuickView 断开后自动锁屏"
            });
        }
        if let Some(v) = virtual_display {
            g.host.quickview_virtual_display = v;
            parts.push(if v {
                "已开启 QuickView 虚拟显示器（真熄屏·任意分辨率）"
            } else {
                "已关闭 QuickView 虚拟显示器"
            });
        }
        save_config(&g).map_err(|e| format!("{e}"))?;
        parts.join("；")
    };
    #[cfg(windows)]
    if !crate::edition::DEV {
        let _ = crate::agent::query_system_agent("reload");
    }
    emit_state_and_tray(&app, &backend);
    Ok(if msg.is_empty() {
        "配置已保存".to_string()
    } else {
        msg
    })
}

#[tauri::command]
pub async fn install_virtual_display_driver(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<String, String> {
    crate::edition::require_standard()?;
    let msg = tokio::task::spawn_blocking(install_parsec_virtual_display_driver)
        .await
        .map_err(|e| format!("{e}"))?
        .map_err(|e| format!("{e}"))?;
    backend.refresh_system_flags();
    {
        let mut g = backend.config.lock().unwrap();
        g.host.quickview_virtual_display = true;
        save_config(&g).map_err(|e| format!("{e}"))?;
    }
    #[cfg(windows)]
    if !crate::edition::DEV {
        let _ = crate::agent::query_system_agent("reload");
    }
    emit_state_and_tray(&app, &backend);
    Ok(msg)
}
