#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod config;
mod icon;
mod install;
mod launcher;
mod platform;
mod protocol;
mod updater;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize, WindowEvent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::commands::{
    build_init_script, capture_main_window_geometry, check_update_impl, emit_state_and_tray,
    ensure_main_window, flush_main_window_geometry, rebuild_tray_menu, refresh_online_impl,
    schedule_tray_idle_cleanup, schedule_working_set_trim_if_tray_only, show_main_window_impl,
    start_host_impl, trigger_silent_refresh_if_stale, AppBackend,
};
use crate::config::{
    decode_key_32, default_host_id, get_computer_name, import_from_local_rustdesk, load_config,
    save_config,
};
use crate::protocol::crypto::generate_ed25519_keypair;
use crate::protocol::host::{make_host_runtime_state, run_host_agent, HostCallbacks};
use crate::protocol::tunnel::{
    connect_port_forward, pair_with_host, query_online_states, PeerAuth,
};

fn run_check_online_cli() -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let arg_id = std::env::args()
        .skip_while(|a| a != "--check-online")
        .nth(1);
    let res = rt.block_on(async {
        let cfg = load_config();
        let (server, maybe_local_id) = match import_from_local_rustdesk() {
            Ok((s, id)) => (s, id),
            Err(_) => (cfg.server.clone(), None),
        };
        if server.id_server.trim().is_empty() {
            anyhow::bail!("No server config found in quickdesk.json or local RustDesk config");
        }
        let target_id = arg_id
            .or(maybe_local_id)
            .or_else(|| cfg.devices.first().map(|d| d.peer_id.clone()))
            .ok_or_else(|| anyhow::anyhow!("No peer ID available for online smoke test"))?;
        let states =
            query_online_states(&server, &cfg.my_id, std::slice::from_ref(&target_id)).await?;
        let online = *states.get(&target_id).unwrap_or(&false);
        Ok::<_, anyhow::Error>(serde_json::json!({
            "server": server.id_server,
            "queried_id_suffix": target_id.chars().rev().take(3).collect::<String>().chars().rev().collect::<String>(),
            "online": online
        }))
    });

    match res {
        Ok(val) => {
            println!("{}", serde_json::to_string_pretty(&val).unwrap());
            0
        }
        Err(e) => {
            eprintln!("check-online failed: {}", e);
            1
        }
    }
}

/// Live end-to-end test over the real hbbs/hbbr server.
fn run_self_test_e2e() -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let res = rt.block_on(async {
        let cfg = load_config();
        let server = match import_from_local_rustdesk() {
            Ok((s, _)) => s,
            Err(_) => cfg.server.clone(),
        };
        if server.id_server.trim().is_empty() || server.key.trim().is_empty() {
            anyhow::bail!("No server config found for E2E test");
        }

        let echo_listener = TcpListener::bind("127.0.0.1:0").await?;
        let echo_port = echo_listener.local_addr()?.port() as i32;
        tokio::spawn(async move {
            if let Ok((mut s, _)) = echo_listener.accept().await {
                let mut buf = [0u8; 256];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                    let _ = s.flush().await;
                }
            }
        });

        let host_id = default_host_id();
        let (host_sk, _) = generate_ed25519_keypair();
        let mut host_state = make_host_runtime_state(
            host_id.clone(),
            Uuid::new_v4().as_bytes().to_vec(),
            host_sk,
            "QuickDesk-E2E-Host".to_string(),
            vec![echo_port],
            String::new(),
            Vec::new(),
        );
        let pair_code = host_state.generate_pairing_code(120);
        let host_shared = Arc::new(Mutex::new(host_state));
        let cancel = CancellationToken::new();

        let (online_tx, online_rx) = tokio::sync::oneshot::channel::<()>();
        let online_tx = Arc::new(Mutex::new(Some(online_tx)));
        let host_task = tokio::spawn(run_host_agent(
            server.clone(),
            host_shared.clone(),
            cancel.clone(),
            HostCallbacks {
                on_status: Arc::new(move |is_online, _msg| {
                    if is_online {
                        if let Some(tx) = online_tx.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                    }
                }),
                on_paired: Arc::new(|_| {}),
                on_log: Arc::new(|line| {
                    eprintln!("[host] {}", line);
                }),
                on_session_change: Arc::new(|_, _| {}),
            },
        ));

        tokio::time::timeout(Duration::from_secs(10), online_rx)
            .await
            .map_err(|_| anyhow::anyhow!("Host registration timed out"))??;

        let states = query_online_states(&server, "qd-e2e-ctrl", std::slice::from_ref(&host_id)).await?;
        let is_online = *states.get(&host_id).unwrap_or(&false);
        if !is_online {
            anyhow::bail!("Host registered but OnlineRequest returned offline");
        }

        let (client_sk, _) = generate_ed25519_keypair();
        let pair_res = pair_with_host(
            &server,
            "qd-e2e-ctrl",
            "QuickDesk-E2E-Client",
            client_sk,
            &host_id,
            &pair_code,
            true,
        )
        .await
        .map_err(|e| anyhow::anyhow!("pair_with_host failed: {:#}", e))?;

        let peer_pk = decode_key_32(&pair_res.peer_pk_b64)?;

        let auth = PeerAuth::TrustedKey {
            client_sk,
            client_name: "QuickDesk-E2E-Client".to_string(),
            expected_peer_pk: Some(peer_pk),
        };
        let (mut tunnel_stream, leftover, mode) = connect_port_forward(
            &server,
            "qd-e2e-ctrl",
            &host_id,
            &auth,
            "127.0.0.1",
            echo_port,
            true,
        )
        .await?;

        let payload = b"QUICKDESK_E2E_OK";
        tunnel_stream.write_all(payload).await?;
        tunnel_stream.flush().await?;

        let mut received = leftover;
        let mut tmp = [0u8; 64];
        while received.len() < payload.len() {
            let n = tokio::time::timeout(Duration::from_secs(5), tunnel_stream.read(&mut tmp))
                .await
                .map_err(|_| anyhow::anyhow!("Timed out reading echoed payload"))??;
            if n == 0 {
                break;
            }
            received.extend_from_slice(&tmp[..n]);
        }

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), host_task).await;

        if received != payload {
            anyhow::bail!("Echo mismatch: got {:?}", String::from_utf8_lossy(&received));
        }

        Ok::<_, anyhow::Error>(serde_json::json!({
            "server": server.id_server,
            "host_online_check": is_online,
            "paired_hostname": pair_res.hostname,
            "tunnel_mode": mode,
            "echo_verified": true
        }))
    });

    match res {
        Ok(val) => {
            println!("{}", serde_json::to_string_pretty(&val).unwrap());
            0
        }
        Err(e) => {
            eprintln!("E2E self-test failed: {:#}", e);
            1
        }
    }
}

