use crate::desktop_components::{executable, Component};
use crate::diagnostics::Span;
use crate::protocol::host::{
    handle_peer_tcp_direct, send_login_error, send_peer_info, HostCallbacks, HostRuntimeState,
    HostSessionInfo,
};
use crate::protocol::tunnel::{
    BridgeEnd, BridgeTraffic, EncryptedPeerChannel, FramedPeerStream, LAN_DIRECT_PORT,
};
use anyhow::{bail, ensure, Context, Result};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static ACTIVE_QV_SESSIONS: AtomicUsize = AtomicUsize::new(0);
static PENDING_QV_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
static QV_LIFECYCLE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn qv_lifecycle_lock() -> &'static tokio::sync::Mutex<()> {
    QV_LIFECYCLE_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn is_reconnect_signal_line(line: &str) -> bool {
    line.trim() == "QUICKVIEW_HOST_RECONNECT"
}

fn spawn_reconnect_stdout_watcher<R>(mut reader: R, flag: Arc<AtomicBool>)
where
    R: tokio::io::AsyncBufRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if is_reconnect_signal_line(&line) {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
            }
        }
    });
}
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::process::Command;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const FLAG_DISABLE_AUDIO: i32 = 1 << 29;

fn parse_ready(line: &str) -> Result<(u16, String)> {
    let mut parts = line.split_whitespace();
    ensure!(
        parts.next() == Some("QUICKVIEW_HOST_READY"),
        "QuickViewHost 启动输出无效"
    );
    let port = parts
        .next()
        .context("缺少端口")?
        .parse::<u16>()
        .context("无效端口")?;
    let token = parts.next().context("缺少令牌")?.to_string();
    ensure!(
        port != 0 && token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "QuickViewHost 握手参数无效"
    );
    Ok((port, token))
}

fn pick_best_refresh_mode(
    candidates: &[(u32, u32, u32, u32)],
    target_w: u32,
    target_h: u32,
    cur_bpp: u32,
    cur_hz: u32,
) -> Option<usize> {
    let cap_hz = cur_hz.max(60);
    candidates
        .iter()
        .enumerate()
        .filter(|(_, (w, h, bpp, _))| *w == target_w && *h == target_h && *bpp == cur_bpp)
        .max_by_key(|(_, (_, _, _, hz))| {
            let at_least_60 = *hz >= 60;
            let capped_hz = if *hz <= cap_hz { *hz } else { 0 };
            (at_least_60, capped_hz, *hz)
        })
        .map(|(idx, _)| idx)
}

const DPI_SCALE_LADDER: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

fn dpi_rel_to_pct(min_rel: i32, rel: i32) -> Option<u32> {
    let idx = rel - min_rel;
    if idx < 0 {
        return None;
    }
    DPI_SCALE_LADDER.get(idx as usize).copied()
}

fn compute_target_dpi_rel(min_rel: i32, max_rel: i32, target_pct: u32) -> i32 {
    let best_idx = DPI_SCALE_LADDER
        .iter()
        .enumerate()
        .min_by_key(|(_, val)| val.abs_diff(target_pct))
        .map(|(i, _)| i as i32)
        .unwrap_or(0);
    (best_idx + min_rel).clamp(min_rel, max_rel)
}

