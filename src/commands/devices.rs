//! 设备编辑、配对和分组。

use super::connections::refresh_online_impl;
use super::state::AppBackend;
use super::windows::emit_state_and_tray;
use crate::config::{decode_key_32, parse_pair_token, save_config, DeviceConfig};
use crate::launcher::stop_device_tunnel;
use crate::protocol::tunnel::pair_with_host;
use std::sync::Arc;
use tauri::{AppHandle, State};

fn next_free_local_port(devices: &[DeviceConfig]) -> u16 {
    let mut port = 13389u16;
    while devices.iter().any(|d| d.local_port == port) {
        port = port.saturating_add(1);
    }
    port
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

#[cfg(windows)]
pub(crate) fn should_forget_rdp_credentials(old: &DeviceConfig, new: &DeviceConfig) -> bool {
    if old.auth_mode != new.auth_mode
        || old.peer_id.trim() != new.peer_id.trim()
        || old.peer_pk_b64.trim() != new.peer_pk_b64.trim()
    {
        return true;
    }
    if (old.mode == "rdp" && new.mode == "quickview")
        || (old.mode == "quickview" && new.mode == "rdp")
    {
        return false;
    }
    old.mode == "rdp" && crate::rdp::credentials::endpoint(old) != crate::rdp::credentials::endpoint(new)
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
    crate::rdp::normalize(&mut device).map_err(|e| e.to_string())?;

    {
        let mut g = backend.config.lock().unwrap();
        if device.id.trim().is_empty() {
            device.id = format!("dev_{}", rand::random::<u32>());
        }
        if let Some(old) = g.devices.iter().find(|d| d.id == device.id) {
            if (old.auth_mode == "lan") != (device.auth_mode == "lan") {
                return Err("请新建设备来切换局域网和配对连接".into());
            }
        }
        if device.local_port == 0 && device.mode != "rustdesk" && device.auth_mode != "lan" {
            device.local_port = next_free_local_port(&g.devices);
        }
        if !device.group.is_empty() && !g.groups.iter().any(|grp| grp == &device.group) {
            g.groups.push(device.group.clone());
        }
        if let Some(ex) = g.devices.iter_mut().find(|d| d.id == device.id) {
            #[cfg(windows)]
            if should_forget_rdp_credentials(ex, &device) {
                crate::rdp::credentials::forget(&ex.id).map_err(|_| "无法移除旧目标的登录凭据".to_owned())?;
            }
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

#[cfg(windows)]
#[tauri::command]
pub fn saved_rdp_account(
    backend: State<'_, Arc<AppBackend>>,
    dev_id: String,
) -> Result<Option<crate::rdp::credentials::Account>, String> {
    let config = backend.config.lock().unwrap();
    let Some(device) = config.devices.iter().find(|d| d.id == dev_id && d.mode == "rdp") else {
        return Ok(None);
    };
    crate::rdp::credentials::account(device).map_err(|_| "无法读取 Windows 凭据".into())
}

#[cfg(windows)]
#[tauri::command]
pub fn forget_rdp_password(dev_id: String) -> Result<(), String> {
    crate::rdp::credentials::forget(&dev_id).map_err(|_| "无法删除 Windows 凭据".into())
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
        #[cfg(windows)]
        if g.devices.iter().any(|d| d.id == dev_id && d.mode == "rdp") {
            crate::rdp::credentials::forget(&dev_id).map_err(|_| "无法移除设备的登录凭据".to_owned())?;
        }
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
        let plat_lower = ps.platform.to_lowercase();
        let is_mac = plat_lower.contains("mac");
        let is_linux = plat_lower.contains("linux");
        let final_mode = if (is_mac || is_linux) && mode == "rdp" {
            "quickview".to_string()
        } else {
            mode
        };
        let (os, remote_host, remote_port) = match final_mode.as_str() {
            "vnc" => ("macos".to_string(), "127.0.0.1".to_string(), 5900),
            "ssh" => ("linux".to_string(), "127.0.0.1".to_string(), 22),
            "quickview" => (
                if is_linux {
                    "linux".to_string()
                } else if is_mac {
                    "macos".to_string()
                } else {
                    "windows".to_string()
                },
                crate::protocol::host::MAC_HOST.to_string(),
                0,
            ),
            _ => ("windows".to_string(), "127.0.0.1".to_string(), 3389),
        };
        let grp_name = group.trim().to_string();
        if !grp_name.is_empty() && !g.groups.iter().any(|grp| grp == &grp_name) {
            g.groups.push(grp_name.clone());
        }
        let new_dev = DeviceConfig {
            id: format!("dev_{}", rand::random::<u32>()),
            name: name.clone(),
            os,
            mode: final_mode,
            peer_id: ps.peer_id.clone(),
            auth_mode: "trusted_key".to_string(),
            peer_pk_b64: ps.peer_pk_b64,
            password: String::new(),
            remote_host,
            remote_port,
            local_port,
            force_relay,
            rdp_preset: "2k_fullscreen".to_string(),
            rdp_client: g.default_rdp_client.unwrap_or_default(),
            rdp_username: String::new(),
            rdp_domain: String::new(),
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