fn run_headless_agent(args: &[String]) -> i32 {
    let pair_token_file = args
        .windows(2)
        .find(|w| w[0] == "--pair-token-file")
        .map(|w| w[1].clone());

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(async {
        let cfg = load_config();
        let Ok(host_sk) = decode_key_32(&cfg.host.host_sk_b64) else {
            return 1;
        };
        let host_uuid = Uuid::parse_str(&cfg.host.host_uuid)
            .map(|u| u.as_bytes().to_vec())
            .unwrap_or_else(|_| Uuid::new_v4().as_bytes().to_vec());
        let mut state = make_host_runtime_state(
            cfg.host.host_id.clone(),
            host_uuid,
            host_sk,
            get_computer_name(),
            cfg.host.allowed_ports.clone(),
            cfg.host.fallback_password.clone(),
            cfg.host.trusted_clients.clone(),
        );
        if let Some(ref pfile) = pair_token_file {
            let code = state.generate_pairing_code(300);
            let token = format!("QD-{}-{}", cfg.host.host_id, code);
            let _ = std::fs::write(pfile, format!("{}\n", token));
        }
        let shared = Arc::new(Mutex::new(state));

        let cfg_arc = Arc::new(Mutex::new(cfg.clone()));
        let cancel = CancellationToken::new();

        let shared_sync = shared.clone();
        let cfg_sync = cfg_arc.clone();
        let cancel_sync = cancel.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = cancel_sync.cancelled() => break,
                    _ = ticker.tick() => {
                        let fresh = load_config();
                        {
                            let mut s = shared_sync.lock().unwrap();
                            s.trusted_clients = fresh.host.trusted_clients.clone();
                            s.allowed_ports = fresh.host.allowed_ports.clone();
                            s.fallback_password = fresh.host.fallback_password.clone();
                        }
                        *cfg_sync.lock().unwrap() = fresh;
                    }
                }
            }
        });

        loop {
            let server = cfg_arc.lock().unwrap().server.clone();
            if server.id_server.trim().is_empty() || server.key.trim().is_empty() {
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }
            let cfg_pair = cfg_arc.clone();
            let _ = run_host_agent(
                server,
                shared.clone(),
                cancel.clone(),
                HostCallbacks {
                    on_status: Arc::new(|_, _| {}),
                    on_paired: Arc::new(move |tc| {
                        let mut g = cfg_pair.lock().unwrap();
                        g.host.trusted_clients.retain(|c| c.public_key != tc.public_key);
                        g.host.trusted_clients.push(tc);
                        let _ = save_config(&g);
                    }),
                    on_log: Arc::new(|_| {}),
                    on_session_change: Arc::new(|_, _| {}),
                },
            )
            .await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    })
}

