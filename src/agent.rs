//! 无界面 SYSTEM 被控守护进程：同时托管中继注册、局域网 21188 直连服务与命名管道控制。
use crate::config::{decode_key_32, get_computer_name, load_config, save_config, AppConfig};
use crate::protocol::host::{
    make_host_runtime_state, HostCallbacks, HostRuntimeState, HostSessionInfo,
};
use crate::protocol::registration::maintain;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct AgentPairCode {
    pub code: String,
    pub token: String,
    pub remaining_secs: u64,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct AgentSnapshot {
    pub online: bool,
    pub running: bool,
    pub status: String,
    pub logs: Vec<String>,
    pub sessions: Vec<HostSessionInfo>,
    pub pair_code: Option<AgentPairCode>,
}

#[cfg(windows)]
mod pipe {
    use super::{AgentPairCode, AgentSnapshot};
    use crate::config::{load_config, AppConfig};
    use crate::protocol::host::HostRuntimeState;
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;

    const PIPE_NAME: &str = r"\\.\pipe\QuickDeskHostControl";
    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: u32,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: i32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *const SecurityAttributes,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(h_named_pipe: Handle) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    pub fn query_system_agent(cmd: &str) -> Option<serde_json::Value> {
        let wide: Vec<u16> = std::ffi::OsStr::new(PIPE_NAME)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut f = OpenOptions::new().read(true).write(true).open(PIPE_NAME).ok();
        if f.is_none() {
            unsafe {
                WaitNamedPipeW(wide.as_ptr(), 80);
            }
            f = OpenOptions::new().read(true).write(true).open(PIPE_NAME).ok();
        }
        let mut file = f?;
        let req = serde_json::json!({ "cmd": cmd }).to_string() + "\n";
        file.write_all(req.as_bytes()).ok()?;
        file.flush().ok()?;
        let mut line = String::new();
        BufReader::new(file).read_line(&mut line).ok()?;
        serde_json::from_str(line.trim()).ok()
    }

    pub fn spawn_pipe_server(
        shared: Arc<Mutex<HostRuntimeState>>,
        cfg_arc: Arc<Mutex<AppConfig>>,
        snap: Arc<Mutex<AgentSnapshot>>,
        want_running: Arc<AtomicBool>,
        restart_requested: Arc<AtomicBool>,
        wake: Arc<Notify>,
    ) {
        std::thread::Builder::new()
            .name("agent-pipe".into())
            .spawn(move || {
                let pipe_wide: Vec<u16> = std::ffi::OsStr::new(PIPE_NAME)
                    .encode_wide()
                    .chain(Some(0))
                    .collect();
                // Allow SYSTEM, Builtin Admins, and Interactive Users to read/write the control pipe.
                let sddl_wide: Vec<u16> = std::ffi::OsStr::new("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)")
                    .encode_wide()
                    .chain(Some(0))
                    .collect();

                loop {
                    let mut sd: *mut c_void = null_mut();
                    let ok_sd = unsafe {
                        ConvertStringSecurityDescriptorToSecurityDescriptorW(
                            sddl_wide.as_ptr(),
                            1,
                            &mut sd,
                            null_mut(),
                        )
                    };
                    let sa = SecurityAttributes {
                        n_length: std::mem::size_of::<SecurityAttributes>() as u32,
                        lp_security_descriptor: if ok_sd != 0 { sd } else { null_mut() },
                        b_inherit_handle: 0,
                    };
                    let h = unsafe {
                        CreateNamedPipeW(
                            pipe_wide.as_ptr(),
                            0x0000_0003, // PIPE_ACCESS_DUPLEX
                            0x0000_0000, // PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT
                            4,
                            16384,
                            4096,
                            1000,
                            &sa,
                        )
                    };
                    if ok_sd != 0 && !sd.is_null() {
                        unsafe {
                            LocalFree(sd);
                        }
                    }
                    if h.is_null() || h == INVALID_HANDLE_VALUE {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                        continue;
                    }
                    let connected = unsafe { ConnectNamedPipe(h, null_mut()) != 0 }
                        || std::io::Error::last_os_error().raw_os_error() == Some(535);
                    if !connected {
                        unsafe {
                            CloseHandle(h);
                        }
                        continue;
                    }

                    let mut file = unsafe { std::fs::File::from_raw_handle(h) };
                    let mut should_exit_pipe = false;
                    let mut buf = [0u8; 1024];
                    if let Ok(n) = file.read(&mut buf) {
                        if let Ok(req) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) {
                            let cmd = req.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
                            let resp = match cmd {
                                "pair_code" => {
                                    let mut s = shared.lock().unwrap();
                                    let code = s.generate_pairing_code(300);
                                    let info = AgentPairCode {
                                        token: format!("QD-{}-{}", s.host_id, code),
                                        code,
                                        remaining_secs: 300,
                                    };
                                    serde_json::to_value(info).unwrap_or_default()
                                }
                                "reload" => {
                                    let fresh = load_config();
                                    {
                                        let mut s = shared.lock().unwrap();
                                        s.trusted_clients = fresh.host.trusted_clients.clone();
                                        s.allowed_ports = fresh.host.allowed_ports.clone();
                                        s.fallback_password = fresh.host.fallback_password.clone();
                                    }
                                    *cfg_arc.lock().unwrap() = fresh;
                                    serde_json::json!({ "ok": true })
                                }
                                "start" => {
                                    want_running.store(true, Ordering::SeqCst);
                                    wake.notify_one();
                                    serde_json::json!({ "ok": true })
                                }
                                "stop" => {
                                    want_running.store(false, Ordering::SeqCst);
                                    wake.notify_one();
                                    serde_json::json!({ "ok": true })
                                }
                                "restart" => {
                                    restart_requested.store(true, Ordering::SeqCst);
                                    want_running.store(false, Ordering::SeqCst);
                                    wake.notify_one();
                                    should_exit_pipe = true;
                                    serde_json::json!({ "ok": true })
                                }
                                _ => {
                                    let mut cur = snap.lock().unwrap().clone();
                                    cur.pair_code = shared
                                        .lock()
                                        .unwrap()
                                        .current_valid_pair_code()
                                        .map(|(code, remaining_secs)| AgentPairCode {
                                            token: format!(
                                                "QD-{}-{}",
                                                cfg_arc.lock().unwrap().host.host_id,
                                                code
                                            ),
                                            code,
                                            remaining_secs,
                                        });
                                    serde_json::to_value(cur).unwrap_or_default()
                                }
                            };
                            let out = resp.to_string() + "\n";
                            let _ = file.write_all(out.as_bytes());
                            let _ = file.flush();
                        }
                    }
                    let raw = std::os::windows::io::IntoRawHandle::into_raw_handle(file);
                    unsafe {
                        DisconnectNamedPipe(raw);
                        CloseHandle(raw);
                    }
                    if should_exit_pipe {
                        break;
                    }
                }
            })
            .ok();
    }
}

