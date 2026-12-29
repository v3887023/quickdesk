//! Android QuickView 会话运行循环：直连/P2P/中继连接 QuickViewHost，
//! 通过 `AMediaCodec` 硬解 H.264、通过 `ANativeWindow` 渲染、通过 `AAudio` 播放音频并回传键鼠/剪贴板。

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{
    Arc,
    atomic::Ordering,
    mpsc,
};
use std::time::{Duration, Instant};

use ironrdp::input::{MouseButton, Operation};
use ironrdp_egfx::decode::{DecodeStatus, DecodedPicture, H264Decoder};
use quickdesk_relay_core::{ControllerProfile, QuickViewSession};

use super::quickview_proto::{
    encode_base64, f32_stereo_to_i16_le, is_h264_idr, qvc1_to_pointer_rgba, scancode_to_vk,
    wheel_units_to_qv_steps,
};
use super::{Connection, SURFACE, runner};
use crate::audio::AudioPlayback;
use crate::egfx::AndroidSurfaceH264Decoder;
use crate::input::InputMessage;

const ANDROID_RELAY_AUTO_BITRATE_KBPS: i32 = 6000;
const ANDROID_LAN_AUTO_BITRATE_KBPS: i32 = 16000;
const FLAG_AUDIO: u32 = 0x8000_0000;
const FLAG_CURSOR: u32 = 0x4000_0000;
const FLAG_CLIP_TEXT: u32 = 0x2000_0000;
const FLAG_CLIP_FILE: u32 = 0x1000_0000;
const FLAG_MASK: u32 = 0xF000_0000;

struct PresentState {
    mode_label: String,
    cur_w: u16,
    cur_h: u16,
    next_present: Instant,
    fps_window_start: Instant,
    fps_window_frames: u32,
    last_presented_at: Instant,
}

fn record_presented(ps: &mut PresentState, state: &Connection, fw: u16, fh: u16) {
    if fw == 0 || fh == 0 {
        return;
    }
    if (fw, fh) != (ps.cur_w, ps.cur_h) {
        ps.cur_w = fw;
        ps.cur_h = fh;
        state
            .desktop_size
            .store(runner::pack_size((ps.cur_w, ps.cur_h)), Ordering::Relaxed);
        *state.status.lock().expect("Android status lock") =
            format!("已连接 · {} · {}×{}", ps.mode_label, ps.cur_w, ps.cur_h);
    }
    let now = Instant::now();
    let interval_ms = state.present_interval_ms.load(Ordering::Relaxed).clamp(4, 50);
    ps.next_present = now + Duration::from_millis(u64::from(interval_ms));
    ps.fps_window_frames += 1;
    ps.last_presented_at = now;
    let win_elapsed = now.duration_since(ps.fps_window_start);
    if win_elapsed >= Duration::from_millis(500) {
        let fps = ((u128::from(ps.fps_window_frames) * 1000) / win_elapsed.as_millis().max(1)) as u32;
        state.live_fps.store(fps.min(240), Ordering::Relaxed);
        ps.fps_window_start = now;
        ps.fps_window_frames = 0;
    }
    state.has_first_frame.store(true, Ordering::Release);
}

fn present_frame(ps: &mut PresentState, state: &Connection, fw: u16, fh: u16, rgba: &[u8]) {
    if fw == 0 || fh == 0 {
        return;
    }
    if let Some(surface) = SURFACE.lock().expect("Android surface lock").as_mut()
        && surface.present_rgba(fw, fh, rgba)
    {
        record_presented(ps, state, fw, fh);
    }
}

enum ActiveDecoder {
    Surface(AndroidSurfaceH264Decoder),
    Cpu {
        dec: Box<dyn H264Decoder>,
        pending: bool,
    },
    WaitingSurface,
}

impl ActiveDecoder {
    fn has_pending(&self) -> bool {
        match self {
            Self::Surface(s) => s.has_pending(),
            Self::Cpu { pending, .. } => *pending,
            Self::WaitingSurface => false,
        }
    }
}

