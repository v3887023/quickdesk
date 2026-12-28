#![cfg_attr(
    any(not(debug_assertions), feature = "dev-instance"),
    windows_subsystem = "windows"
)]

mod agent;
mod cli;
mod commands;
mod config;
mod diagnostics;
#[cfg(windows)]
mod webview_recovery;
mod desktop_components;
mod edition;
mod icon;
mod install;
mod launcher;
#[cfg(windows)]
mod sharing;
#[cfg(windows)]
mod win_quickview_host;
mod platform;
#[cfg(all(windows, feature = "dev-instance"))]
mod preview;
mod protocol;
#[cfg(all(windows, any(feature = "dev-instance", feature = "desktop-release")))]
mod quickview;
mod rdp;
mod updater;
mod workspace;

use crate::commands::{
    build_init_script, capture_main_window_geometry, check_update_impl, emit_state_and_tray,
    ensure_main_window, flush_main_window_geometry, rebuild_tray_menu, refresh_online_impl,
    schedule_tray_idle_cleanup, schedule_working_set_trim_if_tray_only, show_main_window_impl,
    start_host_impl, trigger_silent_refresh_if_stale, AppBackend,
};
use crate::config::{load_config, save_config};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize, WindowEvent};

fn toggle_tray_menu(
    app: &tauri::AppHandle,
    backend: &Arc<AppBackend>,
    position: PhysicalPosition<f64>,
) {
    let tray_win = match app.get_webview_window("tray-menu") {
        Some(w) => w,
        None => {
            let snap = backend.snapshot();
            let init_js = build_init_script(&snap);
            match edition::webview(app, "tray-menu", "index.html?view=tray")
                .title(format!("{} Tray", edition::NAME))
                .inner_size(316.0, 316.0)
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .visible(false)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .initialization_script(&init_js)
                .build()
            {
                Ok(w) => {
                    #[cfg(windows)]
                    {
                        let tray = w.clone();
                        webview_recovery::watch(&w, move || {
                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(webview_recovery::RETRY_DELAYS[0]).await;
                                let dead = tray.clone();
                                let _ = tray.run_on_main_thread(move || {
                                    let _ = dead.destroy();
                                });
                            });
                        });
                    }
                    w
                }
                Err(_) => return,
            }
        }
    };
    if tray_win.is_visible().unwrap_or(false) {
        let _ = tray_win.hide();
        schedule_tray_idle_cleanup(app, backend);
        return;
    }
    if let Some(last) = *backend.last_tray_blur.lock().unwrap() {
        if last.elapsed() < Duration::from_millis(180) {
            return;
        }
    }
    backend.tray_idle_seq.fetch_add(1, Ordering::SeqCst);

    let dev_count = backend.config.lock().unwrap().devices.len();
    let logical_w = 316.0f64;
    let logical_h = if dev_count == 0 {
        246.0
    } else {
        let visible_rows = dev_count.clamp(1, 6);
        ((196 + visible_rows * 46) as f64).clamp(242.0, 472.0)
    };

    let monitors = tray_win.available_monitors().unwrap_or_default();
    let target_mon = monitors
        .into_iter()
        .find(|m| {
            let p = m.position();
            let s = m.size();
            position.x >= p.x as f64
                && position.x < (p.x + s.width as i32) as f64
                && position.y >= p.y as f64
                && position.y < (p.y + s.height as i32) as f64
        })
        .or_else(|| tray_win.primary_monitor().ok().flatten());

    let (mx, my, mw, mh, m_scale) = if let Some(m) = target_mon {
        let p = m.position();
        let s = m.size();
        (p.x, p.y, s.width as i32, s.height as i32, m.scale_factor())
    } else {
        let s = tray_win.scale_factor().unwrap_or(1.0);
        (0, 0, 1920, 1080, s)
    };

    let pw = (logical_w * m_scale).round() as i32;
    let ph = (logical_h * m_scale).round() as i32;
    let x = (position.x.round() as i32 - pw / 2).clamp(mx + 4, (mx + mw - pw - 4).max(mx + 4));
    let margin = (4.0 * m_scale).round() as i32;
    let y = if position.y > (my as f64 + mh as f64 * 0.5) {
        (position.y.round() as i32 - ph - margin).clamp(my + 4, (my + mh - ph - 4).max(my + 4))
    } else {
        (position.y.round() as i32 + margin).clamp(my + 4, (my + mh - ph - 4).max(my + 4))
    };

    let _ = tray_win.set_size(PhysicalSize::new(pw as u32, ph as u32));
    let _ = tray_win.set_position(PhysicalPosition::new(x, y));
    let _ = tray_win.unminimize();
    let _ = tray_win.show();
    let _ = tray_win.set_focus();
    let _ = app.emit("tray-opened", ());
    trigger_silent_refresh_if_stale(app, backend, Duration::from_secs(5));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    #[cfg(all(windows, feature = "desktop-release"))]
    if args.get(1).is_some_and(|arg| arg == "--verify-desktop-package") {
        use desktop_components::{executable, Component};
        for component in [Component::Rdp, Component::QuickView] {
            match executable(component) {
                Ok(path) if path.is_file() => println!("{}", path.display()),
                result => {
                    eprintln!("桌面组件不可用: {result:?}");
                    std::process::exit(1);
                }
            }
        }
        return;
    }
    let preview = args.iter().any(|a| a == "--preview");
    if (preview && !cfg!(all(windows, feature = "dev-instance")))
        || (edition::DEV
            && args
                .iter()
                .skip(1)
                .any(|a| a != "--minimized" && a != "--preview"))
    {
        eprintln!("QuickDesk Dev 只支持主控界面、--preview 和 --minimized");
        std::process::exit(2);
    }
    if args.iter().any(|a| a == "--check-online") {
        std::process::exit(cli::run_check_online_cli());
    }
    if args.iter().any(|a| a == "--self-test-e2e") {
        diagnostics::start("self-test");
        let status = cli::run_self_test_e2e();
        diagnostics::finish();
        std::process::exit(status);
    }
    if args.iter().any(|a| a == "--agent") {
        diagnostics::start("agent");
        let status = agent::run_headless_agent(&args);
        diagnostics::finish();
        std::process::exit(status);
    }
    if let Some(pair_arg) = args
        .windows(2)
        .find(|w| w[0] == "--pair")
        .map(|w| w[1].clone())
    {
        std::process::exit(cli::run_pair_cli(&pair_arg));
    }

    if !edition::DEV && install::maybe_bootstrap_to_canonical_exe(&args) {
        return;
    }
    let start_minimized = args.iter().any(|a| a == "--minimized");
    let cfg = load_config();
    #[cfg(all(windows, feature = "dev-instance"))]
    let cfg = if preview {
        preview::start(cfg, start_minimized)
    } else {
        cfg
    };
    let auto_start_host = !edition::DEV && cfg.host.enabled;
    let backend = Arc::new(AppBackend::new(cfg));

    let mut context = tauri::generate_context!();
    // The single-instance plugin and WebView storage both use this identifier.
    edition::configure(&mut context);
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if edition::DEV && args.iter().any(|arg| arg == "--minimized") {
                return;
            }
            let back = app.state::<Arc<AppBackend>>();
            show_main_window_impl(app, &back);
        }))
        .manage(backend.clone())
        .setup(move |app| {
            diagnostics::start("desktop");
            let tray_img = tauri::image::Image::new_owned(icon::tray_icon_rgba_32(), 32, 32);
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(tray_img)
                .tooltip(format!("{} · 远程桌面", edition::NAME))
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button,
                        button_state: MouseButtonState::Up,
                        position,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        let back = app.state::<Arc<AppBackend>>();
                        match button {
                            MouseButton::Left => show_main_window_impl(app, &back),
                            MouseButton::Right => toggle_tray_menu(app, &back, position),
                            _ => {}
                        }
                    }
                })
                .build(app)?;

            let handle = app.handle().clone();
            let picker = handle.clone();
            let appearance = backend.clone();
            workspace::init(
                &handle,
                move || {
                    let app = picker.clone();
                    let _ = picker.run_on_main_thread(move || {
                        let back = app.state::<Arc<AppBackend>>();
                        show_main_window_impl(&app, &back);
                        let _ = app.emit_to("main", "workspace-devices", ());
                    });
                },
                move || commands::resolve_effective_dark(&appearance.config.lock().unwrap().theme),
                backend.bg_cancel.clone(),
            );
            let init_snap = backend.snapshot();
            rebuild_tray_menu(&handle, &init_snap);

            if auto_start_host {
                let _ = start_host_impl(&handle, &backend);
            }

            // Load Windows registry/Task Scheduler flags asynchronously off the UI critical path
            let flag_app = handle.clone();
            let flag_back = backend.clone();
            tauri::async_runtime::spawn(async move {
                let back_read = flag_back.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    #[cfg(windows)]
                    if let Ok(exe) = std::env::current_exe() {
                        if !edition::DEV && install::is_installed_mode(&exe) {
                            platform::sync_user_autostart_if_mismatched();
                            updater::cleanup_update_backup(&exe);
                            *back_read.last_update_error.lock().unwrap() =
                                updater::consume_last_update_error();
                            let _ = install::ensure_start_menu_shortcut(&exe, false);
                        }
                    }
                    back_read.refresh_system_flags();
                })
                .await;
                emit_state_and_tray(&flag_app, &flag_back);
            });

            // Background 30s online & RTT refresh loop
            let bg_app = handle.clone();
            let bg_back = backend.clone();
            let bg_cancel = backend.bg_cancel.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = refresh_online_impl(&bg_app, &bg_back).await;
                let mut ticker = tokio::time::interval(Duration::from_secs(30));
                ticker.tick().await;
                loop {
                    tokio::select! {
                        _ = bg_cancel.cancelled() => break,
                        _ = ticker.tick() => {
                            let enabled = bg_back.config.lock().unwrap().auto_refresh_online;
                            let any_visible = bg_app
                                .webview_windows()
                                .values()
                                .any(|w| w.is_visible().unwrap_or(false));
                            if enabled && any_visible {
                                let _ = refresh_online_impl(&bg_app, &bg_back).await;
                            }
                        }
                    }
                }
            });

            // Silent background update check 4s after startup
            if backend.config.lock().unwrap().auto_check_update {
                let upd_app = handle.clone();
                let upd_back = backend.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(4)).await;
                    let _ = check_update_impl(&upd_app, &upd_back, true).await;
                });
            }

            if !start_minimized {
                let _ = ensure_main_window(&handle, &backend, true);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let label = window.label();
            if label == "tray-menu" {
                let app = window.app_handle().clone();
                let back = window.state::<Arc<AppBackend>>();
                match event {
                    WindowEvent::Focused(false) => {
                        *back.last_tray_blur.lock().unwrap() = Some(Instant::now());
                        let _ = window.hide();
                        schedule_tray_idle_cleanup(&app, &back);
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = window.hide();
                        schedule_tray_idle_cleanup(&app, &back);
                    }
                    _ => {}
                }
                return;
            }
            if label == "main" {
                let app = window.app_handle().clone();
                let back = window.state::<Arc<AppBackend>>();
                match event {
                    WindowEvent::ThemeChanged(_) => workspace::refresh_theme(),
                    WindowEvent::Focused(true) => {
                        trigger_silent_refresh_if_stale(&app, &back, Duration::from_secs(5));
                    }
                    WindowEvent::Resized(_) => {
                        if capture_main_window_geometry(&app, &back) {
                            let seq = back.resize_save_seq.fetch_add(1, Ordering::SeqCst) + 1;
                            let back_c = back.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(350)).await;
                                if back_c.resize_save_seq.load(Ordering::SeqCst) == seq {
                                    let cfg = back_c.config.lock().unwrap().clone();
                                    let _ = save_config(&cfg);
                                }
                            });
                        }
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        flush_main_window_geometry(&app, &back);
                        let min_to_tray = back.config.lock().unwrap().minimize_to_tray;
                        if !back.allow_exit.load(Ordering::SeqCst)
                            && !min_to_tray
                            && workspace::has_views()
                        {
                            // 关闭设备列表不应连带结束仍在使用的远程桌面。
                            api.prevent_close();
                            let _ = window.minimize();
                        } else if !back.allow_exit.load(Ordering::SeqCst) && min_to_tray {
                            if back.update_installing.load(Ordering::SeqCst) {
                                api.prevent_close();
                                let _ = window.hide();
                            } else {
                                if app.get_webview_window("tray-menu").is_some() {
                                    schedule_tray_idle_cleanup(&app, &back);
                                }
                            }
                        } else {
                            back.allow_exit.store(true, Ordering::SeqCst);
                            back.shutdown_all();
                            app.exit(0);
                        }
                    }
                    WindowEvent::Destroyed => {
                        schedule_working_set_trim_if_tray_only(&app);
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::refresh_online,
            commands::connect_device,
            commands::answer_takeover,
            workspace::focus_remote_tab,
            workspace::show_display_settings,
            #[cfg(all(windows, feature = "tauri-workspace"))]
            workspace::lab::workspace_lab,
            commands::disconnect_device,
            commands::set_device_preset,
            commands::toggle_device_pin,
            commands::save_device,
            commands::delete_device,
            #[cfg(windows)]
            commands::saved_rdp_account,
            #[cfg(windows)]
            commands::forget_rdp_password,
            commands::pair_device,
            commands::start_host,
            commands::stop_host,
            commands::generate_pair_code,
            commands::remove_trusted_client,
            commands::install_host_autostart,
            commands::install_virtual_display_driver,
            commands::set_host_privacy_options,
            commands::set_rdp_gpu,
            commands::set_rdp_disconnect_guard,
            commands::set_rdp_60fps,
            commands::parse_rustdesk_config,
            commands::import_local_rustdesk,
            commands::save_server_settings,
            commands::sync_autostart_path,
            commands::open_install_dir,
            commands::update_general_settings,
            commands::set_default_rdp_client,
            commands::set_rdp_keep_animations,
            #[cfg(all(windows, feature = "tauri-workspace"))]
            workspace::lab::shortcuts::set_workspace_shortcuts,
            commands::add_group,
            commands::rename_group,
            commands::delete_group,
            commands::read_clipboard,
            commands::show_main_window,
            commands::hide_tray_menu,
            commands::check_update,
            commands::install_update,
            commands::save_update_mirror,
            commands::open_url,
            commands::main_window_ready,
            commands::quit_app,
        ])
        .build(context)
        .expect("error while running QuickDesk")
        .run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                let back = app_handle.state::<Arc<AppBackend>>();
                if !back.allow_exit.load(Ordering::SeqCst) {
                    api.prevent_exit();
                }
            }
        });
    diagnostics::finish();
}