#[cfg(not(windows))]
mod pipe {
    use super::AgentSnapshot;
    use crate::config::AppConfig;
    use crate::protocol::host::HostRuntimeState;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;

    pub fn query_system_agent(_cmd: &str) -> Option<serde_json::Value> {
        None
    }

    pub fn spawn_pipe_server(
        _shared: Arc<Mutex<HostRuntimeState>>,
        _cfg_arc: Arc<Mutex<AppConfig>>,
        _snap: Arc<Mutex<AgentSnapshot>>,
        _want_running: Arc<AtomicBool>,
        _restart_requested: Arc<AtomicBool>,
        _wake: Arc<Notify>,
    ) {
    }
}

pub(crate) use pipe::query_system_agent;

#[cfg(windows)]
fn trigger_agent_restart_task() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let pid = std::process::id();
    let script = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$inner = @'
$p = {pid}
Wait-Process -Id $p -Timeout 10 -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 200
for ($i = 0; $i -lt 30; $i++) {{
    $t = Get-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent' -ErrorAction SilentlyContinue
    if (!$t) {{ break }}
    if ($t.State -ne 'Running') {{
        Start-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent' -ErrorAction SilentlyContinue
        break
    }}
    Start-Sleep -Milliseconds 150
}}
Unregister-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgentRestart' -Confirm:$false -ErrorAction SilentlyContinue
'@
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($inner))
$action = New-ScheduledTaskAction -Execute 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand $enc"
$principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\SYSTEM' -LogonType ServiceAccount -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 2)
Register-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgentRestart' -Action $action -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgentRestart'
"#
    );
    let _ = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