fn sync_surface_decoder(
    active: &mut ActiveDecoder,
    state: &Connection,
    init_w: u16,
    init_h: u16,
    request_idr: bool,
) -> bool {
    let cur_id = SURFACE
        .lock()
        .expect("Android surface lock")
        .as_ref()
        .map(|s| s.acquire_handle().id());
    if let ActiveDecoder::Surface(s) = active
        && Some(s.window_id()) == cur_id
    {
        return false;
    }
    if cur_id.is_none() {
        let changed = !matches!(active, ActiveDecoder::WaitingSurface);
        *active = ActiveDecoder::WaitingSurface;
        return changed;
    }
    // 必须先释放旧的 Surface MediaCodec，再让新解码器绑定新的 ANativeWindow。
    *active = ActiveDecoder::WaitingSurface;
    let handle = SURFACE
        .lock()
        .expect("Android surface lock")
        .as_ref()
        .map(|s| s.acquire_handle());
    let Some(handle) = handle else {
        return false;
    };
    match crate::egfx::create_android_surface_h264_decoder(handle, init_w, init_h) {
        Ok(dec) => {
            *active = ActiveDecoder::Surface(dec);
            if request_idr {
                state.qv_idr_pending.store(true, Ordering::Relaxed);
            }
            true
        }
        Err(err) => {
            runner::android_log(&format!(
                "QuickView Surface 解码器初始化失败，降级 CPU 渲染: {err}"
            ));
            if let Ok(dec) = crate::egfx::create_android_h264_decoder() {
                *active = ActiveDecoder::Cpu {
                    dec,
                    pending: false,
                };
                if request_idr {
                    state.qv_idr_pending.store(true, Ordering::Relaxed);
                }
                true
            } else {
                false
            }
        }
    }
}

fn submit_video_au(
    decoder: &mut ActiveDecoder,
    au: &[u8],
    state: &Connection,
    ps: &mut PresentState,
    init_w: u16,
    init_h: u16,
    last_frame: &mut Option<CachedFrame>,
) -> bool {
    match decoder {
        ActiveDecoder::Surface(s) => {
            if let Err(err) = s.submit(au) {
                runner::android_log(&format!("QuickView Surface submit error: {err}, resetting"));
                *decoder = ActiveDecoder::WaitingSurface;
                sync_surface_decoder(decoder, state, ps.cur_w.max(init_w), ps.cur_h.max(init_h), true);
                return false;
            }
            true
        }
        ActiveDecoder::Cpu { dec, pending } => match dec.submit(au) {
            Ok(DecodeStatus::Ready(DecodedPicture::Rgba(pic))) => {
                *pending = false;
                let fw = u16::try_from(pic.width()).unwrap_or(0);
                let fh = u16::try_from(pic.height()).unwrap_or(0);
                if !state.output_suppressed.load(Ordering::Relaxed) {
                    present_frame(ps, state, fw, fh, pic.data());
                }
                *last_frame = Some(CachedFrame {
                    w: fw,
                    h: fh,
                    rgba: pic.data().to_vec(),
                });
                true
            }
            Ok(DecodeStatus::Pending) => {
                *pending = true;
                true
            }
            Ok(_) => true,
            Err(err) => {
                runner::android_log(&format!("QuickView H264 decode error: {err}, resetting"));
                if let Ok(next_dec) = crate::egfx::create_android_h264_decoder() {
                    *dec = next_dec;
                    *pending = false;
                }
                false
            }
        },
        ActiveDecoder::WaitingSurface => false,
    }
}

