//! Android JNI 桥接入口：导出 `RdpBridge` 原生方法并管理会话生命周期。

mod clipboard;
mod quickview_proto;
mod quickview_runner;
mod runner;
pub(crate) mod surface;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering},
    mpsc,
};

use clipboard::AndroidClipboard;
use ironrdp::input::{MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use jni::{
    JNIEnv,
    objects::{JClass, JObject, JString},
    sys::{jboolean, jbyteArray, jint, jlong, jstring},
};
use runner::{RunExit, pack_size, run, sanitize_screen_spec};
use surface::NativeSurface;

use crate::{
    connection::{ConnectionOptions, WakeFd},
    input::InputMessage,
    screens::ScreenSpec,
};

pub(super) static SURFACE: Mutex<Option<NativeSurface>> = Mutex::new(None);
static CURRENT: Mutex<Option<Arc<Connection>>> = Mutex::new(None);

pub(super) struct Connection {
    pub input: mpsc::SyncSender<Vec<InputMessage>>,
    pub wake: Arc<WakeFd>,
    pub cancelled: AtomicBool,
    pub release: AtomicBool,
    pub surface_dirty: AtomicBool,
    pub has_first_frame: AtomicBool,
    pub audio_muted: AtomicBool,
    pub output_suppressed: AtomicBool,
    pub present_interval_ms: AtomicU32,
    pub live_fps: AtomicU32,
    pub rx_bytes: AtomicU64,
    pub tx_bytes: AtomicU64,
    pub live_bps: AtomicU64,
    pub desired_spec: Mutex<Option<ScreenSpec>>,
    pub desktop_size: AtomicU32,
    pub pointer_gen: AtomicU32,
    pub pointer_data: Mutex<Vec<u8>>,
    pub(super) clipboard: AndroidClipboard,
    pub qv_bitrate_kbps: AtomicI32,
    pub qv_sas_pending: AtomicBool,
    pub qv_idr_pending: AtomicBool,
    pub remote_lock_state: AtomicI32,
    pub is_quickview: bool,
    pub status: Mutex<String>,
}

pub(crate) fn log_info(msg: &str) {
    runner::android_log(msg);
}

fn current() -> Option<Arc<Connection>> {
    CURRENT.lock().expect("Android connection lock").clone()
}

fn send(input: Vec<InputMessage>) {
    if let Some(connection) = current() {
        if connection.input.try_send(input).is_err() {
            connection.release.store(true, Ordering::Relaxed);
        }
        connection.wake.signal();
    }
}

fn pin_from_str(value: &str) -> Option<[u8; 32]> {
    let hex: String = value
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != ':')
        .collect();
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut pin = [0; 32];
    for (index, byte) in pin.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(pin)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_claimInvite(
    mut env: JNIEnv,
    _: JClass,
    invite: JString,
) -> jstring {
    let Ok(token) = env.get_string(&invite) else {
        return std::ptr::null_mut();
    };
    let token: String = token.into();
    match quickdesk_relay_core::invitation::claim(&token) {
        Ok(profile) => env
            .new_string(profile)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_setSurface(
    env: JNIEnv,
    _: JClass,
    surface: JObject,
) {
    let next = NativeSurface::from_surface(&env, &surface);
    *SURFACE.lock().expect("Android surface lock") = next;
    if let Some(connection) = current() {
        connection.surface_dirty.store(true, Ordering::Release);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_start(
    mut env: JNIEnv,
    _: JClass,
    host: JString,
    port: jint,
    user: JString,
    secret: JString,
    pin: JString,
    tunnel: JString,
    width: jint,
    height: jint,
    scale: jint,
) -> jboolean {
    let result = (|| {
        let host: String = env.get_string(&host).ok()?.into();
        let user: String = env.get_string(&user).ok()?.into();
        let password: String = env.get_string(&secret).ok()?.into();
        let pin_text: String = env.get_string(&pin).ok()?.into();
        let pin = pin_from_str(&pin_text)?;
        let relay_text: String = env.get_string(&tunnel).ok()?.into();
        let relay = if relay_text.is_empty() {
            None
        } else {
            Some(serde_json::from_str(&relay_text).ok()?)
        };
        let port = u16::try_from(port).ok().filter(|port| *port != 0)?;
        if host.is_empty() || user.is_empty() {
            return None;
        }
        let (domain, username) = match user.split_once('\\') {
            Some((domain, username)) => (Some(domain.to_owned()), username.to_owned()),
            None => (None, user),
        };
        let spec = sanitize_screen_spec(width, height, scale);
        let options = ConnectionOptions {
            host,
            port,
            username,
            password,
            domain,
            desktop_width: spec.width,
            desktop_height: spec.height,
            strict_cert: true,
            screens: vec![spec],
            enable_egfx: true,
            enable_audio: true,
            keep_animations: true,
        };
        let wake = Arc::new(WakeFd::new().ok()?);
        let (sender, receiver) = mpsc::sync_channel(128);
        let (clip_tx, clip_rx) = mpsc::channel();
        let clipboard = AndroidClipboard::new(clip_tx, Arc::clone(&wake));
        let state = Arc::new(Connection {
            input: sender,
            wake,
            cancelled: AtomicBool::new(false),
            release: AtomicBool::new(false),
            surface_dirty: AtomicBool::new(false),
            has_first_frame: AtomicBool::new(false),
            audio_muted: AtomicBool::new(false),
            output_suppressed: AtomicBool::new(false),
            present_interval_ms: AtomicU32::new(8),
            live_fps: AtomicU32::new(0),
            rx_bytes: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
            live_bps: AtomicU64::new(0),
            desired_spec: Mutex::new(Some(spec)),
            desktop_size: AtomicU32::new(pack_size((spec.width, spec.height))),
            pointer_gen: AtomicU32::new(0),
            pointer_data: Mutex::new(vec![0]),
            clipboard,
            qv_bitrate_kbps: AtomicI32::new(-1),
            qv_sas_pending: AtomicBool::new(false),
            qv_idr_pending: AtomicBool::new(false),
            remote_lock_state: AtomicI32::new(-1),
            is_quickview: false,
            status: Mutex::new("正在连接…".into()),
        });
        let worker = Arc::clone(&state);
        std::thread::Builder::new()
            .name("quickdesk-rdp".into())
            .spawn(move || {
                *worker.status.lock().expect("Android status lock") = match run(
                    options,
                    pin,
                    &worker,
                    receiver,
                    clip_rx,
                    relay,
                ) {
                    RunExit::Disconnected => "已断开".into(),
                    RunExit::Terminated(reason) => format!("会话已结束：{reason}"),
                    RunExit::Failed(error) => format!("连接结束：{error:#}"),
                };
            })
            .ok()?;
        let prior = CURRENT
            .lock()
            .expect("Android connection lock")
            .replace(state);
        if let Some(prior) = prior {
            prior.cancelled.store(true, Ordering::Relaxed);
            prior.wake.signal();
        }
        Some(())
    })();
    u8::from(result.is_some())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_startQuickView(
    mut env: JNIEnv,
    _: JClass,
    tunnel: JString,
    width: jint,
    height: jint,
    scale: jint,
    bitrate_kbps: jint,
) -> jboolean {
    let result = (|| {
        let relay_text: String = env.get_string(&tunnel).ok()?.into();
        if relay_text.trim().is_empty() {
            return None;
        }
        let relay: quickdesk_relay_core::ControllerProfile =
            serde_json::from_str(&relay_text).ok()?;
        let spec = sanitize_screen_spec(width, height, scale);
        let wake = Arc::new(WakeFd::new().ok()?);
        let (sender, receiver) = mpsc::sync_channel(128);
        let (clip_tx, _clip_rx) = mpsc::channel();
        let clipboard = AndroidClipboard::new(clip_tx, Arc::clone(&wake));
        let state = Arc::new(Connection {
            input: sender,
            wake,
            cancelled: AtomicBool::new(false),
            release: AtomicBool::new(false),
            surface_dirty: AtomicBool::new(false),
            has_first_frame: AtomicBool::new(false),
            audio_muted: AtomicBool::new(false),
            output_suppressed: AtomicBool::new(false),
            present_interval_ms: AtomicU32::new(8),
            live_fps: AtomicU32::new(0),
            rx_bytes: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
            live_bps: AtomicU64::new(0),
            desired_spec: Mutex::new(Some(spec)),
            desktop_size: AtomicU32::new(pack_size((spec.width, spec.height))),
            pointer_gen: AtomicU32::new(0),
            pointer_data: Mutex::new(vec![0]),
            clipboard,
            qv_bitrate_kbps: AtomicI32::new(-1),
            qv_sas_pending: AtomicBool::new(false),
            qv_idr_pending: AtomicBool::new(false),
            remote_lock_state: AtomicI32::new(-1),
            is_quickview: true,
            status: Mutex::new("正在连接 QuickView…".into()),
        });
        let worker = Arc::clone(&state);
        std::thread::Builder::new()
            .name("quickdesk-qv".into())
            .spawn(move || {
                *worker.status.lock().expect("Android status lock") =
                    match quickview_runner::run_quickview(relay, bitrate_kbps, &worker, receiver) {
                        RunExit::Disconnected => "已断开".into(),
                        RunExit::Terminated(reason) => format!("会话已结束：{reason}"),
                        RunExit::Failed(error) => format!("连接结束：{error:#}"),
                    };
            })
            .ok()?;
        let prior = CURRENT
            .lock()
            .expect("Android connection lock")
            .replace(state);
        if let Some(prior) = prior {
            prior.cancelled.store(true, Ordering::Relaxed);
            prior.wake.signal();
        }
        Some(())
    })();
    u8::from(result.is_some())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_setQuickViewBitrate(
    _: JNIEnv,
    _: JClass,
    kbps: jint,
) {
    if let Some(connection) = current() {
        connection.qv_bitrate_kbps.store(kbps, Ordering::Relaxed);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_sendSas(_: JNIEnv, _: JClass) {
    if let Some(connection) = current() {
        connection.qv_sas_pending.store(true, Ordering::Relaxed);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_remoteLockState(
    _: JNIEnv,
    _: JClass,
) -> jint {
    current().map_or(-1, |c| c.remote_lock_state.load(Ordering::Relaxed))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_resize(
    _: JNIEnv,
    _: JClass,
    width: jint,
    height: jint,
    scale: jint,
) {
    if let Some(connection) = current() {
        *connection
            .desired_spec
            .lock()
            .expect("Android resize lock") = Some(sanitize_screen_spec(width, height, scale));
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_stop(_: JNIEnv, _: JClass) {
    let mut was_quickview = false;
    if let Some(connection) = CURRENT.lock().expect("Android connection lock").take() {
        was_quickview = connection.is_quickview;
        connection.cancelled.store(true, Ordering::Relaxed);
        connection.wake.signal();
    }
    if !was_quickview
        && let Some(surface) = SURFACE.lock().expect("Android surface lock").as_mut()
    {
        surface.clear();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_hasFirstFrame(
    _: JNIEnv,
    _: JClass,
) -> jboolean {
    u8::from(current().is_some_and(|c| c.has_first_frame.load(Ordering::Acquire)))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_release(_: JNIEnv, _: JClass) {
    if let Some(connection) = current() {
        connection.release.store(true, Ordering::Relaxed);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_setAudioMuted(
    _: JNIEnv,
    _: JClass,
    muted: jboolean,
) {
    if let Some(connection) = current() {
        connection
            .audio_muted
            .store(muted != 0, Ordering::Relaxed);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_setOutputSuppressed(
    _: JNIEnv,
    _: JClass,
    suppressed: jboolean,
) {
    if let Some(connection) = current() {
        connection
            .output_suppressed
            .store(suppressed != 0, Ordering::Relaxed);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_setPresentFps(
    _: JNIEnv,
    _: JClass,
    fps: jint,
) {
    let interval_ms = if fps <= 30 { 33 } else { 8 };
    if let Some(connection) = current() {
        connection
            .present_interval_ms
            .store(interval_ms, Ordering::Relaxed);
        connection.wake.signal();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_status(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    let status = current().map_or_else(
        || "已断开".into(),
        |c| c.status.lock().expect("Android status lock").clone(),
    );
    env.new_string(status)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_desktopSize(
    _: JNIEnv,
    _: JClass,
) -> jint {
    current().map_or(0, |c| c.desktop_size.load(Ordering::Relaxed) as jint)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_perfStats(
    _: JNIEnv,
    _: JClass,
) -> jint {
    let fps = current().map_or(0, |c| c.live_fps.load(Ordering::Relaxed));
    let decode_ms = crate::egfx::last_decode_ms();
    (((fps & 0xffff) << 16) | (decode_ms & 0xffff)) as jint
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_rxBytes(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    current().map_or(0, |c| c.rx_bytes.load(Ordering::Relaxed) as jlong)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_txBytes(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    current().map_or(0, |c| c.tx_bytes.load(Ordering::Relaxed) as jlong)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_liveBytesPerSec(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    current().map_or(0, |c| c.live_bps.load(Ordering::Relaxed) as jlong)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_pointerGen(
    _: JNIEnv,
    _: JClass,
) -> jint {
    current().map_or(0, |c| c.pointer_gen.load(Ordering::Acquire) as jint)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_pointerData(
    env: JNIEnv,
    _: JClass,
) -> jbyteArray {
    let Some(connection) = current() else {
        return std::ptr::null_mut();
    };
    let data = connection.pointer_data.lock().expect("Android pointer lock");
    env.byte_array_from_slice(&data)
        .map(|arr| arr.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_clipboardSend(
    mut env: JNIEnv,
    _: JClass,
    text: JString,
) -> jboolean {
    let Some(connection) = current() else {
        return 0;
    };
    let Ok(text) = env.get_string(&text) else {
        return 0;
    };
    u8::from(connection.clipboard.push_local_text(text.into()))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_clipboardTake(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    let Some(connection) = current() else {
        return std::ptr::null_mut();
    };
    let Some(text) = connection.clipboard.latest_remote_text() else {
        return std::ptr::null_mut();
    };
    env.new_string(text)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_pointer(
    _: JNIEnv,
    _: JClass,
    x: jint,
    y: jint,
    action: jint,
) {
    let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
        return;
    };
    let mut operations = vec![InputMessage::Operation(Operation::MouseMove(
        MousePosition { x, y },
    ))];
    match action {
        1 => operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
            MouseButton::Left,
        ))),
        2 => operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
            MouseButton::Left,
        ))),
        3 => operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
            MouseButton::Right,
        ))),
        4 => operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
            MouseButton::Right,
        ))),
        5 => operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
            MouseButton::Middle,
        ))),
        6 => operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
            MouseButton::Middle,
        ))),
        7 => operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
            MouseButton::X1,
        ))),
        8 => operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
            MouseButton::X1,
        ))),
        9 => operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
            MouseButton::X2,
        ))),
        10 => operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
            MouseButton::X2,
        ))),
        11 => {
            operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
                MouseButton::Left,
            )));
            operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
                MouseButton::Left,
            )));
        }
        12 => {
            operations.push(InputMessage::Operation(Operation::MouseButtonPressed(
                MouseButton::Right,
            )));
            operations.push(InputMessage::Operation(Operation::MouseButtonReleased(
                MouseButton::Right,
            )));
        }
        _ => {}
    }
    send(operations);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_wheel(
    _: JNIEnv,
    _: JClass,
    delta: jint,
) {
    send(vec![InputMessage::Operation(Operation::WheelRotations(
        WheelRotations {
            is_vertical: true,
            rotation_units: delta.clamp(-240, 240) as i16,
        },
    ))]);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_hwheel(
    _: JNIEnv,
    _: JClass,
    delta: jint,
) {
    send(vec![InputMessage::Operation(Operation::WheelRotations(
        WheelRotations {
            is_vertical: false,
            rotation_units: delta.clamp(-240, 240) as i16,
        },
    ))]);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_key(
    _: JNIEnv,
    _: JClass,
    scancode: jint,
    pressed: jboolean,
) {
    let scancode = Scancode::from_u16(scancode as u16);
    let op = if pressed != 0 {
        Operation::KeyPressed(scancode)
    } else {
        Operation::KeyReleased(scancode)
    };
    send(vec![InputMessage::Operation(op)]);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_shortcut(
    _: JNIEnv,
    _: JClass,
    first: jint,
    second: jint,
) {
    let first = Scancode::from_u16(first as u16);
    let mut operations = vec![Operation::KeyPressed(first)];
    if second != 0 {
        let second = Scancode::from_u16(second as u16);
        operations.extend([
            Operation::KeyPressed(second),
            Operation::KeyReleased(second),
        ]);
    }
    operations.push(Operation::KeyReleased(first));
    send(
        operations
            .into_iter()
            .map(InputMessage::Operation)
            .collect(),
    );
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_text(
    mut env: JNIEnv,
    _: JClass,
    text: JString,
) {
    let Ok(text) = env.get_string(&text) else {
        return;
    };
    let text: String = text.into();
    send(
        text.chars()
            .take(2048)
            .flat_map(|ch| {
                [
                    Operation::UnicodeKeyPressed(ch),
                    Operation::UnicodeKeyReleased(ch),
                ]
            })
            .map(InputMessage::Operation)
            .collect(),
    );
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_generateClientIdentity(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    let identity = quickdesk_relay_core::generate_client_identity();
    match serde_json::to_string(&identity) {
        Ok(json) => env
            .new_string(json)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_pairRelay(
    mut env: JNIEnv,
    _: JClass,
    server_json: JString,
    client_id: JString,
    client_name: JString,
    client_key: JString,
    peer_id: JString,
    pair_code: JString,
) -> jstring {
    let result = (|| -> anyhow::Result<String> {
        let server_str: String = env.get_string(&server_json)?.into();
        let server: quickdesk_relay_core::ServerConfig = serde_json::from_str(&server_str)?;
        let cid: String = env.get_string(&client_id)?.into();
        let cname: String = env.get_string(&client_name)?.into();
        let ckey: String = env.get_string(&client_key)?.into();
        let pid: String = env.get_string(&peer_id)?.into();
        let code: String = env.get_string(&pair_code)?.into();
        let paired =
            quickdesk_relay_core::pair_device(server, &cid, &cname, &ckey, &pid, &code, false)?;
        Ok(serde_json::to_string(&paired)?)
    })();
    match result {
        Ok(json) => env
            .new_string(json)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_queryOnline(
    mut env: JNIEnv,
    _: JClass,
    server_json: JString,
    client_id: JString,
    peer_ids_csv: JString,
) -> jstring {
    let result = (|| -> anyhow::Result<String> {
        let server_str: String = env.get_string(&server_json)?.into();
        let server: quickdesk_relay_core::ServerConfig = serde_json::from_str(&server_str)?;
        let cid: String = env.get_string(&client_id)?.into();
        let csv: String = env.get_string(&peer_ids_csv)?.into();
        let peers: Vec<String> = csv
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let states = quickdesk_relay_core::query_online(server, &cid, &peers)?;
        Ok(serde_json::to_string(&states)?)
    })();
    match result {
        Ok(json) => env
            .new_string(json)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_quickdesk_androiddev_RdpBridge_probeFingerprint(
    mut env: JNIEnv,
    _: JClass,
    host: JString,
    port: jint,
    relay_json: JString,
) -> jstring {
    let result = (|| -> anyhow::Result<String> {
        let host_str: String = env.get_string(&host)?.into();
        let relay_str: String = env.get_string(&relay_json)?.into();
        if !relay_str.trim().is_empty() {
            let profile: quickdesk_relay_core::ControllerProfile =
                serde_json::from_str(&relay_str)?;
            let tunnel = quickdesk_relay_core::RelaySession::open(profile, |_| {})?;
            crate::connection::probe_cert_fingerprint("127.0.0.1", tunnel.port)
        } else {
            let p = u16::try_from(port).map_err(|_| anyhow::anyhow!("端口无效"))?;
            crate::connection::probe_cert_fingerprint(&host_str, p)
        }
    })();
    match result {
        Ok(fp) => env
            .new_string(fp)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
            std::ptr::null_mut()
        }
    }
}