#[cfg(feature = "tauri-workspace")]
mod display_guard {
    use super::{compute_target_dpi_rel, dpi_rel_to_pct, pick_best_refresh_mode};
    use std::mem::size_of;
    use std::ptr::{null_mut, NonNull};
    use std::sync::{Arc, Mutex, OnceLock};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint,
        CDS_TEST, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_BITSPERPEL, DM_DISPLAYFREQUENCY,
        DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTOPRIMARY,
    };

    const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
    const DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME: i32 = 1;
    const DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE: i32 = -3;
    const DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE: i32 = -4;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigDeviceInfoHeader {
        r#type: i32,
        size: u32,
        adapter_id: Luid,
        id: u32,
    }

    #[repr(C)]
    struct DisplayConfigSourceDeviceName {
        header: DisplayConfigDeviceInfoHeader,
        view_gdi_device_name: [u16; 32],
    }

    #[repr(C)]
    struct DisplayConfigSourceDpiScaleGet {
        header: DisplayConfigDeviceInfoHeader,
        min_scale_rel: i32,
        cur_scale_rel: i32,
        max_scale_rel: i32,
    }

    #[repr(C)]
    struct DisplayConfigSourceDpiScaleSet {
        header: DisplayConfigDeviceInfoHeader,
        scale_rel: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDisplayConfigBufferSizes(
            flags: u32,
            num_path_array_elements: *mut u32,
            num_mode_info_array_elements: *mut u32,
        ) -> i32;
        fn QueryDisplayConfig(
            flags: u32,
            num_path_array_elements: *mut u32,
            path_array: *mut u8,
            num_mode_info_array_elements: *mut u32,
            mode_info_array: *mut u8,
            current_topology_id: *mut core::ffi::c_void,
        ) -> i32;
        fn DisplayConfigGetDeviceInfo(request_packet: *mut core::ffi::c_void) -> i32;
        fn DisplayConfigSetDeviceInfo(set_packet: *const core::ffi::c_void) -> i32;
    }

    fn utf16_cstr_eq(a: &[u16; 32], b: &[u16; 32]) -> bool {
        let len_a = a.iter().position(|&c| c == 0).unwrap_or(a.len());
        let len_b = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        a[..len_a] == b[..len_b]
    }

    unsafe fn find_source_for_gdi_device(gdi_device: &[u16; 32]) -> Option<(Luid, u32)> {
        let mut np: u32 = 0;
        let mut nm: u32 = 0;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != 0 || np == 0 {
            return None;
        }
        let mut paths = vec![0u8; (np as usize) * 72];
        let mut modes = vec![0u8; (nm as usize).max(1) * 64];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            null_mut(),
        ) != 0
        {
            return None;
        }
        for i in 0..(np as usize) {
            let off = i * 72;
            let low_part = u32::from_ne_bytes(paths[off..off + 4].try_into().ok()?);
            let high_part = i32::from_ne_bytes(paths[off + 4..off + 8].try_into().ok()?);
            let source_id = u32::from_ne_bytes(paths[off + 8..off + 12].try_into().ok()?);
            let adapter_id = Luid {
                low_part,
                high_part,
            };
            let mut req = DisplayConfigSourceDeviceName {
                header: DisplayConfigDeviceInfoHeader {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DisplayConfigSourceDeviceName>() as u32,
                    adapter_id,
                    id: source_id,
                },
                view_gdi_device_name: [0u16; 32],
            };
            if DisplayConfigGetDeviceInfo((&mut req as *mut DisplayConfigSourceDeviceName).cast()) == 0
                && utf16_cstr_eq(&req.view_gdi_device_name, gdi_device)
            {
                return Some((adapter_id, source_id));
            }
        }
        None
    }

    unsafe fn query_dpi_scale(adapter_id: Luid, source_id: u32) -> Option<(i32, i32, i32)> {
        let mut req = DisplayConfigSourceDpiScaleGet {
            header: DisplayConfigDeviceInfoHeader {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE,
                size: size_of::<DisplayConfigSourceDpiScaleGet>() as u32,
                adapter_id,
                id: source_id,
            },
            min_scale_rel: 0,
            cur_scale_rel: 0,
            max_scale_rel: 0,
        };
        if DisplayConfigGetDeviceInfo((&mut req as *mut DisplayConfigSourceDpiScaleGet).cast()) != 0 {
            return None;
        }
        Some((req.min_scale_rel, req.cur_scale_rel, req.max_scale_rel))
    }

    pub(crate) unsafe fn current_dpi_pct(gdi_device: &[u16; 32]) -> Option<u32> {
        let (adapter_id, source_id) = find_source_for_gdi_device(gdi_device)?;
        let (min_rel, cur_rel, _) = query_dpi_scale(adapter_id, source_id)?;
        dpi_rel_to_pct(min_rel, cur_rel)
    }

    unsafe fn set_dpi_scale_pct(gdi_device: &[u16; 32], target_pct: u32) -> Option<(u32, u32, bool)> {
        let (adapter_id, source_id) = find_source_for_gdi_device(gdi_device)?;
        let (min_rel, cur_rel, max_rel) = query_dpi_scale(adapter_id, source_id)?;
        let before_pct = dpi_rel_to_pct(min_rel, cur_rel)?;
        let target_rel = compute_target_dpi_rel(min_rel, max_rel, target_pct);
        let after_pct = dpi_rel_to_pct(min_rel, target_rel)?;
        if target_rel == cur_rel {
            return Some((before_pct, after_pct, false));
        }
        let req = DisplayConfigSourceDpiScaleSet {
            header: DisplayConfigDeviceInfoHeader {
                r#type: DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE,
                size: size_of::<DisplayConfigSourceDpiScaleSet>() as u32,
                adapter_id,
                id: source_id,
            },
            scale_rel: target_rel,
        };
        if DisplayConfigSetDeviceInfo((&req as *const DisplayConfigSourceDpiScaleSet).cast()) != 0 {
            return None;
        }
        Some((before_pct, after_pct, true))
    }

    struct ActiveDisplayOverride {
        device_name: [u16; 32],
        original_dm: Option<DEVMODEW>,
        original_dpi_pct: Option<u32>,
        ref_count: usize,
    }

    static ACTIVE_DISPLAY_OVERRIDE: OnceLock<Mutex<Option<ActiveDisplayOverride>>> =
        OnceLock::new();

    fn override_lock() -> &'static Mutex<Option<ActiveDisplayOverride>> {
        ACTIVE_DISPLAY_OVERRIDE.get_or_init(|| Mutex::new(None))
    }

    pub struct DisplayResolutionGuard {
        on_log: Arc<dyn Fn(String) + Send + Sync>,
    }

    impl DisplayResolutionGuard {
        pub fn acquire(
            req: Option<(u32, u32, Option<u32>)>,
            on_log: Arc<dyn Fn(String) + Send + Sync>,
        ) -> (Option<Self>, Option<(u32, u32)>, bool) {
            unsafe {
                let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                if hmon.is_null() {
                    return (None, None, false);
                }
                let mut info: MONITORINFOEXW = std::mem::zeroed();
                info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut MONITORINFO) == 0 {
                    return (None, None, false);
                }
                let dev_ptr = info.szDevice.as_ptr();
                let mut cur: DEVMODEW = std::mem::zeroed();
                cur.dmSize = size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(dev_ptr, ENUM_CURRENT_SETTINGS, &mut cur) == 0 {
                    return (None, None, false);
                }
                let cur_dims = (cur.dmPelsWidth, cur.dmPelsHeight);
                let initial_dpi_pct = current_dpi_pct(&info.szDevice);
                let _keep_nonnull = NonNull::new(hmon);

                let mut guard_state = override_lock().lock().unwrap();
                let Some((req_w, req_h, req_scale_opt)) = req else {
                    return (None, Some(cur_dims), false);
                };

                let mut res_switched = false;
                let mut effective_dims = cur_dims;

                if cur_dims != (req_w, req_h) {
                    let cur_orient = cur.Anonymous1.Anonymous2.dmDisplayOrientation;
                    let mut raw_modes: Vec<DEVMODEW> = Vec::new();
                    let mut tuples: Vec<(u32, u32, u32, u32)> = Vec::new();
                    let mut i: u32 = 0;
                    loop {
                        let mut cand: DEVMODEW = std::mem::zeroed();
                        cand.dmSize = size_of::<DEVMODEW>() as u16;
                        if EnumDisplaySettingsW(dev_ptr, i, &mut cand) == 0 {
                            break;
                        }
                        i += 1;
                        if cand.Anonymous1.Anonymous2.dmDisplayOrientation != cur_orient {
                            continue;
                        }
                        tuples.push((
                            cand.dmPelsWidth,
                            cand.dmPelsHeight,
                            cand.dmBitsPerPel,
                            cand.dmDisplayFrequency,
                        ));
                        raw_modes.push(cand);
                    }

                    if let Some(best_idx) = pick_best_refresh_mode(
                        &tuples,
                        req_w,
                        req_h,
                        cur.dmBitsPerPel,
                        cur.dmDisplayFrequency,
                    ) {
                        let mut target_dm = raw_modes[best_idx];
                        target_dm.dmSize = size_of::<DEVMODEW>() as u16;
                        target_dm.dmDriverExtra = 0;
                        target_dm.dmFields =
                            DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;

                        if ChangeDisplaySettingsExW(
                            dev_ptr,
                            &target_dm,
                            null_mut(),
                            CDS_TEST,
                            null_mut(),
                        ) != DISP_CHANGE_SUCCESSFUL
                        {
                            (on_log)(format!(
                                "无法切换到 {}×{}@{}Hz（模式校验未通过），保持 {}×{}",
                                req_w,
                                req_h,
                                target_dm.dmDisplayFrequency,
                                cur_dims.0,
                                cur_dims.1
                            ));
                        } else {
                            let apply_rc = ChangeDisplaySettingsExW(
                                dev_ptr,
                                &target_dm,
                                null_mut(),
                                0,
                                null_mut(),
                            );
                            if apply_rc == DISP_CHANGE_SUCCESSFUL {
                                res_switched = true;
                                effective_dims = (req_w, req_h);
                                (on_log)(format!(
                                    "已自动切换被控端分辨率 {}×{} → {}×{}@{}Hz（断开后自动恢复）",
                                    cur_dims.0,
                                    cur_dims.1,
                                    req_w,
                                    req_h,
                                    target_dm.dmDisplayFrequency
                                ));
                            } else {
                                (on_log)(format!(
                                    "切换分辨率到 {}×{} 失败 (code={})，保持 {}×{}",
                                    req_w, req_h, apply_rc, cur_dims.0, cur_dims.1
                                ));
                            }
                        }
                    } else {
                        (on_log)(format!(
                            "当前显示器不支持 {}×{}，保持当前 {}×{}",
                            req_w, req_h, cur_dims.0, cur_dims.1
                        ));
                    }
                }

                let mut dpi_changed = false;
                if effective_dims == (req_w, req_h) {
                    if let Some(req_scale_pct) = req_scale_opt {
                        if let Some((before_pct, after_pct, changed)) =
                            set_dpi_scale_pct(&info.szDevice, req_scale_pct)
                        {
                            if changed {
                                dpi_changed = true;
                                (on_log)(format!(
                                    "已自动同步被控端缩放比例 {}% → {}%（断开后自动恢复）",
                                    before_pct, after_pct
                                ));
                            }
                        }
                    }
                }

                if let Some(active) = guard_state.as_mut() {
                    active.ref_count += 1;
                    if res_switched && active.original_dm.is_none() {
                        active.original_dm = Some(cur);
                    }
                    if dpi_changed && active.original_dpi_pct.is_none() {
                        active.original_dpi_pct = initial_dpi_pct;
                    }
                    return (
                        Some(Self { on_log }),
                        Some(effective_dims),
                        res_switched || dpi_changed,
                    );
                }

                if res_switched || dpi_changed {
                    *guard_state = Some(ActiveDisplayOverride {
                        device_name: info.szDevice,
                        original_dm: res_switched.then_some(cur),
                        original_dpi_pct: dpi_changed.then_some(initial_dpi_pct).flatten(),
                        ref_count: 1,
                    });
                    return (Some(Self { on_log }), Some(effective_dims), true);
                }

                (None, Some(effective_dims), false)
            }
        }
    }

    impl Drop for DisplayResolutionGuard {
        fn drop(&mut self) {
            let entry = {
                let mut guard_state = override_lock().lock().unwrap();
                let Some(active) = guard_state.as_mut() else {
                    return;
                };
                active.ref_count = active.ref_count.saturating_sub(1);
                if active.ref_count > 0 {
                    return;
                }
                guard_state.take()
            };
            let Some(active) = entry else {
                return;
            };
            unsafe {
                if let Some(mut orig_dm) = active.original_dm {
                    let dev_ptr = active.device_name.as_ptr();
                    orig_dm.dmSize = size_of::<DEVMODEW>() as u16;
                    orig_dm.dmDriverExtra = 0;
                    orig_dm.dmFields =
                        DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
                    let rc = ChangeDisplaySettingsExW(
                        dev_ptr,
                        &orig_dm,
                        null_mut(),
                        0,
                        null_mut(),
                    );
                    if rc != DISP_CHANGE_SUCCESSFUL {
                        let _ =
                            ChangeDisplaySettingsExW(dev_ptr, null_mut(), null_mut(), 0, null_mut());
                    }
                    (self.on_log)(format!(
                        "已恢复被控端原分辨率 {}×{}@{}Hz",
                        orig_dm.dmPelsWidth, orig_dm.dmPelsHeight, orig_dm.dmDisplayFrequency
                    ));
                }
                if let Some(orig_dpi_pct) = active.original_dpi_pct {
                    if let Some((_, restored_pct, _)) =
                        set_dpi_scale_pct(&active.device_name, orig_dpi_pct)
                    {
                        (self.on_log)(format!("已恢复被控端原缩放比例 {}%", restored_pct));
                    }
                }
            }
        }
    }
}