fn run_pair_cli(token: &str) -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let res = rt.block_on(async {
        let mut cfg = load_config();
        let (peer_id, code) = config::parse_pair_token(token)?;
        let client_sk = decode_key_32(&cfg.client_sk_b64)?;
        let pair_res = pair_with_host(
            &cfg.server,
            &cfg.my_id,
            &cfg.client_name,
            client_sk,
            &peer_id,
            &code,
            true,
        )
        .await?;
        let next_port = cfg
            .devices
            .iter()
            .filter_map(|d| if d.local_port >= 13389 { Some(d.local_port) } else { None })
            .max()
            .map(|p| p + 1)
            .unwrap_or(13389);
        cfg.devices.retain(|d| d.peer_id != pair_res.peer_id);
        let dev = config::DeviceConfig {
            id: format!("dev_{}", rand::random::<u32>()),
            name: pair_res.hostname.clone(),
            os: "windows".to_string(),
            mode: "rdp".to_string(),
            peer_id: pair_res.peer_id.clone(),
            auth_mode: "trusted_key".to_string(),
            peer_pk_b64: pair_res.peer_pk_b64.clone(),
            password: String::new(),
            remote_host: "127.0.0.1".to_string(),
            remote_port: 3389,
            local_port: next_port,
            force_relay: true,
            rdp_preset: "fullscreen_auto".to_string(),
            rdp_width: 0,
            rdp_height: 0,
            rdp_fullscreen: true,
            custom_cmd: String::new(),
            pinned: false,
            group: String::new(),
            last_connected_ts: 0,
        };
        cfg.devices.push(dev);
        save_config(&cfg)?;
        Ok::<_, anyhow::Error>(serde_json::json!({
            "paired": true,
            "peer_id": pair_res.peer_id,
            "hostname": pair_res.hostname,
            "local_port": next_port
        }))
    });
    match res {
        Ok(val) => {
            println!("{}", serde_json::to_string_pretty(&val).unwrap());
            0
        }
        Err(e) => {
            eprintln!("Pair failed: {:#}", e);
            1
        }
    }
}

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
            match tauri::WebviewWindowBuilder::new(
                app,
                "tray-menu",
                tauri::WebviewUrl::App("index.html?view=tray".into()),
            )
            .title("QuickDesk Tray")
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
                Ok(w) => w,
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
    if args.iter().any(|a| a == "--check-online") {
        std::process::exit(run_check_online_cli());
    }
    if args.iter().any(|a| a == "--self-test-e2e") {
        std::process::exit(run_self_test_e2e());
    }
    if args.iter().any(|a| a == "--agent") {
        std::process::exit(run_headless_agent(&args));
    }
    if let Some(pair_arg) = args.windows(2).find(|w| w[0] == "--pair").map(|w| w[1].clone()) {
        std::process::exit(run_pair_cli(&pair_arg));
    }
    if install::maybe_bootstrap_to_canonical_exe(&args) {
        std::process::exit(0);
    }

    let start_minimized = args.iter().any(|a| a == "--minimized");
    let cfg = load_config();
    let auto_start_host = cfg.host.enabled;
    let backend = Arc::new(AppBackend::new(cfg));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let back = app.state::<Arc<AppBackend>>();
            show_main_window_impl(app, &back);
        }))
        .manage(backend.clone())
        .setup(move |app| {
            let tray_img = tauri::image::Image::new_owned(icon::tray_icon_rgba_32(), 32, 32);
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(tray_img)
                .tooltip("QuickDesk · 极速远程桌面")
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
                        if install::is_installed_mode(&exe) {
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
                        if !back.allow_exit.load(Ordering::SeqCst) && min_to_tray {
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
            commands::disconnect_device,
            commands::set_device_preset,
            commands::toggle_device_pin,
            commands::save_device,
            commands::delete_device,
            commands::pair_device,
            commands::start_host,
            commands::stop_host,
            commands::generate_pair_code,
            commands::remove_trusted_client,
            commands::install_host_autostart,
            commands::set_rdp_gpu,
            commands::set_rdp_disconnect_guard,
            commands::set_rdp_60fps,
            commands::parse_rustdesk_config,
            commands::import_local_rustdesk,
            commands::save_server_settings,
            commands::update_general_settings,
            commands::sync_autostart_path,
            commands::open_install_dir,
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
        .build(tauri::generate_context!())
        .expect("error while running QuickDesk")
        .run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                let back = app_handle.state::<Arc<AppBackend>>();
                if !back.allow_exit.load(Ordering::SeqCst) {
                    api.prevent_exit();
                }
            }
        });
}