fn poll_and_present(
    decoder: &mut ActiveDecoder,
    ps: &mut PresentState,
    state: &Connection,
    init_w: u16,
    init_h: u16,
    last_frame: &mut Option<CachedFrame>,
) {
    let allow_render = !state.output_suppressed.load(Ordering::Relaxed);
    let pace_30fps = state.present_interval_ms.load(Ordering::Relaxed) >= 25;
    let should_present = !pace_30fps || Instant::now() >= ps.next_present;

    match decoder {
        ActiveDecoder::Surface(s) => match s.poll_render(allow_render && should_present) {
            Ok(Some((fw, fh))) => record_presented(ps, state, fw, fh),
            Ok(None) => {}
            Err(err) => {
                runner::android_log(&format!("QuickView Surface 解码异常，重建: {err}"));
                *decoder = ActiveDecoder::WaitingSurface;
                sync_surface_decoder(decoder, state, ps.cur_w.max(init_w), ps.cur_h.max(init_h), true);
            }
        },
        ActiveDecoder::Cpu { dec, pending } => {
            let mut latest_pic = None;
            while let Some(res) = dec.poll_decoded() {
                if let Ok(DecodedPicture::Rgba(pic)) = res {
                    latest_pic = Some(pic);
                }
            }
            *pending = false;
            if let Some(pic) = latest_pic {
                let fw = u16::try_from(pic.width()).unwrap_or(0);
                let fh = u16::try_from(pic.height()).unwrap_or(0);
                if allow_render && should_present {
                    present_frame(ps, state, fw, fh, pic.data());
                }
                *last_frame = Some(CachedFrame {
                    w: fw,
                    h: fh,
                    rgba: pic.data().to_vec(),
                });
            }
        }
        ActiveDecoder::WaitingSurface => {}
    }
}

struct CachedFrame {
    w: u16,
    h: u16,
    rgba: Vec<u8>,
}

pub(super) fn run_quickview(
    relay: ControllerProfile,
    bitrate_kbps: i32,
    state: &Arc<Connection>,
    input: mpsc::Receiver<Vec<InputMessage>>,
) -> runner::RunExit {
    match run_inner(relay, bitrate_kbps, state, input) {
        Ok(()) => runner::RunExit::Disconnected,
        Err(err) => runner::RunExit::Failed(err),
    }
}