#[cfg(not(feature = "tauri-workspace"))]
mod display_guard {
    use std::sync::Arc;

    pub struct DisplayResolutionGuard;

    impl DisplayResolutionGuard {
        pub fn acquire(
            _req: Option<(u32, u32, Option<u32>)>,
            _on_log: Arc<dyn Fn(String) + Send + Sync>,
        ) -> (Option<Self>, Option<(u32, u32)>, bool) {
            (None, None, false)
        }
    }
}

use display_guard::DisplayResolutionGuard;

mod console_spawn {
    use anyhow::{bail, Context, Result};
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::time::Duration;

    type Handle = *mut c_void;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: u32,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: i32,
    }

    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: u32,
        dw_y: u32,
        dw_x_size: u32,
        dw_y_size: u32,
        dw_x_count_chars: u32,
        dw_y_count_chars: u32,
        dw_fill_attribute: u32,
        dw_flags: u32,
        w_show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        h_std_input: Handle,
        h_std_output: Handle,
        h_std_error: Handle,
    }

    #[repr(C)]
    struct ProcessInformation {
        h_process: Handle,
        h_thread: Handle,
        dw_process_id: u32,
        dw_thread_id: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentProcessId() -> u32;
        fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
        fn WTSGetActiveConsoleSessionId() -> u32;
        fn CreatePipe(
            h_read_pipe: *mut Handle,
            h_write_pipe: *mut Handle,
            lp_pipe_attributes: *const SecurityAttributes,
            n_size: u32,
        ) -> i32;
        fn SetHandleInformation(h_object: Handle, dw_mask: u32, dw_flags: u32) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
        fn GetExitCodeProcess(h_process: Handle, lp_exit_code: *mut u32) -> i32;
        fn TerminateProcess(h_process: Handle, u_exit_code: u32) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: u32,
            token_handle: *mut Handle,
        ) -> i32;
        fn DuplicateTokenEx(
            h_existing_token: Handle,
            dw_desired_access: u32,
            lp_token_attributes: *const SecurityAttributes,
            impersonation_level: i32,
            token_type: i32,
            ph_new_token: *mut Handle,
        ) -> i32;
        fn SetTokenInformation(
            token_handle: Handle,
            token_information_class: i32,
            token_information: *const c_void,
            token_information_length: u32,
        ) -> i32;
        fn CreateProcessAsUserW(
            h_token: Handle,
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *const SecurityAttributes,
            lp_thread_attributes: *const SecurityAttributes,
            b_inherit_handles: i32,
            dw_creation_flags: u32,
            lp_environment: *const c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const StartupInfoW,
            lp_process_information: *mut ProcessInformation,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn LockWorkStation() -> i32;
    }

    #[link(name = "wtsapi32")]
    extern "system" {
        fn WTSQueryUserToken(session_id: u32, ph_token: *mut Handle) -> i32;
    }

    pub fn is_running_in_session_zero() -> bool {
        let mut sid: u32 = 1;
        unsafe {
            if ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) != 0 {
                return sid == 0;
            }
        }
        false
    }

    pub struct ConsoleProcess {
        handle: usize,
    }

    impl Drop for ConsoleProcess {
        fn drop(&mut self) {
            if self.handle != 0 {
                unsafe {
                    if WaitForSingleObject(self.handle as Handle, 0) != 0 {
                        TerminateProcess(self.handle as Handle, 1);
                    }
                    CloseHandle(self.handle as Handle);
                }
                self.handle = 0;
            }
        }
    }

    pub enum HostChild {
        Local(tokio::process::Child),
        Console(ConsoleProcess),
    }

    impl HostChild {
        pub async fn kill_now(&mut self) {
            match self {
                HostChild::Local(c) => {
                    let _ = c.kill().await;
                }
                HostChild::Console(p) => {
                    let h = p.handle;
                    p.handle = 0;
                    if h != 0 {
                        unsafe {
                            TerminateProcess(h as Handle, 1);
                            CloseHandle(h as Handle);
                        }
                    }
                }
            }
        }

        pub async fn graceful_stop(&mut self, wait: Duration) {
            match self {
                HostChild::Local(c) => {
                    if tokio::time::timeout(wait, c.wait()).await.is_err() {
                        let _ = c.kill().await;
                    }
                }
                HostChild::Console(p) => {
                    let h = p.handle;
                    if h == 0 {
                        return;
                    }
                    let ms = wait.as_millis().min(5000) as u32;
                    let exited = tokio::task::spawn_blocking(move || unsafe {
                        WaitForSingleObject(h as Handle, ms) == 0
                    })
                    .await
                    .unwrap_or(false);
                    if !exited {
                        unsafe {
                            TerminateProcess(h as Handle, 1);
                        }
                    }
                    p.handle = 0;
                    unsafe {
                        CloseHandle(h as Handle);
                    }
                }
            }
        }

        pub async fn exit_code_if_exited(&mut self, wait: Duration) -> Option<u32> {
            match self {
                HostChild::Local(c) => {
                    if let Ok(Some(st)) = c.try_wait() {
                        return st.code().map(|x| x as u32);
                    }
                    if wait.is_zero() {
                        return None;
                    }
                    tokio::time::timeout(wait, c.wait())
                        .await
                        .ok()
                        .and_then(|r| r.ok())
                        .and_then(|st| st.code().map(|x| x as u32))
                }
                HostChild::Console(p) => {
                    let h = p.handle;
                    if h == 0 {
                        return None;
                    }
                    let ms = wait.as_millis().min(2000) as u32;
                    tokio::task::spawn_blocking(move || unsafe {
                        if ms > 0 {
                            WaitForSingleObject(h as Handle, ms);
                        }
                        let mut code: u32 = 0;
                        const STILL_ACTIVE: u32 = 259;
                        if GetExitCodeProcess(h as Handle, &mut code) != 0 && code != STILL_ACTIVE {
                            Some(code)
                        } else {
                            None
                        }
                    })
                    .await
                    .ok()
                    .flatten()
                }
            }
        }
    }

    pub fn spawn_in_console(
        host_exe: &Path,
        args: &[String],
    ) -> Result<(HostChild, tokio::fs::File)> {
        unsafe {
            let console_sid = WTSGetActiveConsoleSessionId();
            if console_sid == 0xFFFF_FFFF {
                bail!("当前无活动的控制台会话");
            }
            let mut self_tok: Handle = null_mut();
            const TOKEN_ALL_ACCESS: u32 = 0x000F_01FF;
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut self_tok) == 0 {
                return Err(std::io::Error::last_os_error()).context("OpenProcessToken 失败");
            }
            let mut dup_tok: Handle = null_mut();
            const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
            let ok_dup = DuplicateTokenEx(
                self_tok,
                MAXIMUM_ALLOWED,
                null(),
                2, // SecurityIdentification
                1, // TokenPrimary
                &mut dup_tok,
            );
            CloseHandle(self_tok);
            if ok_dup == 0 || dup_tok.is_null() {
                return Err(std::io::Error::last_os_error()).context("DuplicateTokenEx 失败");
            }
            const TOKEN_SESSION_ID: i32 = 12;
            let ok_sid = SetTokenInformation(
                dup_tok,
                TOKEN_SESSION_ID,
                (&console_sid as *const u32).cast(),
                4,
            );
            if ok_sid == 0 {
                let err = std::io::Error::last_os_error();
                CloseHandle(dup_tok);
                return Err(err).context("SetTokenInformation(TokenSessionId) 失败");
            }

            let sa = SecurityAttributes {
                n_length: std::mem::size_of::<SecurityAttributes>() as u32,
                lp_security_descriptor: null_mut(),
                b_inherit_handle: 1,
            };
            let mut read_pipe: Handle = null_mut();
            let mut write_pipe: Handle = null_mut();
            if CreatePipe(&mut read_pipe, &mut write_pipe, &sa, 0) == 0 {
                let err = std::io::Error::last_os_error();
                CloseHandle(dup_tok);
                return Err(err).context("CreatePipe 失败");
            }
            const HANDLE_FLAG_INHERIT: u32 = 1;
            SetHandleInformation(read_pipe, HANDLE_FLAG_INHERIT, 0);

            let mut cmdline = format!("\"{}\"", host_exe.display());
            for a in args {
                cmdline.push(' ');
                cmdline.push_str(a);
            }
            let mut cmd_wide: Vec<u16> = std::ffi::OsStr::new(&cmdline)
                .encode_wide()
                .chain(Some(0))
                .collect();
            let mut desktop_wide: Vec<u16> = "winsta0\\default".encode_utf16().chain(Some(0)).collect();

            let si = StartupInfoW {
                cb: std::mem::size_of::<StartupInfoW>() as u32,
                lp_reserved: null_mut(),
                lp_desktop: desktop_wide.as_mut_ptr(),
                lp_title: null_mut(),
                dw_x: 0,
                dw_y: 0,
                dw_x_size: 0,
                dw_y_size: 0,
                dw_x_count_chars: 0,
                dw_y_count_chars: 0,
                dw_fill_attribute: 0,
                dw_flags: 0x0000_0100 | 0x0000_0001, // STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW
                w_show_window: 0,                    // SW_HIDE
                cb_reserved2: 0,
                lp_reserved2: null_mut(),
                h_std_input: null_mut(),
                h_std_output: write_pipe,
                h_std_error: null_mut(),
            };
            let mut pi = ProcessInformation {
                h_process: null_mut(),
                h_thread: null_mut(),
                dw_process_id: 0,
                dw_thread_id: 0,
            };
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
            let ok_proc = CreateProcessAsUserW(
                dup_tok,
                null(),
                cmd_wide.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                null(),
                null(),
                &si,
                &mut pi,
            );
            CloseHandle(write_pipe);
            CloseHandle(dup_tok);
            if ok_proc == 0 {
                let err = std::io::Error::last_os_error();
                CloseHandle(read_pipe);
                return Err(err).context("CreateProcessAsUserW 失败");
            }
            CloseHandle(pi.h_thread);
            let std_file = std::fs::File::from_raw_handle(read_pipe);
            let tokio_file = tokio::fs::File::from_std(std_file);
            Ok((
                HostChild::Console(ConsoleProcess {
                    handle: pi.h_process as usize,
                }),
                tokio_file,
            ))
        }
    }

    pub fn active_console_session_id() -> u32 {
        unsafe { WTSGetActiveConsoleSessionId() }
    }

    pub fn lock_console_workstation() -> bool {
        if !is_running_in_session_zero() {
            return unsafe { LockWorkStation() != 0 };
        }
        unsafe {
            let console_sid = WTSGetActiveConsoleSessionId();
            if console_sid == 0xFFFF_FFFF {
                return false;
            }
            let mut user_tok: Handle = null_mut();
            if WTSQueryUserToken(console_sid, &mut user_tok) == 0 || user_tok.is_null() {
                return false;
            }
            let mut cmd_wide: Vec<u16> = "C:\\Windows\\System32\\rundll32.exe user32.dll,LockWorkStation"
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut desktop_wide: Vec<u16> =
                "winsta0\\default".encode_utf16().chain(Some(0)).collect();
            let si = StartupInfoW {
                cb: std::mem::size_of::<StartupInfoW>() as u32,
                lp_reserved: null_mut(),
                lp_desktop: desktop_wide.as_mut_ptr(),
                lp_title: null_mut(),
                dw_x: 0,
                dw_y: 0,
                dw_x_size: 0,
                dw_y_size: 0,
                dw_x_count_chars: 0,
                dw_y_count_chars: 0,
                dw_fill_attribute: 0,
                dw_flags: 0x0000_0001, // STARTF_USESHOWWINDOW
                w_show_window: 0,
                cb_reserved2: 0,
                lp_reserved2: null_mut(),
                h_std_input: null_mut(),
                h_std_output: null_mut(),
                h_std_error: null_mut(),
            };
            let mut pi = ProcessInformation {
                h_process: null_mut(),
                h_thread: null_mut(),
                dw_process_id: 0,
                dw_thread_id: 0,
            };
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let ok = CreateProcessAsUserW(
                user_tok,
                null(),
                cmd_wide.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW,
                null(),
                null(),
                &si,
                &mut pi,
            ) != 0;
            CloseHandle(user_tok);
            if ok {
                CloseHandle(pi.h_thread);
                CloseHandle(pi.h_process);
            }
            ok
        }
    }
}