pub(crate) fn run_headless_agent(args: &[String]) -> i32 {
    let pair_token_file = args
        .windows(2)
        .find(|w| w[0] == "--pair-token-file")
        .map(|w| w[1].clone());

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let (code, should_restart) = rt.block_on(async {
        let cfg = load_config();
        let Ok(host_sk) = decode_key_32(&cfg.host.host_sk_b64) else {
            return (1, false);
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
        let snap = Arc::new(Mutex::new(AgentSnapshot {
            online: false,
            running: true,
            status: "SYSTEM 服务启动中…".to_string(),
            logs: Vec::new(),
            sessions: Vec::new(),
            pair_code: None,
        }));
        let want_running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let restart_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wake = Arc::new(Notify::new());

        pipe::spawn_pipe_server(
            shared.clone(),
            cfg_arc.clone(),
            snap.clone(),
            want_running.clone(),
            restart_requested.clone(),
            wake.clone(),
        );

        #[cfg(windows)]
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(exe) = std::env::current_exe() {
                crate::updater::cleanup_update_backup(&exe);
            }
        });

        let shared_sync = shared.clone();
        let cfg_sync = cfg_arc.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let fresh = load_config();
                {
                    let mut s = shared_sync.lock().unwrap();
                    s.trusted_clients = fresh.host.trusted_clients.clone();
                    s.allowed_ports = fresh.host.allowed_ports.clone();
                    s.fallback_password = fresh.host.fallback_password.clone();
                }
                *cfg_sync.lock().unwrap() = fresh;
            }
        });

        loop {
            if restart_requested.load(std::sync::atomic::Ordering::SeqCst) {
                return (0, true);
            }
            while !want_running.load(std::sync::atomic::Ordering::SeqCst) {
                if restart_requested.load(std::sync::atomic::Ordering::SeqCst) {
                    return (0, true);
                }
                {
                    let mut s = snap.lock().unwrap();
                    s.running = false;
                    s.online = false;
                    s.sessions.clear();
                    s.status = "SYSTEM 服务已暂停".to_string();
                }
                wake.notified().await;
                if restart_requested.load(std::sync::atomic::Ordering::SeqCst) {
                    return (0, true);
                }
            }

            {
                let mut s = snap.lock().unwrap();
                s.running = true;
            }

            let cancel = CancellationToken::new();
            let snap_s = snap.clone();
            let cfg_pair = cfg_arc.clone();
            let snap_l = snap.clone();
            let snap_sess = snap.clone();
            let status_cancel = cancel.clone();

            let callbacks = HostCallbacks {
                on_status: Arc::new(move |online, msg| {
                    if status_cancel.is_cancelled() {
                        return;
                    }
                    let mut s = snap_s.lock().unwrap();
                    s.online = online;
                    s.status = format!("SYSTEM 服务 · {msg}");
                }),
                on_paired: Arc::new(move |tc| {
                    let mut g = cfg_pair.lock().unwrap();
                    g.host
                        .trusted_clients
                        .retain(|c| c.public_key != tc.public_key);
                    g.host.trusted_clients.push(tc);
                    let _ = save_config(&g);
                }),
                on_log: Arc::new(move |line| {
                    let mut s = snap_l.lock().unwrap();
                    s.logs.push(line);
                    if s.logs.len() > 20 {
                        s.logs.remove(0);
                    }
                }),
                on_session_change: Arc::new(move |sid, maybe_info| {
                    let mut s = snap_sess.lock().unwrap();
                    s.sessions.retain(|x| x.session_id != sid);
                    if let Some(info) = maybe_info {
                        s.sessions.push(info);
                    }
                }),
            };

            #[cfg(windows)]
            let lan_task = {
                let lan_shared = shared.clone();
                let lan_cancel = cancel.clone();
                let lan_cb = callbacks.clone();
                Some(tokio::spawn(async move {
                    crate::win_quickview_host::run_lan_direct_server(lan_shared, lan_cancel, lan_cb)
                        .await;
                }))
            };
            #[cfg(not(windows))]
            let lan_task: Option<tokio::task::JoinHandle<()>> = None;

            let srv_cfg = cfg_arc.clone();
            let main_shared = shared.clone();
            let main_cancel = cancel.clone();
            let mut host_task = tokio::spawn(async move {
                maintain(
                    move || srv_cfg.lock().unwrap().server.clone(),
                    main_shared,
                    main_cancel,
                    callbacks,
                )
                .await;
            });

            loop {
                tokio::select! {
                    _ = &mut host_task => {
                        cancel.cancel();
                        if let Some(lt) = lan_task {
                            let _ = tokio::time::timeout(Duration::from_secs(2), lt).await;
                        }
                        break;
                    }
                    _ = wake.notified() => {
                        if !want_running.load(std::sync::atomic::Ordering::SeqCst)
                            || restart_requested.load(std::sync::atomic::Ordering::SeqCst)
                        {
                            cancel.cancel();
                            let _ = tokio::time::timeout(Duration::from_secs(2), host_task).await;
                            if let Some(lt) = lan_task {
                                let _ = tokio::time::timeout(Duration::from_secs(1), lt).await;
                            }
                            break;
                        }
                    }
                }
            }
            if restart_requested.load(std::sync::atomic::Ordering::SeqCst) {
                return (0, true);
            }
        }
    });
    rt.shutdown_timeout(Duration::from_millis(800));
    #[cfg(windows)]
    if should_restart {
        trigger_agent_restart_task();
    }
    #[cfg(not(windows))]
    let _ = should_restart;
    code
}