fn read_exact_or_timeout(
    stream: &mut TcpStream,
    buf: &mut [u8],
    state: &Connection,
) -> io::Result<bool> {
    let mut off = 0usize;
    while off < buf.len() {
        if state.cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        match stream.read(&mut buf[off..]) {
            Ok(0) => return Ok(false),
            Ok(n) => off += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {
                if off == 0 {
                    return Err(e);
                }
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

fn run_inner(
    relay: ControllerProfile,
    bitrate_kbps: i32,
    state: &Arc<Connection>,
    input: mpsc::Receiver<Vec<InputMessage>>,
) -> anyhow::Result<()> {
    *state.status.lock().expect("Android status lock") = "正在连接 QuickView…".into();
    let req_display = (*state.desired_spec.lock().expect("Android resize lock"))
        .map(|s| (u32::from(s.width), u32::from(s.height), Some(s.scale)));

    let status_state = Arc::clone(state);
    let qv = QuickViewSession::open(relay, bitrate_kbps, req_display, move |msg| {
        *status_state.status.lock().expect("Android status lock") = msg;
    })?;
    let mode_label = qv.mode.clone();

    let mut reader = TcpStream::connect(("127.0.0.1", qv.port))?;
    let _ = reader.set_nodelay(true);
    let _ = reader.set_read_timeout(Some(Duration::from_secs(6)));

    let mut hdr = [0u8; 8];
    reader.read_exact(&mut hdr)?;
    let init_w = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]).clamp(16, 8192) as u16;
    let init_h = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]).clamp(16, 8192) as u16;
    state
        .desktop_size
        .store(runner::pack_size((init_w, init_h)), Ordering::Relaxed);
    *state.status.lock().expect("Android status lock") =
        format!("已连接 · {mode_label} · {init_w}×{init_h}");
    runner::android_log(&format!(
        "QuickView connected ({mode_label}): {init_w}x{init_h}"
    ));

    let _ = reader.set_read_timeout(Some(Duration::from_millis(20)));
    let is_relay = mode_label == "中继";
    if bitrate_kbps == 0 {
        let target = if is_relay {
            ANDROID_RELAY_AUTO_BITRATE_KBPS
        } else {
            ANDROID_LAN_AUTO_BITRATE_KBPS
        };
        state.qv_bitrate_kbps.store(target, Ordering::Relaxed);
    }
    let mut writer = reader.try_clone()?;
    let writer_state = Arc::clone(state);
    let writer_handle = std::thread::Builder::new()
        .name("quickview-input".into())
        .spawn(move || {
            let mut suppressed = writer_state.output_suppressed.load(Ordering::Relaxed);
            let mut muted = writer_state.audio_muted.load(Ordering::Relaxed);
            let mut out = String::with_capacity(512);
            let mut unicode_buf = String::new();
            let mut last_move: Option<(u16, u16)> = None;

            let flush_unicode = |ub: &mut String, buf: &mut String| {
                if !ub.is_empty() {
                    let _ = writeln!(buf, "t {}", encode_base64(ub.as_bytes()));
                    ub.clear();
                }
            };
            let flush_move = |mv: &mut Option<(u16, u16)>, buf: &mut String| {
                if let Some((x, y)) = mv.take() {
                    let _ = writeln!(buf, "m {x} {y}");
                }
            };

            while !writer_state.cancelled.load(Ordering::Relaxed) {
                out.clear();
                if writer_state.release.swap(false, Ordering::Relaxed) {
                    for _ in input.try_iter().take(128) {}
                    out.push_str("r\n");
                } else {
                    let first = input.recv_timeout(Duration::from_millis(15)).ok();
                    for batch in first.into_iter().chain(input.try_iter().take(63)) {
                        for msg in batch {
                            match msg {
                                InputMessage::ReleaseAll => {
                                    flush_unicode(&mut unicode_buf, &mut out);
                                    last_move = None;
                                    out.push_str("r\n");
                                }
                                InputMessage::Operation(op) => match op {
                                    Operation::MouseMove(pos) => {
                                        flush_unicode(&mut unicode_buf, &mut out);
                                        last_move = Some((pos.x, pos.y));
                                    }
                                    Operation::MouseButtonPressed(btn) => {
                                        flush_unicode(&mut unicode_buf, &mut out);
                                        flush_move(&mut last_move, &mut out);
                                        if let Some(code) = map_mouse_btn(btn) {
                                            let _ = writeln!(out, "b {code} 1");
                                        }
                                    }
                                    Operation::MouseButtonReleased(btn) => {
                                        flush_unicode(&mut unicode_buf, &mut out);
                                        flush_move(&mut last_move, &mut out);
                                        if let Some(code) = map_mouse_btn(btn) {
                                            let _ = writeln!(out, "b {code} 0");
                                        }
                                    }
                                    Operation::WheelRotations(w) => {
                                        flush_unicode(&mut unicode_buf, &mut out);
                                        flush_move(&mut last_move, &mut out);
                                        let steps = wheel_units_to_qv_steps(w.rotation_units);
                                        if steps != 0 {
                                            let cmd = if w.is_vertical { 'w' } else { 'h' };
                                            let _ = writeln!(out, "{cmd} {steps}");
                                        }
                                    }
                                    Operation::KeyPressed(sc) => {
                                        flush_unicode(&mut unicode_buf, &mut out);
                                        flush_move(&mut last_move, &mut out);
                                        if let Some(vk) = scancode_to_vk(sc.as_u16()) {
                                            let _ = writeln!(out, "k {vk} 1");
                                        }
                                    }
                                    Operation::KeyReleased(sc) => {
                                        flush_unicode(&mut unicode_buf, &mut out);
                                        flush_move(&mut last_move, &mut out);
                                        if let Some(vk) = scancode_to_vk(sc.as_u16()) {
                                            let _ = writeln!(out, "k {vk} 0");
                                        }
                                    }
                                    Operation::UnicodeKeyPressed(ch) => {
                                        flush_move(&mut last_move, &mut out);
                                        unicode_buf.push(ch);
                                    }
                                    Operation::UnicodeKeyReleased(_) => {}
                                },
                            }
                        }
                    }
                    flush_move(&mut last_move, &mut out);
                    flush_unicode(&mut unicode_buf, &mut out);
                }

                if let Some(text) = writer_state.clipboard.take_local_text() {
                    let _ = writeln!(out, "C {}", encode_base64(text.as_bytes()));
                }
                let next_sup = writer_state.output_suppressed.load(Ordering::Relaxed);
                if next_sup != suppressed {
                    suppressed = next_sup;
                    let _ = writeln!(out, "P {}", u8::from(suppressed));
                }
                let next_mute = writer_state.audio_muted.load(Ordering::Relaxed);
                if next_mute != muted {
                    muted = next_mute;
                    let _ = writeln!(out, "A {}", u8::from(!muted));
                }
                let req_br = writer_state.qv_bitrate_kbps.swap(-1, Ordering::Relaxed);
                if req_br >= 0 {
                    let effective = if req_br == 0 {
                        if is_relay {
                            ANDROID_RELAY_AUTO_BITRATE_KBPS
                        } else {
                            ANDROID_LAN_AUTO_BITRATE_KBPS
                        }
                    } else {
                        req_br
                    };
                    let _ = writeln!(out, "B {effective}");
                }
                if writer_state.qv_idr_pending.swap(false, Ordering::Relaxed) && !suppressed {
                    out.push_str("P 0\n");
                }
                if writer_state.qv_sas_pending.swap(false, Ordering::Relaxed) {
                    out.push_str("SAS\n");
                }

                if !out.is_empty() && writer.write_all(out.as_bytes()).is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(Shutdown::Both);
        })?;

    let mut decoder = ActiveDecoder::WaitingSurface;
    sync_surface_decoder(&mut decoder, state, init_w, init_h, false);
    state.surface_dirty.store(false, Ordering::Release);
    let audio = AudioPlayback::new();
    let mut pcm_scratch = Vec::new();
    let mut payload = Vec::new();
    let mut last_frame: Option<CachedFrame> = None;
    let mut ps = PresentState {
        mode_label: mode_label.clone(),
        cur_w: init_w,
        cur_h: init_h,
        next_present: Instant::now(),
        fps_window_start: Instant::now(),
        fps_window_frames: 0,
        last_presented_at: Instant::now(),
    };
    let mut traffic_window_start = Instant::now();
    let mut traffic_window_total = 0u64;
    let mut read_timeout_ms: u64 = 20;
    let mut remote_eof = false;
    let mut last_idr: Option<Vec<u8>> = None;
    let mut awaiting_idr = true;
    let mut missed_frames_after_idr = false;
    let mut ever_submitted_video = false;

    while !state.cancelled.load(Ordering::Relaxed) {
        let (rx_total, tx_total) = qv.traffic_bytes();
        state.rx_bytes.store(rx_total, Ordering::Relaxed);
        state.tx_bytes.store(tx_total, Ordering::Relaxed);
        let t_now = Instant::now();
        let t_elapsed = t_now.duration_since(traffic_window_start);
        if t_elapsed >= Duration::from_millis(500) {
            let total = rx_total.saturating_add(tx_total);
            let delta = total.saturating_sub(traffic_window_total);
            let bps = (u128::from(delta) * 1000) / t_elapsed.as_millis().max(1);
            state.live_bps.store(bps as u64, Ordering::Relaxed);
            traffic_window_total = total;
            traffic_window_start = t_now;
        }

        if state.surface_dirty.swap(false, Ordering::AcqRel) {
            let changed = sync_surface_decoder(
                &mut decoder,
                state,
                ps.cur_w.max(init_w),
                ps.cur_h.max(init_h),
                ever_submitted_video,
            );
            if changed && !matches!(decoder, ActiveDecoder::WaitingSurface) {
                awaiting_idr = true;
                if let Some(idr) = last_idr.as_deref() {
                    if !ever_submitted_video && !missed_frames_after_idr {
                        if submit_video_au(
                            &mut decoder,
                            idr,
                            state,
                            &mut ps,
                            init_w,
                            init_h,
                            &mut last_frame,
                        ) {
                            awaiting_idr = false;
                            ever_submitted_video = true;
                        }
                    } else {
                        let _ = submit_video_au(
                            &mut decoder,
                            idr,
                            state,
                            &mut ps,
                            init_w,
                            init_h,
                            &mut last_frame,
                        );
                    }
                }
            }
            if matches!(decoder, ActiveDecoder::Cpu { .. })
                && let Some(cached) = &last_frame
                && !state.output_suppressed.load(Ordering::Relaxed)
            {
                present_frame(&mut ps, state, cached.w, cached.h, &cached.rgba);
            }
        }

        poll_and_present(
            &mut decoder,
            &mut ps,
            state,
            init_w,
            init_h,
            &mut last_frame,
        );

        let want_timeout_ms = if decoder.has_pending() { 2 } else { 20 };
        if want_timeout_ms != read_timeout_ms {
            let _ = reader.set_read_timeout(Some(Duration::from_millis(want_timeout_ms)));
            read_timeout_ms = want_timeout_ms;
        }

        let mut pkt_hdr = [0u8; 16];
        match read_exact_or_timeout(&mut reader, &mut pkt_hdr, state) {
            Ok(true) => {}
            Ok(false) => {
                remote_eof = !state.cancelled.load(Ordering::Relaxed);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {
                if Instant::now().duration_since(ps.last_presented_at) >= Duration::from_millis(1500)
                    && state.live_fps.load(Ordering::Relaxed) != 0
                {
                    state.live_fps.store(0, Ordering::Relaxed);
                    ps.fps_window_start = Instant::now();
                    ps.fps_window_frames = 0;
                }
                continue;
            }
            Err(e) => {
                state.cancelled.store(true, Ordering::Relaxed);
                let _ = writer_handle.join();
                return Err(e.into());
            }
        }

        let n = u32::from_be_bytes([pkt_hdr[0], pkt_hdr[1], pkt_hdr[2], pkt_hdr[3]]);
        let seq = u32::from_be_bytes([pkt_hdr[4], pkt_hdr[5], pkt_hdr[6], pkt_hdr[7]]);
        let flag = n & FLAG_MASK;
        let len = (n & !FLAG_MASK) as usize;

        if len == 0 || len > 32 * 1024 * 1024 {
            remote_eof = !state.cancelled.load(Ordering::Relaxed);
            break;
        }
        payload.resize(len, 0);
        match read_exact_or_timeout(&mut reader, &mut payload, state) {
            Ok(true) => {}
            Ok(false) => {
                remote_eof = !state.cancelled.load(Ordering::Relaxed);
                break;
            }
            Err(e) => {
                state.cancelled.store(true, Ordering::Relaxed);
                let _ = writer_handle.join();
                return Err(e.into());
            }
        }

        match flag {
            FLAG_AUDIO => {
                let muted = state.audio_muted.load(Ordering::Relaxed)
                    || state.output_suppressed.load(Ordering::Relaxed);
                if !muted {
                    if seq == 1 {
                        audio.push_pcm_i16(48_000, 2, &payload);
                    } else {
                        f32_stereo_to_i16_le(&payload, &mut pcm_scratch);
                        audio.push_pcm_i16(48_000, 2, &pcm_scratch);
                    }
                }
            }
            FLAG_CURSOR => {
                if payload.len() >= 8 && &payload[0..4] == b"QVLK" {
                    let locked = if payload[4] != 0 { 1 } else { 0 };
                    state.remote_lock_state.store(locked, Ordering::Relaxed);
                } else if let Some(ptr_bytes) = qvc1_to_pointer_rgba(&payload) {
                    *state.pointer_data.lock().expect("Android pointer lock") = ptr_bytes;
                    state.pointer_gen.fetch_add(1, Ordering::Release);
                }
            }
            FLAG_CLIP_TEXT => {
                if let Ok(text) = String::from_utf8(payload.clone()) {
                    state.clipboard.set_remote_text(text);
                }
            }
            FLAG_CLIP_FILE => {
                // File clipboard is desktop-only for now; discard cleanly.
            }
            0 => {
                let is_idr = is_h264_idr(&payload);
                if is_idr {
                    last_idr = Some(payload.clone());
                    missed_frames_after_idr = false;
                }
                if matches!(decoder, ActiveDecoder::WaitingSurface) {
                    if sync_surface_decoder(
                        &mut decoder,
                        state,
                        ps.cur_w.max(init_w),
                        ps.cur_h.max(init_h),
                        ever_submitted_video,
                    ) {
                        awaiting_idr = true;
                    } else if !is_idr && last_idr.is_some() {
                        missed_frames_after_idr = true;
                    }
                }
                if !matches!(decoder, ActiveDecoder::WaitingSurface) {
                    if awaiting_idr {
                        if is_idr {
                            if submit_video_au(
                                &mut decoder,
                                &payload,
                                state,
                                &mut ps,
                                init_w,
                                init_h,
                                &mut last_frame,
                            ) {
                                awaiting_idr = false;
                                ever_submitted_video = true;
                            } else {
                                state.qv_idr_pending.store(true, Ordering::Relaxed);
                            }
                        } else if !ever_submitted_video
                            && !missed_frames_after_idr
                            && let Some(idr) = last_idr.as_deref()
                        {
                            let ok_idr = submit_video_au(
                                &mut decoder,
                                idr,
                                state,
                                &mut ps,
                                init_w,
                                init_h,
                                &mut last_frame,
                            );
                            let ok_p = ok_idr
                                && submit_video_au(
                                    &mut decoder,
                                    &payload,
                                    state,
                                    &mut ps,
                                    init_w,
                                    init_h,
                                    &mut last_frame,
                                );
                            if ok_p {
                                awaiting_idr = false;
                                ever_submitted_video = true;
                            } else {
                                awaiting_idr = true;
                                state.qv_idr_pending.store(true, Ordering::Relaxed);
                            }
                        } else {
                            // 丢弃未建立参考帧前的 P 帧，防止解码器在全 0 绿屏缓冲上渲染。
                            state.qv_idr_pending.store(true, Ordering::Relaxed);
                        }
                    } else if !submit_video_au(
                        &mut decoder,
                        &payload,
                        state,
                        &mut ps,
                        init_w,
                        init_h,
                        &mut last_frame,
                    ) {
                        awaiting_idr = true;
                        state.qv_idr_pending.store(true, Ordering::Relaxed);
                    }
                }
                poll_and_present(
                    &mut decoder,
                    &mut ps,
                    state,
                    init_w,
                    init_h,
                    &mut last_frame,
                );
            }
            _ => {}
        }
    }

    let unexpected_eof = remote_eof && !state.cancelled.load(Ordering::Relaxed);
    state.cancelled.store(true, Ordering::Relaxed);
    let _ = reader.shutdown(Shutdown::Both);
    let _ = writer_handle.join();
    if unexpected_eof {
        anyhow::bail!("远端会话已切换或断开");
    }
    Ok(())
}

fn map_mouse_btn(btn: MouseButton) -> Option<u8> {
    match btn {
        MouseButton::Left => Some(0),
        MouseButton::Right => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::X1 => Some(3),
        MouseButton::X2 => Some(4),
    }
}