async fn spawn_quickview_host(
    host_exe: &Path,
    args: &[String],
    in_session_zero: bool,
) -> Result<(
    console_spawn::HostChild,
    TcpStream,
    Arc<AtomicBool>,
    Option<u32>,
)> {
    let spawned_console_sid = if in_session_zero {
        Some(console_spawn::active_console_session_id())
    } else {
        None
    };
    let mut line = String::new();
    let mut child: console_spawn::HostChild;
    let host_reconnect_signaled = Arc::new(AtomicBool::new(false));
    if in_session_zero {
        let (c, stdout) = console_spawn::spawn_in_console(host_exe, args)?;
        child = c;
        let mut reader = BufReader::new(stdout);
        let read_res = timeout(Duration::from_secs(12), reader.read_line(&mut line)).await;
        let Ok(Ok(n)) = read_res else {
            child.kill_now().await;
            bail!("等待 QuickViewHost 就绪超时");
        };
        if n == 0 {
            child.kill_now().await;
            bail!("QuickViewHost 提前退出");
        }
        spawn_reconnect_stdout_watcher(reader, host_reconnect_signaled.clone());
    } else {
        let mut cmd = Command::new(host_exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .creation_flags(0x08000000);
        let mut local_child = cmd
            .spawn()
            .with_context(|| format!("启动 QuickViewHost 失败: {}", host_exe.display()))?;
        let stdout = local_child
            .stdout
            .take()
            .context("无法读取 QuickViewHost 输出")?;
        child = console_spawn::HostChild::Local(local_child);
        let mut reader = BufReader::new(stdout);
        let read_res = timeout(Duration::from_secs(12), reader.read_line(&mut line)).await;
        let Ok(Ok(n)) = read_res else {
            child.kill_now().await;
            bail!("等待 QuickViewHost 就绪超时");
        };
        if n == 0 {
            child.kill_now().await;
            bail!("QuickViewHost 提前退出");
        }
        spawn_reconnect_stdout_watcher(reader, host_reconnect_signaled.clone());
    }

    let (local_port, token) = match parse_ready(&line) {
        Ok(pair) => pair,
        Err(e) => {
            child.kill_now().await;
            return Err(e);
        }
    };

    let mut local_tcp = match timeout(
        Duration::from_secs(5),
        TcpStream::connect(("127.0.0.1", local_port)),
    )
    .await
    {
        Ok(Ok(tcp)) => tcp,
        Ok(Err(e)) => {
            child.kill_now().await;
            return Err(e).context("连接本机 QuickViewHost 失败");
        }
        Err(_) => {
            child.kill_now().await;
            bail!("连接本机 QuickViewHost 超时");
        }
    };
    let _ = local_tcp.set_nodelay(true);
    if let Err(e) = local_tcp.write_all(token.as_bytes()).await {
        child.kill_now().await;
        return Err(e).context("发送 QuickViewHost 握手令牌失败");
    }

    Ok((
        child,
        local_tcp,
        host_reconnect_signaled,
        spawned_console_sid,
    ))
}

pub async fn handle_session(
    mut stream: FramedPeerStream,
    hostname: &str,
    client_label: String,
    requested_bitrate_kbps: i32,
    is_lan_direct: bool,
    requested_display: Option<(u32, u32, Option<u32>)>,
    callbacks: &HostCallbacks,
    span: &Span,
    cancel: CancellationToken,
) -> Result<()> {
    let host_exe = executable(Component::QuickViewHost)?;
    if !host_exe.is_file() {
        send_login_error(&mut stream, "被控端缺少 QuickViewHost.exe 组件").await?;
        bail!("缺少 QuickViewHost.exe");
    }

    struct PendingConnectionGuard;
    impl Drop for PendingConnectionGuard {
        fn drop(&mut self) {
            PENDING_QV_CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
        }
    }
    PENDING_QV_CONNECTIONS.fetch_add(1, Ordering::SeqCst);
    let pending_guard = PendingConnectionGuard;
    let startup_guard = qv_lifecycle_lock().lock().await;

    let host_cfg = crate::config::load_config().host;
    let in_session_zero = console_spawn::is_running_in_session_zero();
    let effective_req_display = requested_display.map(|(w, h, dpi)| {
        (w, h, if host_cfg.quickview_sync_dpi { dpi } else { None })
    });
    let use_virtual_display = host_cfg.quickview_virtual_display
        && ACTIVE_QV_SESSIONS.load(Ordering::SeqCst) == 0
        && crate::platform::is_virtual_display_driver_installed();
    let (_display_guard, active_dims) = if !in_session_zero && !use_virtual_display {
        let (guard, dims, did_switch) =
            DisplayResolutionGuard::acquire(effective_req_display, callbacks.on_log.clone());
        if did_switch {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        (guard, dims)
    } else {
        (None, effective_req_display.map(|(w, h, _)| (w, h)))
    };

    let disable_audio = (requested_bitrate_kbps & FLAG_DISABLE_AUDIO) != 0;
    let raw_kbps = requested_bitrate_kbps & 0x1FFF_FFFF;
    let effective_raw = if raw_kbps == 3389 || raw_kbps == 22 { 0 } else { raw_kbps };
    let high_res = active_dims.is_some_and(|(w, h)| w * h >= 2560 * 1440);
    let (bitrate, mode_desc) = if effective_raw > 0 {
        (effective_raw.clamp(1000, 40000), "指定")
    } else if is_lan_direct {
        (28000, "自动·直连")
    } else if high_res {
        (12000, "自动·中继")
    } else {
        (8000, "自动·中继")
    };

    let mut args = vec![
        "--parent-pid".to_string(),
        std::process::id().to_string(),
        "--bitrate".to_string(),
        bitrate.to_string(),
    ];
    let log_path = crate::config::config_file_path()
        .with_file_name("logs")
        .join("quickview-host.log");
    if let Some(log_dir) = log_path.parent() {
        let _ = std::fs::create_dir_all(log_dir);
    }
    args.push("--log-file".to_string());
    args.push(log_path.to_string_lossy().to_string());
    if disable_audio {
        args.push("--no-audio".to_string());
    }
    if host_cfg.quickview_privacy_screen {
        args.push("--privacy-screen".to_string());
    }
    if use_virtual_display {
        args.push(if host_cfg.quickview_privacy_screen {
            "--virtual-display-only".to_string()
        } else {
            "--virtual-display".to_string()
        });
    }
    if in_session_zero || use_virtual_display {
        if let Some((w, h, dpi)) = effective_req_display {
            args.push("--req-display".to_string());
            if let Some(d) = dpi {
                args.push(format!("{w}x{h}@{d}"));
            } else {
                args.push(format!("{w}x{h}"));
            }
        }
    }

    let (mut child, mut local_tcp, mut host_reconnect_signaled, mut spawned_console_sid) =
        match spawn_quickview_host(&host_exe, &args, in_session_zero).await {
            Ok(tuple) => tuple,
            Err(e) => {
                send_login_error(&mut stream, "Windows QuickView 采集启动失败").await?;
                return Err(e);
            }
        };
    span.mark("win_capture_ready");

    send_peer_info(&mut stream, hostname).await?;
    let channel_desc = if is_lan_direct { "局域网直连" } else { "公网中继" };
    (callbacks.on_log)(format!(
        "已接入「{}」→ Windows QuickView ({} · {} {} Mbps)",
        client_label,
        channel_desc,
        mode_desc,
        bitrate / 1000
    ));

    struct SessionGuard {
        session_id: u64,
        cb: Arc<dyn Fn(u64, Option<HostSessionInfo>) + Send + Sync>,
    }
    impl Drop for SessionGuard {
        fn drop(&mut self) {
            (self.cb)(self.session_id, None);
        }
    }

    let sid = rand::random::<u64>();
    let started_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (callbacks.on_session_change)(
        sid,
        Some(HostSessionInfo {
            session_id: sid,
            client_name: client_label.clone(),
            port: bitrate,
            started_ts,
        }),
    );
    let _guard = SessionGuard {
        session_id: sid,
        cb: callbacks.on_session_change.clone(),
    };

    let traffic = Arc::new(BridgeTraffic::default());
    let started_at = Instant::now();
    struct ActiveSessionCounter;
    impl Drop for ActiveSessionCounter {
        fn drop(&mut self) {
            ACTIVE_QV_SESSIONS.fetch_sub(1, Ordering::SeqCst);
        }
    }
    ACTIVE_QV_SESSIONS.fetch_add(1, Ordering::SeqCst);
    let active_counter = ActiveSessionCounter;

    if use_virtual_display && host_cfg.quickview_privacy_screen {
        (callbacks.on_log)("已启用 QuickView 虚拟显示器（物理屏无信号黑屏）".to_string());
    } else if use_virtual_display {
        (callbacks.on_log)("已启用 QuickView 虚拟显示器".to_string());
    } else if host_cfg.quickview_privacy_screen {
        (callbacks.on_log)("已启用 QuickView 隐私屏（本机实体屏黑屏）".to_string());
    }

    drop(pending_guard);
    drop(startup_guard);

    let mut peer_channel = EncryptedPeerChannel::from_stream(stream)?;
    let mut initial_header: Option<[u8; 8]> = None;
    let mut hot_swaps: usize = 0;
    const MAX_HOT_SWAPS: usize = 6;

    let res: Result<()>;
    let mut local_ended = false;
    loop {
        match peer_channel
            .bridge_until_eof(
                local_tcp,
                cancel.clone(),
                Some(traffic.clone()),
                initial_header.is_none(),
            )
            .await
        {
            Ok(BridgeEnd::LocalClosed {
                initial_header: sniffed,
            }) => {
                if initial_header.is_none() {
                    initial_header = sniffed;
                }
                let _hotswap_guard = qv_lifecycle_lock().lock().await;
                if !host_reconnect_signaled.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
                const QV_EXIT_RECONNECT_NEEDED: u32 = 42;
                let host_requested_reconnect = host_reconnect_signaled.load(Ordering::SeqCst)
                    || child.exit_code_if_exited(Duration::from_millis(150)).await
                        == Some(QV_EXIT_RECONNECT_NEEDED);
                let console_session_switched = spawned_console_sid.is_some_and(|sid| {
                    let cur = console_spawn::active_console_session_id();
                    sid != 0xFFFF_FFFF && cur != 0xFFFF_FFFF && cur != sid
                });

                if (console_session_switched || host_requested_reconnect)
                    && hot_swaps < MAX_HOT_SWAPS
                    && !cancel.is_cancelled()
                    && initial_header.is_some()
                {
                    (callbacks.on_log)(
                        "检测到控制台会话/拓扑切换，无缝热切换采集进程（保持客户端连接不断开）"
                            .to_string(),
                    );
                    span.mark("win_hotswap_start");
                    child.graceful_stop(Duration::from_millis(3000)).await;
                    for _ in 0..40 {
                        if cancel.is_cancelled() {
                            break;
                        }
                        if console_spawn::active_console_session_id() != 0xFFFF_FFFF {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    if console_session_switched && !cancel.is_cancelled() {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    if cancel.is_cancelled() {
                        res = Ok(());
                        break;
                    }
                    match spawn_quickview_host(&host_exe, &args, in_session_zero).await {
                        Ok((mut new_child, mut new_tcp, new_sig, new_sid)) => {
                            let mut new_hdr = [0u8; 8];
                            match timeout(Duration::from_secs(8), new_tcp.read_exact(&mut new_hdr))
                                .await
                            {
                                Ok(Ok(_)) if Some(new_hdr) == initial_header => {
                                    hot_swaps += 1;
                                    child = new_child;
                                    local_tcp = new_tcp;
                                    host_reconnect_signaled = new_sig;
                                    spawned_console_sid = new_sid;
                                    span.mark("win_hotswap_ready");
                                    continue;
                                }
                                Ok(Ok(_)) => {
                                    (callbacks.on_log)(
                                        "新会话分辨率发生变化，交由客户端自动重连以刷新画面"
                                            .to_string(),
                                    );
                                    new_child.graceful_stop(Duration::from_millis(2000)).await;
                                    local_ended = true;
                                    res = Ok(());
                                    break;
                                }
                                Ok(Err(e)) => {
                                    new_child.kill_now().await;
                                    local_ended = true;
                                    res = Err(e).context("读取热切换采集头失败");
                                    break;
                                }
                                Err(_) => {
                                    new_child.kill_now().await;
                                    local_ended = true;
                                    res = Err(anyhow::anyhow!("热切换采集启动超时"));
                                    break;
                                }
                            }
                        }
                        Err(e) => {
                            local_ended = true;
                            res = Err(e);
                            break;
                        }
                    }
                }
                local_ended = true;
                res = Ok(());
                break;
            }
            Ok(BridgeEnd::PeerClosed) | Ok(BridgeEnd::Cancelled) => {
                res = Ok(());
                break;
            }
            Err(e) => {
                res = Err(e);
                break;
            }
        }
    }

    let teardown_guard = qv_lifecycle_lock().lock().await;
    const QV_EXIT_RECONNECT_NEEDED: u32 = 42;
    let (host_requested_reconnect, console_session_switched) = if local_ended {
        if !host_reconnect_signaled.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let h_req = host_reconnect_signaled.load(Ordering::SeqCst)
            || child.exit_code_if_exited(Duration::from_millis(250)).await
                == Some(QV_EXIT_RECONNECT_NEEDED);
        let c_sw = spawned_console_sid.is_some_and(|sid| {
            let cur = console_spawn::active_console_session_id();
            sid != 0xFFFF_FFFF && cur != 0xFFFF_FFFF && cur != sid
        });
        (h_req, c_sw)
    } else {
        (false, false)
    };
    let reconnect_waiting = PENDING_QV_CONNECTIONS.load(Ordering::SeqCst) > 0;
    let should_lock = ACTIVE_QV_SESSIONS.load(Ordering::SeqCst) <= 1
        && crate::config::load_config().host.quickview_lock_on_disconnect;
    let post_exit_vdd_wait_ms = if PENDING_QV_CONNECTIONS.load(Ordering::SeqCst) > 0 {
        0
    } else {
        100
    };
    if should_lock && (console_session_switched || host_requested_reconnect || reconnect_waiting) {
        if host_requested_reconnect {
            span.mark("win_skip_lock_reconnect_needed");
            (callbacks.on_log)(
                "检测到登录后显示拓扑变更，跳过断开自动锁屏以便客户端无缝重连".to_string(),
            );
        } else if reconnect_waiting {
            span.mark("win_skip_lock_reconnect_waiting");
            (callbacks.on_log)(
                "检测到新会话重连排队中，跳过断开自动锁屏".to_string(),
            );
        } else {
            span.mark("win_skip_lock_session_switched");
            (callbacks.on_log)(
                "检测到控制台会话切换（锁屏解锁恢复用户会话），跳过断开自动锁屏以便客户端重连"
                    .to_string(),
            );
        }
        child.graceful_stop(Duration::from_millis(4000)).await;
        if use_virtual_display && post_exit_vdd_wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(post_exit_vdd_wait_ms)).await;
        }
    } else if should_lock && in_session_zero {
        if console_spawn::lock_console_workstation() {
            span.mark("win_lock_on_disconnect");
            (callbacks.on_log)("QuickView 已断开，已先锁定本机屏幕再恢复显示器".to_string());
            if use_virtual_display || host_cfg.quickview_privacy_screen {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        child.graceful_stop(Duration::from_millis(4000)).await;
        if use_virtual_display && post_exit_vdd_wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(post_exit_vdd_wait_ms)).await;
        }
    } else {
        child.graceful_stop(Duration::from_millis(4000)).await;
        if use_virtual_display && post_exit_vdd_wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(post_exit_vdd_wait_ms)).await;
        }
        if should_lock && console_spawn::lock_console_workstation() {
            span.mark("win_lock_on_disconnect");
            (callbacks.on_log)(
                "QuickView 已断开（普通权限模式），已先恢复实体显示器再锁屏".to_string(),
            );
        }
    }
    drop(active_counter);
    drop(teardown_guard);

    let dur_ms = started_at.elapsed().as_millis().max(1) as u64;
    let tx_bytes = traffic.tx_bytes.load(std::sync::atomic::Ordering::Relaxed);
    let rx_bytes = traffic.rx_bytes.load(std::sync::atomic::Ordering::Relaxed);
    let avg_kbps = (tx_bytes.saturating_mul(8)) / dur_ms;
    span.event(
        "win_session_summary",
        &[
            ("duration_ms", dur_ms as i64),
            ("tx_bytes", tx_bytes as i64),
            ("rx_bytes", rx_bytes as i64),
            ("avg_kbps", avg_kbps as i64),
            ("lan", is_lan_direct as i64),
            ("session0", in_session_zero as i64),
        ],
    );
    let tx_mb = tx_bytes as f64 / (1024.0 * 1024.0);
    (callbacks.on_log)(format!(
        "「{}」会话结束：耗时 {}s · 发送 {:.1} MB · 平均 {:.2} Mbps",
        client_label,
        dur_ms / 1000,
        tx_mb,
        avg_kbps as f64 / 1000.0
    ));
    res
}

pub async fn run_lan_direct_server(
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: HostCallbacks,
) {
    let udp_res = UdpSocket::bind(("0.0.0.0", LAN_DIRECT_PORT)).await;
    let tcp_res = TcpListener::bind(("0.0.0.0", LAN_DIRECT_PORT)).await;
    let (Ok(udp), Ok(tcp)) = (udp_res, tcp_res) else {
        (callbacks.on_log)(format!(
            "局域网直连端口 {} 不可用，仅使用中继/P2P 通道",
            LAN_DIRECT_PORT
        ));
        return;
    };

    let udp_shared = shared.clone();
    let udp_cancel = cancel.child_token();
    tokio::spawn(async move {
        let mut buf = [0u8; 256];
        loop {
            let recv = tokio::select! {
                _ = udp_cancel.cancelled() => break,
                r = udp.recv_from(&mut buf) => r,
            };
            let Ok((n, src)) = recv else { continue };
            let Ok(text) = std::str::from_utf8(&buf[..n]) else { continue };
            let mut parts = text.split_whitespace();
            if parts.next() == Some("QD_FIND") {
                let target = parts.next().unwrap_or("");
                let host_id = udp_shared.lock().unwrap().host_id.clone();
                if target == host_id {
                    let reply = format!("QD_HERE {host_id} {LAN_DIRECT_PORT}");
                    let _ = udp.send_to(reply.as_bytes(), src).await;
                }
            }
        }
    });

    loop {
        let accepted = tokio::select! {
            _ = cancel.cancelled() => break,
            r = tcp.accept() => r,
        };
        let Ok((stream, _peer_addr)) = accepted else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let shared_c = shared.clone();
        let cancel_c = cancel.child_token();
        let cb_c = callbacks.clone();
        tokio::spawn(async move {
            let span = Span::new("lan_direct");
            if let Err(e) = handle_peer_tcp_direct(&span, stream, shared_c, cancel_c, &cb_c).await {
                span.error("lan_session_error", &e);
                (cb_c.on_log)(format!("局域网直连会话结束: {e}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_target_dpi_rel, dpi_rel_to_pct, pick_best_refresh_mode};

    #[test]
    fn dpi_ladder_mapping_handles_negative_min_rel_and_clamping() {
        assert_eq!(dpi_rel_to_pct(0, 0), Some(100));
        assert_eq!(dpi_rel_to_pct(0, 1), Some(125));
        assert_eq!(dpi_rel_to_pct(-1, -1), Some(100));
        assert_eq!(dpi_rel_to_pct(-1, 0), Some(125));
        assert_eq!(dpi_rel_to_pct(-1, 1), Some(150));
        assert_eq!(compute_target_dpi_rel(0, 5, 125), 1);
        assert_eq!(compute_target_dpi_rel(0, 5, 120), 1);
        assert_eq!(compute_target_dpi_rel(-1, 4, 125), 0);
        assert_eq!(compute_target_dpi_rel(0, 2, 300), 2);
    }

    #[test]
    fn pick_best_refresh_mode_prefers_60plus_up_to_current_hz() {
        let modes = [
            (1920, 1080, 32, 144),
            (2560, 1440, 16, 60),
            (2560, 1440, 32, 30),
            (2560, 1440, 32, 60),
            (2560, 1440, 32, 120),
            (2560, 1440, 32, 144),
        ];
        assert_eq!(pick_best_refresh_mode(&modes, 2560, 1440, 32, 144), Some(5));
        assert_eq!(pick_best_refresh_mode(&modes, 2560, 1440, 32, 60), Some(3));
        assert_eq!(pick_best_refresh_mode(&modes, 3840, 2160, 32, 144), None);
    }

    #[cfg(feature = "tauri-workspace")]
    #[test]
    #[ignore]
    fn live_display_switch_2k_and_restore() {
        use super::display_guard::current_dpi_pct;
        use super::DisplayResolutionGuard;
        use std::mem::size_of;
        use std::sync::Arc;
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::Graphics::Gdi::{
            EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW,
            ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
        };

        fn current_mode() -> (u32, u32, u32, Option<u32>) {
            unsafe {
                let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                let mut info: MONITORINFOEXW = std::mem::zeroed();
                info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
                assert_ne!(
                    GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut MONITORINFO),
                    0
                );
                let mut dm: DEVMODEW = std::mem::zeroed();
                dm.dmSize = size_of::<DEVMODEW>() as u16;
                assert_ne!(
                    EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm),
                    0
                );
                let dpi = current_dpi_pct(&info.szDevice);
                (
                    dm.dmPelsWidth,
                    dm.dmPelsHeight,
                    dm.dmDisplayFrequency,
                    dpi,
                )
            }
        }

        let before = current_mode();
        let (guard, dims, switched) = DisplayResolutionGuard::acquire(
            Some((2560, 1440, Some(125))),
            Arc::new(|msg| eprintln!("[display_guard] {msg}")),
        );
        assert_eq!(dims, Some((2560, 1440)));
        if before.0 != 2560 || before.1 != 1440 || before.3 != Some(125) {
            assert!(switched);
            assert!(guard.is_some());
        }
        let during = current_mode();
        assert_eq!((during.0, during.1, during.3), (2560, 1440, Some(125)));
        drop(guard);
        let after = current_mode();
        assert_eq!(after, before);
    }

    #[test]
    fn detects_reconnect_signal_line() {
        assert!(super::is_reconnect_signal_line("QUICKVIEW_HOST_RECONNECT\n"));
        assert!(super::is_reconnect_signal_line("QUICKVIEW_HOST_RECONNECT\r\n"));
        assert!(!super::is_reconnect_signal_line("QUICKVIEW_HOST_READY 1234 abcd"));
        assert!(!super::is_reconnect_signal_line(""));
    }
}
