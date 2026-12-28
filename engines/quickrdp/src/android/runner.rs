//! Android RDP 会话运行循环：驱动连接建立、输入/剪贴板/分辨率事件分发与 `ANativeWindow` 呈现。

use std::ffi::CString;
use std::sync::{
    Arc, Mutex,
    atomic::Ordering,
    mpsc,
};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ironrdp::cliprdr::backend::ClipboardMessage;
use jni::sys::jint;
use quickdesk_relay_core::{ControllerProfile, RelaySession};

use super::{Connection, SURFACE};
use crate::{
    audio::AudioPlayback,
    channels,
    connection::{self, ConnectionOptions},
    input::InputMessage,
    screens::ScreenSpec,
    session::{Session, SessionEvent},
};

pub(super) enum RunExit {
    Disconnected,
    Terminated(String),
    Failed(anyhow::Error),
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
}

pub(super) fn android_log(msg: &str) {
    if let Ok(cstr) = CString::new(msg) {
        // ANDROID_LOG_INFO = 4
        // SAFETY: tag 与 cstr 均为有效以 NUL 结尾的字符串。
        unsafe {
            __android_log_write(4, c"quickrdp".as_ptr().cast(), cstr.as_ptr().cast());
        }
    }
}

pub(super) fn sanitize_screen_spec(width: jint, height: jint, scale: jint) -> ScreenSpec {
    let w = (width.clamp(400, 3840) & !3) as u16;
    let h = (height.clamp(400, 3840) & !3) as u16;
    let s = scale.clamp(100, 500) as u32;
    ScreenSpec {
        width: w,
        height: h,
        scale: s,
    }
}

pub(super) fn pack_size(size: (u16, u16)) -> u32 {
    (u32::from(size.0) << 16) | u32::from(size.1)
}

pub(super) fn run(
    options: ConnectionOptions,
    pin: [u8; 32],
    state: &Arc<Connection>,
    input: mpsc::Receiver<Vec<InputMessage>>,
    clipboard_rx: mpsc::Receiver<ClipboardMessage>,
    relay: Option<ControllerProfile>,
) -> RunExit {
    match run_inner(options, pin, state, input, clipboard_rx, relay) {
        Ok(None) => RunExit::Disconnected,
        Ok(Some(reason)) => RunExit::Terminated(reason),
        Err(err) => RunExit::Failed(err),
    }
}

