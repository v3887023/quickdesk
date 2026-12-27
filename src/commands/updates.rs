//! 检查更新、下载、安装和镜像选择的界面命令。

use super::state::AppBackend;
use super::windows::{emit_state_and_tray, emit_toast, flush_main_window_geometry};
use crate::config::save_config;
use crate::updater::{check_latest_release, download_and_prepare_update, UpdateInfo};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

pub async fn check_update_impl(
    app: &AppHandle,
    backend: &Arc<AppBackend>,
    silent: bool,
) -> Result<UpdateInfo, String> {
    crate::edition::require_standard()?;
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
    let res =
        tokio::task::spawn_blocking(move || check_latest_release(&mirror_mode, &custom_mirror))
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
    crate::edition::require_standard()?;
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
        return Err(
            "该版本未提供可直接下载的 Windows 安装包，请前往 Release 页面手动下载".to_string(),
        );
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
