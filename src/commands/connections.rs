//! 在线状态、连接调度和断开。

use super::state::{AppBackend, RefreshResult};
use super::windows::{emit_state_and_tray, emit_toast};
use crate::config::{save_config, unix_now_secs};
use crate::launcher::{launch_device, stop_device_tunnel, ConnPhase};
use crate::protocol::tunnel::query_online_states;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, State};

pub async fn refresh_online_impl(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
) -> Result<RefreshResult, String> {
    #[cfg(all(windows, feature = "dev-instance"))]
    if crate::preview::active() {
        // 只读预览仅在用户主动连接时使用父目录的身份和服务器。
        return Ok(RefreshResult {
            online_count: 0,
            total_count: 0,
            rtt_ms: 0,
        });
    }
    if backend
        .refreshing_online
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("正在刷新中".to_string());
    }
    emit_state_and_tray(app, backend);

    let cfg = backend.config.lock().unwrap().clone();
    let peer_ids: Vec<String> = cfg
        .devices
        .iter()
        .filter(|d| d.auth_mode != "lan")
        .map(|d| d.peer_id.clone())
        .collect();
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

pub fn spawn_connect_device(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
    dev_id: &str,
    rdp: Option<crate::rdp::Login>,
    join: bool,
) {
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
    #[cfg(all(windows, feature = "dev-instance"))]
    let (cfg, dev) = match crate::preview::for_connection(cfg, dev) {
        Ok(pair) => pair,
        Err(message) => {
            emit_toast(app, "error", message);
            return;
        }
    };

    if join
        && (dev.mode != "rdp"
            || dev.os != "windows"
            || dev.auth_mode != "trusted_key"
            || dev.peer_pk_b64.is_empty()
            || rdp.is_some()
            || !cfg!(windows))
    {
        emit_toast(app, "error", "仅支持已配对的 Windows 远程桌面设备");
        return;
    }
    let session = if matches!(dev.mode.as_str(), "rdp" | "quickview") {
        match crate::rdp::Session::reserve(&backend.tunnels, &dev.id) {
            Ok(session) => Some(session),
            Err(e) => {
                emit_toast(app, "info", e.to_string());
                return;
            }
        }
    } else {
        None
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
    backend
        .connected
        .lock()
        .unwrap()
        .insert(dev.id.clone(), false);
    emit_toast(app, "info", format!("正在连接「{}」...", dev.name));
    emit_state_and_tray(app, backend);

    let app_n = app.clone();
    let back_n = backend.clone();
    let attempt = session.as_ref().map(|s| s.active.clone());
    let notify: crate::launcher::Notify = Arc::new(
        move |id: String, msg: String, phase: ConnPhase, mode: Option<String>| {
            // 与手动断开同步，旧会话的回调不能覆盖新会话。发 UI 事件前释放锁。
            let guard = attempt.as_ref().map(|_| back_n.tunnels.lock().unwrap());
            if let (Some(active), Some(map)) = (&attempt, &guard) {
                if !map
                    .get(&id)
                    .is_some_and(|current| Arc::ptr_eq(active, current))
                {
                    return;
                }
            }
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
                }
                ConnPhase::Idle => {
                    back_n.conn_states.lock().unwrap().remove(&id);
                    back_n.connected.lock().unwrap().insert(id.clone(), false);
                    back_n.modes.lock().unwrap().remove(&id);
                }
            }
            drop(guard);
            match phase {
                ConnPhase::Connected if !was_conn => emit_toast(&app_n, "success", msg),
                ConnPhase::Idle if msg.starts_with("连接失败") => {
                    emit_toast(&app_n, "error", msg)
                }
                ConnPhase::Idle if was_conn => emit_toast(&app_n, "info", msg),
                _ => {}
            }
            emit_state_and_tray(&app_n, &back_n);
        },
    );

    let takeover = join.then(|| super::TakeoverUi {
        app: app.clone(),
        backend: backend.clone(),
    });
    let tunnels = backend.tunnels.clone();
    let id = dev.id.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(session) = session {
            session.run(cfg, dev, rdp, notify, takeover).await;
        } else if let Err(e) = launch_device(cfg, dev, tunnels, notify.clone()).await {
            notify(id, format!("连接失败: {e:#}"), ConnPhase::Idle, None);
        }
    });
}

pub fn disconnect_device_impl(app: &AppHandle, backend: &AppBackend, dev_id: &str) {
    crate::diagnostics::Span::new("controller").mark("disconnect_requested");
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

#[tauri::command]
pub async fn refresh_online(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<RefreshResult, String> {
    refresh_online_impl(&app, &backend).await
}

#[tauri::command]
pub fn connect_device(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
    dev_id: String,
    rdp: Option<crate::rdp::Login>,
    join: Option<bool>,
) {
    spawn_connect_device(&app, &backend, &dev_id, rdp, join.unwrap_or(false));
}

#[tauri::command]
pub fn disconnect_device(app: AppHandle, backend: State<'_, Arc<AppBackend>>, dev_id: String) {
    disconnect_device_impl(&app, &backend, &dev_id);
}