fn run_inner(
    mut options: ConnectionOptions,
    pin: [u8; 32],
    state: &Arc<Connection>,
    input: mpsc::Receiver<Vec<InputMessage>>,
    clipboard_rx: mpsc::Receiver<ClipboardMessage>,
    relay: Option<ControllerProfile>,
) -> Result<Option<String>> {
    let relay_status = Arc::new(Mutex::new(None));
    let tunnel = if let Some(relay) = relay {
        *state.status.lock().expect("Android status lock") = "正在连接 QuickDesk 中继…".into();
        let events = Arc::clone(&relay_status);
        let tunnel = RelaySession::open(relay, move |event| {
            *events.lock().expect("Android relay status lock") = Some(event);
        })?;
        options.host = "127.0.0.1".into();
        options.port = tunnel.port;
        Some(tunnel)
    } else {
        None
    };

    if let Some(spec) = *state.desired_spec.lock().expect("Android resize lock") {
        android_log(&format!(
            "pre-handshake resize pickup: {}x{}@{}",
            spec.width, spec.height, spec.scale
        ));
        options.desktop_width = spec.width;
        options.desktop_height = spec.height;
        options.screens = vec![spec];
    }

    let audio = AudioPlayback::new();
    audio.set_muted(state.audio_muted.load(Ordering::Relaxed));
    let attachments = channels::ChannelAttachments {
        clipboard_factory: Some(state.clipboard.factory()),
        playback: Some(audio.clone()),
    };
    let (result, framed) = connection::connect_pinned(&options, pin, |connector| {
        channels::attach(connector, &options, attachments)
    })
    .with_context(|| {
        relay_status
            .lock()
            .expect("Android relay status lock")
            .clone()
            .unwrap_or_else(|| "连接 Windows 失败".into())
    })?;

    let mut session = Session::new(result, framed);
    session.set_wake_fd(state.wake.raw());
    state
        .desktop_size
        .store(pack_size(session.desktop_size()), Ordering::Relaxed);
    let connected_status = if tunnel.is_some() {
        "已连接 · 中继"
    } else {
        "已连接"
    };
    *state.status.lock().expect("Android status lock") = "已连接，等待 Windows 画面".into();

    let mut pending_frame = false;
    let mut next_present = Instant::now();
    let mut first_frame = true;
    let mut first_frame_at: Option<Instant> = None;
    let mut logon_complete = false;
    let mut last_target: Option<ScreenSpec> = None;
    let mut attempts_for_target: u8 = 0;
    let mut next_layout_try_at: Option<Instant> = None;
    let mut applied_scale = options.screens.first().map_or(100, |s| s.scale);
    let mut prev_size = session.desktop_size();
    let mut presents_count: u64 = 0;
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames: u32 = 0;
    let mut last_presented_at = Instant::now();
    let mut traffic_window_start = Instant::now();
    let mut traffic_window_total: u64 = 0;
    let mut applied_suppressed = false;
    let mut last_bg_keepalive = Instant::now();
    let session_epoch = Instant::now();
    let mut received_frame = false;
    let mut first_received_at: Option<Instant> = None;

    while !state.cancelled.load(Ordering::Relaxed) {
        let (rx_total, tx_total) = session.traffic_bytes();
        state.rx_bytes.store(rx_total, Ordering::Relaxed);
        state.tx_bytes.store(tx_total, Ordering::Relaxed);
        let traffic_now = Instant::now();
        let traffic_elapsed = traffic_now.duration_since(traffic_window_start);
        if traffic_elapsed >= Duration::from_millis(500) {
            let total_bytes = rx_total.saturating_add(tx_total);
            let delta = total_bytes.saturating_sub(traffic_window_total);
            let bps = (u128::from(delta) * 1000) / traffic_elapsed.as_millis().max(1);
            state.live_bps.store(bps as u64, Ordering::Relaxed);
            traffic_window_total = total_bytes;
            traffic_window_start = traffic_now;
        }
        state.wake.drain();
        let desired_suppressed = state.output_suppressed.load(Ordering::Relaxed);
        audio.set_muted(state.audio_muted.load(Ordering::Relaxed) || desired_suppressed);
        if session.supports_suppress_output()
            && desired_suppressed != applied_suppressed
            && (!desired_suppressed || logon_complete || !first_frame)
            && session.set_output_suppressed(desired_suppressed)?
        {
            applied_suppressed = desired_suppressed;
            last_bg_keepalive = Instant::now();
            android_log(if desired_suppressed {
                "SuppressOutput: 已通知服务端暂停画面推送（后台低流量模式）"
            } else {
                "SuppressOutput: 已通知服务端恢复画面推送"
            });
            if !desired_suppressed {
                state.surface_dirty.store(true, Ordering::Release);
            }
        } else if applied_suppressed
            && session.supports_suppress_output()
            && last_bg_keepalive.elapsed() >= Duration::from_secs(20)
            && session.set_output_suppressed(true)?
        {
            last_bg_keepalive = Instant::now();
        }

        let raw_messages: Vec<_> = input.try_iter().take(64).flatten().collect();
        let mut messages = coalesce_mouse_moves(raw_messages);
        if state.release.swap(false, Ordering::Relaxed) {
            for _ in input.try_iter().take(128) {}
            messages = vec![InputMessage::ReleaseAll];
        }

        let mut input_outputs = Vec::new();
        for batch in messages.chunks(100) {
            input_outputs.extend(session.apply_input(batch.iter().cloned())?);
        }
        if !input_outputs.is_empty() {
            let events = session.handle_outputs(input_outputs, None)?;
            if let Some(reason) = process_session_events(
                events,
                state,
                &mut pending_frame,
                &mut logon_complete,
                &mut attempts_for_target,
                &mut next_layout_try_at,
            ) {
                return Ok(Some(reason));
            }
        }

        if session.clipboard_ready() {
            while let Ok(msg) = clipboard_rx.try_recv() {
                if let Err(err) = session.process_clipboard_message(msg) {
                    android_log(&format!("clipboard err: {err:#}"));
                }
            }
        }

        if let Some(layout_res) = session.take_layout_result() {
            match layout_res {
                Ok(specs) => {
                    attempts_for_target = 0;
                    next_layout_try_at = None;
                    if let Some(s) = specs.first() {
                        applied_scale = s.scale;
                    }
                    android_log(&format!("layout confirmed: {specs:?}"));
                }
                Err(err) => {
                    android_log(&format!("layout result err: {err:#}"));
                    let delay = if attempts_for_target <= 4 {
                        Duration::from_millis(300)
                    } else {
                        Duration::from_secs(u64::from(attempts_for_target - 3).min(3))
                    };
                    next_layout_try_at = Some(Instant::now() + delay);
                }
            }
        }

        let now = Instant::now();
        let current_desired = *state.desired_spec.lock().expect("Android resize lock");
        if let Some(spec) = current_desired
            && last_target != Some(spec)
        {
            last_target = Some(spec);
            attempts_for_target = 0;
            next_layout_try_at = Some(now);
        }

        let armed = logon_complete
            || first_frame_at.is_some_and(|t| now.duration_since(t) >= Duration::from_millis(600));

        let mut needs_layout_retry = false;
        if let Some(spec) = current_desired {
            let cur_size = session.desktop_size();
            if cur_size.0.abs_diff(spec.width) <= 4
                && cur_size.1.abs_diff(spec.height) <= 4
                && spec.scale == applied_scale
            {
                attempts_for_target = 0;
                next_layout_try_at = None;
            } else if attempts_for_target < 24 {
                needs_layout_retry = true;
                if armed
                    && session.can_request_layout()
                    && next_layout_try_at.is_none_or(|t| now >= t)
                {
                    attempts_for_target += 1;
                    android_log(&format!(
                        "request_layout ({}/24): {}x{}@{} (current={}x{}@{}, logon={})",
                        attempts_for_target,
                        spec.width,
                        spec.height,
                        spec.scale,
                        cur_size.0,
                        cur_size.1,
                        applied_scale,
                        logon_complete
                    ));
                    match session.request_layout(&[spec]) {
                        Ok(()) => next_layout_try_at = None,
                        Err(err) => {
                            android_log(&format!("request_layout err: {err:#}"));
                            let delay = if attempts_for_target <= 4 {
                                Duration::from_millis(300)
                            } else {
                                Duration::from_secs(u64::from(attempts_for_target - 3).min(3))
                            };
                            next_layout_try_at = Some(now + delay);
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        let wait_ms = if applied_suppressed {
            250
        } else if session.has_pending_decodes() {
            1
        } else if pending_frame {
            next_present
                .saturating_duration_since(now)
                .as_millis()
                .clamp(1, 8) as u64
        } else if needs_layout_retry {
            50
        } else {
            100
        };
        session.set_read_timeout(Some(Duration::from_millis(wait_ms)))?;

        if let Some(incoming) = session.read_frame()? {
            let events = session.handle_outputs(incoming, None)?;
            if let Some(reason) = process_session_events(
                events,
                state,
                &mut pending_frame,
                &mut logon_complete,
                &mut attempts_for_target,
                &mut next_layout_try_at,
            ) {
                return Ok(Some(reason));
            }
            if pending_frame {
                received_frame = true;
                if first_received_at.is_none() {
                    first_received_at = Some(Instant::now());
                }
            }

            session.set_nonblocking_poll(true);
            for _ in 0..16 {
                if state.cancelled.load(Ordering::Relaxed) || pending_frame {
                    break;
                }
                match session.read_frame() {
                    Ok(Some(extra)) => {
                        let events = session.handle_outputs(extra, None)?;
                        if let Some(reason) = process_session_events(
                            events,
                            state,
                            &mut pending_frame,
                            &mut logon_complete,
                            &mut attempts_for_target,
                            &mut next_layout_try_at,
                        ) {
                            session.set_nonblocking_poll(false);
                            return Ok(Some(reason));
                        }
                        if pending_frame {
                            received_frame = true;
                            if first_received_at.is_none() {
                                first_received_at = Some(Instant::now());
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        session.set_nonblocking_poll(false);
                        return Err(err);
                    }
                }
            }
            session.set_nonblocking_poll(false);
        }

        if session.has_pending_decodes() {
            let gfx_outputs =
                session.poll_graphics_pipeline(session_epoch.elapsed().as_millis() as u64)?;
            if !gfx_outputs.is_empty() {
                let events = session.handle_outputs(gfx_outputs, None)?;
                if let Some(reason) = process_session_events(
                    events,
                    state,
                    &mut pending_frame,
                    &mut logon_complete,
                    &mut attempts_for_target,
                    &mut next_layout_try_at,
                ) {
                    return Ok(Some(reason));
                }
                if pending_frame {
                    received_frame = true;
                    if first_received_at.is_none() {
                        first_received_at = Some(Instant::now());
                    }
                }
            }
        }

        let cur_size = session.desktop_size();
        if cur_size != prev_size {
            android_log(&format!(
                "desktop_size changed: {}x{} -> {}x{}",
                prev_size.0, prev_size.1, cur_size.0, cur_size.1
            ));
            prev_size = cur_size;
            if !first_frame {
                *state.status.lock().expect("Android status lock") =
                    format!("{connected_status} · {}×{}", cur_size.0, cur_size.1);
            }
        }
        state
            .desktop_size
            .store(pack_size(cur_size), Ordering::Relaxed);

        let now = Instant::now();
        let should_present = !applied_suppressed
            && received_frame
            && ((pending_frame && now >= next_present)
                || state.surface_dirty.swap(false, Ordering::AcqRel));
        if should_present {
            let img = session.image();
            if session_epoch.elapsed() < Duration::from_secs(5) && is_solid_red_frame(img) {
                pending_frame = false;
            } else if first_frame
                && is_solid_black_frame(img)
                && first_received_at.is_none_or(|t| t.elapsed() < Duration::from_millis(3500))
            {
                // Defer presenting initial all-black cleared buffer until real desktop pixels arrive.
            } else {
            let present_started = Instant::now();
            if let Some(surface) = SURFACE.lock().expect("Android surface lock").as_mut()
                && surface.present(img)
            {
                pending_frame = false;
                let interval_ms = state.present_interval_ms.load(Ordering::Relaxed).clamp(4, 50);
                next_present = now + Duration::from_millis(u64::from(interval_ms));
                if presents_count == 0 || presents_count % 300 == 0 {
                    android_log(&format!(
                        "surface.present #{}: {}x{}, 耗时={}ms",
                        presents_count + 1,
                        cur_size.0,
                        cur_size.1,
                        present_started.elapsed().as_millis()
                    ));
                }
                presents_count += 1;
                fps_window_frames += 1;
                last_presented_at = now;
                let win_elapsed = now.duration_since(fps_window_start);
                if win_elapsed >= Duration::from_millis(500) {
                    let fps = ((u128::from(fps_window_frames) * 1000) / win_elapsed.as_millis().max(1)) as u32;
                    state.live_fps.store(fps.min(240), Ordering::Relaxed);
                    fps_window_start = now;
                    fps_window_frames = 0;
                }
                if first_frame {
                    *state.status.lock().expect("Android status lock") =
                        format!("{connected_status} · {}×{}", cur_size.0, cur_size.1);
                    first_frame = false;
                    first_frame_at = Some(now);
                    state.has_first_frame.store(true, Ordering::Release);
                }
            }
            }
        } else if now.duration_since(last_presented_at) >= Duration::from_millis(1500)
            && state.live_fps.load(Ordering::Relaxed) != 0
        {
            state.live_fps.store(0, Ordering::Relaxed);
            fps_window_start = now;
            fps_window_frames = 0;
        }
    }

    if let Ok(outputs) = session.apply_input([InputMessage::ReleaseAll]) {
        let _ = session.handle_outputs(outputs, None);
    }
    Ok(None)
}

fn is_solid_red_frame(image: &ironrdp::session::image::DecodedImage) -> bool {
    let w = usize::from(image.width());
    let h = usize::from(image.height());
    let data = image.data();
    if w == 0 || h == 0 || data.len() < w * h * 4 {
        return false;
    }
    for ry in [h / 6, h / 2, (h * 5) / 6] {
        for rx in [w / 6, w / 2, (w * 5) / 6] {
            let idx = (ry * w + rx) * 4;
            if data[idx] < 220 || data[idx + 1] > 25 || data[idx + 2] > 25 {
                return false;
            }
        }
    }
    true
}

fn is_solid_black_frame(image: &ironrdp::session::image::DecodedImage) -> bool {
    let w = usize::from(image.width());
    let h = usize::from(image.height());
    let data = image.data();
    if w == 0 || h == 0 || data.len() < w * h * 4 {
        return true;
    }
    for ry in [h / 6, h / 2, (h * 5) / 6] {
        for rx in [w / 6, w / 2, (w * 5) / 6] {
            let idx = (ry * w + rx) * 4;
            if data[idx] > 5 || data[idx + 1] > 5 || data[idx + 2] > 5 {
                return false;
            }
        }
    }
    true
}

fn process_session_events(
    events: Vec<SessionEvent>,
    state: &Arc<Connection>,
    pending_frame: &mut bool,
    logon_complete: &mut bool,
    attempts_for_target: &mut u8,
    next_layout_try_at: &mut Option<Instant>,
) -> Option<String> {
    for event in events {
        match event {
            SessionEvent::FrameUpdated { .. } => *pending_frame = true,
            SessionEvent::LogonComplete { .. } => {
                *logon_complete = true;
                *attempts_for_target = 0;
                *next_layout_try_at = Some(Instant::now() + Duration::from_millis(250));
                android_log("logon_complete: layout reconciliation armed");
            }
            SessionEvent::PointerDefault => {
                *state.pointer_data.lock().expect("Android pointer lock") = vec![0];
                state.pointer_gen.fetch_add(1, Ordering::Release);
            }
            SessionEvent::PointerHidden => {
                *state.pointer_data.lock().expect("Android pointer lock") = vec![1];
                state.pointer_gen.fetch_add(1, Ordering::Release);
            }
            SessionEvent::PointerBitmap(pointer) => {
                let mut buf = Vec::with_capacity(9 + pointer.bitmap_data.len());
                buf.push(2);
                buf.extend_from_slice(&pointer.width.to_be_bytes());
                buf.extend_from_slice(&pointer.height.to_be_bytes());
                buf.extend_from_slice(&pointer.hotspot_x.to_be_bytes());
                buf.extend_from_slice(&pointer.hotspot_y.to_be_bytes());
                buf.extend_from_slice(&pointer.bitmap_data);
                *state.pointer_data.lock().expect("Android pointer lock") = buf;
                state.pointer_gen.fetch_add(1, Ordering::Release);
            }
            SessionEvent::Terminated { reason } => return Some(reason),
        }
    }
    None
}

fn coalesce_mouse_moves(messages: Vec<InputMessage>) -> Vec<InputMessage> {
    use ironrdp::input::Operation;

    let mut out = Vec::with_capacity(messages.len());
    for msg in messages {
        if matches!(msg, InputMessage::Operation(Operation::MouseMove(_)))
            && matches!(out.last(), Some(InputMessage::Operation(Operation::MouseMove(_))))
        {
            out.pop();
        }
        out.push(msg);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp::input::{MouseButton, MousePosition, Operation};

    #[test]
    fn coalesce_mouse_moves_keeps_clicks_and_latest_move() {
        let msgs = vec![
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 1, y: 1 })),
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 2, y: 2 })),
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 3, y: 3 })),
            InputMessage::Operation(Operation::MouseButtonPressed(MouseButton::Left)),
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 4, y: 4 })),
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 5, y: 5 })),
        ];
        let out = coalesce_mouse_moves(msgs);
        assert_eq!(out.len(), 3);
        assert!(matches!(
            out[0],
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 3, y: 3 }))
        ));
        assert!(matches!(
            out[1],
            InputMessage::Operation(Operation::MouseButtonPressed(MouseButton::Left))
        ));
        assert!(matches!(
            out[2],
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 5, y: 5 }))
        ));
    }
}
