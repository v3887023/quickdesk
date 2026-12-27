//! 窗口模式：winit 窗口 + softbuffer 软件渲染，配合独立线程里的 RDP 会话。
//!
//! 线程模型：
//! - 主线程运行 winit 事件循环，负责每个显示视图的渲染与把本地输入事件发到通道；
//!   同时持有 Windows 剪贴板监听器（`WinClipboard` 要求在有消息循环的 GUI 线程创建）。
//! - `rdp-session` 线程独占 [`Session`]，在短超时轮询中交替处理输入命令、剪贴板事件与读取服务端数据，
//!   通过 [`SharedFrame`] 共享画面，并通过 [`EventLoopProxy`] 通知界面线程。

use std::collections::HashSet;
use std::num::{NonZeroIsize, NonZeroU32};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackendFactory};
use ironrdp::graphics::pointer::DecodedPointer;
use ironrdp::input::Operation;
use tracing::{error, info, trace, warn};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton as WinitMouseButton, WindowEvent};
use winit::event_loop::OwnedDisplayHandle;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Cursor, CursorIcon, CustomCursor, Fullscreen, Window, WindowId};

use crate::audio::{AudioPlayback, AudioStats};
use crate::channels::{self, ChannelAttachments};
use crate::cli::Args;
use crate::clipboard::LocalClipboard;
use crate::connection::{self, ConnectionOptions};
use crate::font::TextRenderer;
use crate::framebuffer::{SharedFrame, SourceRegion, Viewport};
#[cfg(windows)]
use crate::hotkeys::HotkeyHook;
use crate::input::{self, InputMessage};
use crate::screens::ScreenLayout;
use crate::session::{Session, SessionEvent};
use crate::tabbar::{TAB_BAR_HEIGHT, TabBar};

/// 空闲时等待网络可读的时间，定期返回会话循环处理键鼠和剪贴板。
const SESSION_POLL_INTERVAL: Duration = Duration::from_millis(4);
/// 剪贴板超时清理（文件流超时等）的检查间隔。
const CLIPBOARD_TICK_INTERVAL: Duration = Duration::from_millis(250);
/// 帧率统计日志的输出间隔。
const STATS_INTERVAL: Duration = Duration::from_secs(1);
/// 窗口模式下，内容区（含标签栏）最多占本机显示器物理尺寸的比例，留出桌面边距，不顶满屏幕。
const WINDOW_FIT_FRACTION: f64 = 0.80;
/// 远端画面比本机显示器小时，窗口最多放大到远端原生尺寸的该倍数，避免窗口过小或过度放大发虚。
const WINDOW_MAX_UPSCALE: f64 = 1.25;

/// 计算窗口模式下的初始/切屏窗口内部尺寸（含顶部标签栏）：
/// 按本机显示器物理尺寸的 [`WINDOW_FIT_FRACTION`] 等比容纳远端当前虚拟屏画面，
/// 最多放大 [`WINDOW_MAX_UPSCALE`] 倍；拿不到显示器信息时退回远端屏原生尺寸。
fn fitted_window_inner_size(
    remote_width: u16,
    remote_height: u16,
    monitor_size: Option<PhysicalSize<u32>>,
    tab_bar_height: u32,
) -> PhysicalSize<u32> {
    let native_width = u32::from(remote_width);
    let native_height = u32::from(remote_height);
    let Some(monitor_size) = monitor_size else {
        return PhysicalSize::new(native_width, native_height + tab_bar_height);
    };
    let available_width = (f64::from(monitor_size.width) * WINDOW_FIT_FRACTION).max(1.0);
    let available_height =
        (f64::from(monitor_size.height) * WINDOW_FIT_FRACTION - f64::from(tab_bar_height)).max(1.0);
    if native_width == 0 || native_height == 0 {
        return PhysicalSize::new(native_width, native_height + tab_bar_height);
    }
    let scale = (available_width / f64::from(native_width))
        .min(available_height / f64::from(native_height))
        .min(WINDOW_MAX_UPSCALE);
    let width = (f64::from(native_width) * scale).round().max(1.0) as u32;
    let height = (f64::from(native_height) * scale).round().max(1.0) as u32;
    PhysicalSize::new(width, height + tab_bar_height)
}

type Surface = softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>;

/// 标签页宿主保留一个稳定的面板 HWND，移动面板时不重建此子窗口。
#[cfg(windows)]
mod embedded;
#[cfg(windows)]
#[path = "../../../shared/workspace_keys.rs"]
pub(crate) mod keys;
#[cfg(windows)]
mod shortcuts;

/// 后台会话线程发给界面线程的事件。
pub enum UserEvent {
    /// 有新画面可绘制。
    FrameReady,
    /// 远程登录已完成。
    LogonComplete,
    /// 远端更新过程中暂停输入，避免按旧坐标操作正在重排的桌面。
    LayoutChanging,
    /// 服务端返回的显示布局或公开错误，交由窗口线程同步面板后再发通知。
    LayoutResult(Result<ScreenLayout, String>),
    /// 服务端要求恢复默认光标。
    PointerDefault,
    /// 服务端要求隐藏光标。
    PointerHidden,
    /// 服务端下发了新的光标位图。
    PointerBitmap(Arc<DecodedPointer>),
    /// 会话已结束；`reason` 为 `Some` 时表示连接失败或会话被异常终止。
    SessionEnded {
        reason: Option<String>,
        network: Option<connection::NetworkFailure>,
    },
}

/// 以窗口模式运行客户端，直到窗口关闭或会话结束。
pub fn run(args: &Args) -> anyhow::Result<()> {
    run_window(args, false)
}

pub(crate) fn run_window(args: &Args, sidecar: bool) -> anyhow::Result<()> {
    let options = ConnectionOptions::from_args(args)?;
    let layout = Arc::new(ScreenLayout::from_options(&options).context("计算虚拟屏布局失败")?);

    #[cfg(windows)]
    let parents = if sidecar {
        anyhow::ensure!(layout.len() <= crate::sidecar::MAX_PANELS, "初始屏幕过多");
        embedded::tab_parents(crate::sidecar::MAX_PANELS)?
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>()
    } else {
        vec![embedded::parent()?]
    };
    #[cfg(not(windows))]
    let parents = vec![None];

    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .context("创建窗口事件循环失败")?;
    let proxy = event_loop.create_proxy();

    // Windows 剪贴板监听器必须在主线程（winit 消息循环）创建并存活到程序结束。
    #[cfg(windows)]
    crate::clipboard::init_ole_for_main_thread();
    let (local_clipboard, clipboard_rx, clipboard_factory) = if args.no_clipboard {
        (None, None, None)
    } else {
        let (clip_tx, clip_rx) = mpsc::channel::<ClipboardMessage>();
        #[cfg(windows)]
        let local = if sidecar
            && std::env::var("QUICKDESK_CLIPBOARD_SCOPE").as_deref() == Ok("workspace")
        {
            LocalClipboard::workspace(clip_tx, parents.iter().flatten().copied().collect())
        } else {
            LocalClipboard::new(clip_tx)
        };
        #[cfg(not(windows))]
        let local = LocalClipboard::new(clip_tx);
        match local {
            Ok(local) => {
                let factory = local.backend_factory();
                (Some(local), Some(clip_rx), Some(factory))
            }
            Err(error) => {
                warn!("{error:#}，剪贴板同步已禁用");
                (None, None, None)
            }
        }
    };

    // 音频播放后端（仅启用音频时创建；主线程保留一份克隆以便读取统计）。
    let playback = options.enable_audio.then(AudioPlayback::new);
    let audio_stats = playback.as_ref().map(AudioPlayback::stats);

    let (desktop_width, desktop_height) = layout.desktop_size();
    let frame = Arc::new(SharedFrame::new(desktop_width, desktop_height));
    let shutdown = Arc::new(AtomicBool::new(false));
    let (input_tx, input_rx) = mpsc::channel::<InputMessage>();

    let views = parents
        .into_iter()
        .enumerate()
        .map(|(index, parent)| {
            ScreenView::new(
                args,
                layout.clone(),
                frame.clone(),
                input_tx.clone(),
                parent,
                index,
                sidecar,
            )
        })
        .collect();
    let mut app = events::App::new(&event_loop, views, local_clipboard, sidecar)?;

    let handle = {
        let thread_args = SessionThreadArgs {
            proxy: proxy.clone(),
            frame: Arc::clone(&frame),
            input_rx,
            command_rx: if sidecar {
                Some(crate::sidecar::commands()?)
            } else {
                None
            },
            shutdown: Arc::clone(&shutdown),
            options,
            clipboard_factory,
            clipboard_rx,
            playback,
            audio_stats,
        };
        std::thread::Builder::new()
            .name("rdp-session".to_owned())
            .spawn(move || {
                let mut thread_args = thread_args;
                let result = session_thread_main(&mut thread_args);
                let reason = result.as_ref().err().map(|error| format!("{error:#}"));
                let network = result
                    .as_ref()
                    .err()
                    .and_then(connection::NetworkFailure::from_error);
                let _ = thread_args
                    .proxy
                    .send_event(UserEvent::SessionEnded { reason, network });
                result
            })
            .context("启动 RDP 会话线程失败")?
    };

    let loop_result = event_loop.run_app(&mut app).context("运行窗口事件循环失败");

    // 无论事件循环如何结束，都通知会话线程收尾并等待它退出。
    shutdown.store(true, Ordering::SeqCst);
    let session_result = match handle.join() {
        Ok(result) => result,
        Err(_) => Err(anyhow::anyhow!("RDP 会话线程异常退出 (panic)")),
    };

    loop_result?;
    if sidecar {
        if app.closed_by_user {
            return Ok(());
        }
        anyhow::ensure!(app.logged_on, "侧车未完成登录");
    }
    session_result
}

/// 会话线程运行所需的全部输入与句柄。
struct SessionThreadArgs {
    proxy: EventLoopProxy<UserEvent>,
    frame: Arc<SharedFrame>,
    input_rx: Receiver<InputMessage>,
    command_rx: Option<Receiver<crate::sidecar::Command>>,
    shutdown: Arc<AtomicBool>,
    options: ConnectionOptions,
    clipboard_factory: Option<Box<dyn CliprdrBackendFactory + Send>>,
    clipboard_rx: Option<Receiver<ClipboardMessage>>,
    playback: Option<AudioPlayback>,
    audio_stats: Option<Arc<AudioStats>>,
}

/// 会话线程主体：建立连接，然后循环处理输入、剪贴板与服务端数据，直到需要退出。
fn session_thread_main(args: &mut SessionThreadArgs) -> anyhow::Result<()> {
    let options = args.options.clone();
    let attachments = ChannelAttachments {
        clipboard_factory: args.clipboard_factory.take(),
        playback: args.playback.clone(),
    };
    let (result, framed) = connection::connect(&options, |connector| {
        channels::attach(connector, &options, attachments)
    })?;
    info!(
        width = result.desktop_size.width,
        height = result.desktop_size.height,
        protocol = ?result.selected_protocol,
        "连接成功"
    );

    if options.screens.len() > 1 {
        anyhow::ensure!(
            (result.desktop_size.width, result.desktop_size.height)
                == (args.frame.width(), args.frame.height()),
            "服务端协商的桌面尺寸不匹配多屏布局"
        );
    }
    let mut health = args
        .command_rx
        .as_ref()
        .map(|_| crate::health::Stream::new());
    let mut session = Session::new(result, framed);
    session
        .set_read_timeout(Some(SESSION_POLL_INTERVAL))
        .context("设置会话读取等待时间失败")?;
    let mut last_clipboard_tick = Instant::now();
    #[cfg(windows)]
    let mut last_offer = Instant::now();

    loop {
        if args.shutdown.load(Ordering::SeqCst) {
            info!("收到关闭信号，结束会话");
            session.send_graceful_shutdown();
            break;
        }

        if let Some(commands) = &args.command_rx {
            if let Some(result) = session.take_layout_result() {
                let result = result
                    .and_then(|screens| {
                        anyhow::ensure!(
                            screens.len() <= crate::sidecar::MAX_PANELS,
                            "远端屏幕超出工作区上限"
                        );
                        ScreenLayout::from_specs(&screens)
                    })
                    .map_err(|e| e.to_string());
                let _ = args.proxy.send_event(UserEvent::LayoutResult(result));
            }
            if let Ok(command) = commands.try_recv() {
                match command {
                    crate::sidecar::Command::Cancel(id) => {
                        #[cfg(windows)]
                        session.cancel_transfer(id);
                        #[cfg(not(windows))]
                        let _ = id;
                    }
                    crate::sidecar::Command::Layout(screens) => {
                        match session.request_layout(&screens) {
                            Ok(()) => {
                                let _ = args.proxy.send_event(UserEvent::LayoutChanging);
                            }
                            Err(e) if connection::NetworkFailure::from_error(&e).is_some() => {
                                return Err(e);
                            }
                            Err(e) => {
                                let _ = crate::sidecar::rejected(&e.to_string());
                            }
                        }
                    }
                }
            }
        }

        // 本地剪贴板事件（来自主线程的 WinClipboard 后端）。
        if let Some(rx) = &args.clipboard_rx {
            #[cfg(windows)]
            if last_offer.elapsed() >= Duration::from_millis(35) {
                last_offer = Instant::now();
                session.refresh_workspace_clipboard();
            }
            while let Ok(message) = rx.try_recv() {
                session.process_clipboard_message(message)?;
            }
            if last_clipboard_tick.elapsed() >= CLIPBOARD_TICK_INTERVAL {
                last_clipboard_tick = Instant::now();
                session.drive_clipboard_timeouts()?;
            }
        }

        let events = session.drain_input(&args.input_rx, Some(&args.frame))?;
        if let Some(reason) = dispatch_events(events, &args.proxy) {
            anyhow::bail!("{reason}");
        }

        let Some(outputs) = session.read_frame()? else {
            if let Some(h) = &mut health {
                h.sample(false, false);
            }
            continue;
        };
        let events = session.handle_outputs(outputs, Some(&args.frame))?;
        if let Some(h) = &mut health {
            h.sample(
                true,
                events
                    .iter()
                    .any(|e| matches!(e, SessionEvent::FrameUpdated { .. })),
            );
        }
        if let Some(reason) = dispatch_events(events, &args.proxy) {
            anyhow::bail!("{reason}");
        }
    }

    if let Some(stats) = &args.audio_stats {
        info!(
            packets = stats.wave_packets(),
            bytes = stats.wave_bytes(),
            "音频播放统计"
        );
    }
    Ok(())
}

/// 把会话事件转发给界面线程；若出现会话终止则返回终止原因。
fn dispatch_events(events: Vec<SessionEvent>, proxy: &EventLoopProxy<UserEvent>) -> Option<String> {
    let mut terminated = None;
    for event in events {
        match event {
            SessionEvent::FrameUpdated { notify } => {
                if notify {
                    let _ = proxy.send_event(UserEvent::FrameReady);
                }
            }
            SessionEvent::LogonComplete { session_id } => {
                info!(?session_id, "远程登录完成");
                let _ = proxy.send_event(UserEvent::LogonComplete);
            }
            SessionEvent::Terminated { reason } => {
                terminated = Some(format!("会话被服务端终止: {reason}"));
            }
            SessionEvent::PointerDefault => {
                let _ = proxy.send_event(UserEvent::PointerDefault);
            }
            SessionEvent::PointerHidden => {
                let _ = proxy.send_event(UserEvent::PointerHidden);
            }
            SessionEvent::PointerBitmap(pointer) => {
                let _ = proxy.send_event(UserEvent::PointerBitmap(pointer));
            }
        }
    }
    terminated
}

/// 标签切换快捷键对应的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabAction {
    Select(usize),
    Prev,
    Next,
}

/// 把 Ctrl+Alt 组合下的按键映射为标签切换动作。
fn tab_shortcut(key_code: KeyCode) -> Option<TabAction> {
    match key_code {
        KeyCode::Digit1 => Some(TabAction::Select(0)),
        KeyCode::Digit2 => Some(TabAction::Select(1)),
        KeyCode::Digit3 => Some(TabAction::Select(2)),
        KeyCode::Digit4 => Some(TabAction::Select(3)),
        KeyCode::Digit5 => Some(TabAction::Select(4)),
        KeyCode::Digit6 => Some(TabAction::Select(5)),
        KeyCode::Digit7 => Some(TabAction::Select(6)),
        KeyCode::Digit8 => Some(TabAction::Select(7)),
        KeyCode::Digit9 => Some(TabAction::Select(8)),
        KeyCode::ArrowLeft | KeyCode::PageUp => Some(TabAction::Prev),
        KeyCode::ArrowRight | KeyCode::PageDown => Some(TabAction::Next),
        _ => None,
    }
}

/// 一个渲染子窗口。面板绑定的屏幕序号在其整个生命周期保持不变。
/// 独立 CLI 模式仍在单个窗口用内置标签栏选择屏幕。
struct ScreenView {
    /// 基础标题（`QuickRDP - host:port`），不带屏幕/登录状态后缀。
    title: String,
    layout: Arc<ScreenLayout>,
    active_screen: usize,
    frame: Arc<SharedFrame>,
    input_tx: Sender<InputMessage>,
    window: Option<(Arc<Window>, Surface)>,
    font: Option<TextRenderer>,
    tab_bar: Option<TabBar>,
    cursor_pos: (f64, f64),
    ctrl_down: bool,
    alt_down: bool,
    suppressed_keys: HashSet<KeyCode>,
    logged_on: bool,
    sidecar: bool,
    stats: bool,
    stats_frames: u64,
    presentation: Option<crate::health::Presentation>,
    stats_since: Instant,
    fullscreen: bool,
    parent: Option<NonZeroIsize>,
    /// 低级键盘钩子（仅 Windows；Drop 时卸载）。
    #[cfg(windows)]
    hotkey_hook: Option<HotkeyHook>,
    #[cfg(windows)]
    workspace_keys: shortcuts::Keyboard,
}

impl ScreenView {
    fn active(&self) -> bool {
        self.active_screen < self.layout.len()
    }

    fn new(
        args: &Args,
        layout: Arc<ScreenLayout>,
        frame: Arc<SharedFrame>,
        input_tx: Sender<InputMessage>,
        parent: Option<NonZeroIsize>,
        active_screen: usize,
        sidecar: bool,
    ) -> Self {
        Self {
            title: format!("QuickRDP - {}:{}", args.host, args.port),
            layout,
            active_screen,
            frame,
            input_tx,
            window: None,
            font: None,
            tab_bar: None,
            cursor_pos: (0.0, 0.0),
            ctrl_down: false,
            alt_down: false,
            suppressed_keys: HashSet::new(),
            logged_on: false,
            sidecar,
            stats: args.stats || parent.is_some(),
            stats_frames: 0,
            presentation: sidecar.then(crate::health::Presentation::new),
            stats_since: Instant::now(),
            fullscreen: args.fullscreen && parent.is_none(),
            parent,
            #[cfg(windows)]
            hotkey_hook: None,
            #[cfg(windows)]
            workspace_keys: shortcuts::Keyboard::default(),
        }
    }

    fn send(&self, message: InputMessage) {
        if self.input_tx.send(message).is_err() {
            trace!("会话线程已结束，丢弃输入消息");
        }
    }

    fn request_redraw(&self) {
        if let Some((window, _)) = &self.window {
            window.request_redraw();
        }
    }

    /// 根据当前激活的虚拟屏与登录状态刷新窗口标题。
    fn update_title(&self) {
        if !self.active() {
            return;
        }
        let Some((window, _)) = &self.window else {
            return;
        };
        let suffix = if self.logged_on {
            "（已登录）"
        } else {
            ""
        };
        let title = if self.layout.len() > 1 {
            let screen = self.layout.screens()[self.active_screen];
            format!(
                "{} [屏幕 {}/{}: {}]{}",
                self.title,
                self.active_screen + 1,
                self.layout.len(),
                screen.label(),
                suffix
            )
        } else {
            format!("{}{}", self.title, suffix)
        };
        window.set_title(&title);
    }

    /// 切换到第 `index` 个虚拟屏（更新标签栏、窗口尺寸、标题并重绘）。
    fn set_active_screen(&mut self, index: usize) {
        if index >= self.layout.len() || index == self.active_screen {
            return;
        }
        self.active_screen = index;
        if let Some(tab_bar) = &mut self.tab_bar {
            tab_bar.set_active(index);
        }
        let label = self.layout.screens()[index].label();
        // 最大化时不能改窗口尺寸：winit 的 request_inner_size 会在目标尺寸不同时取消最大化。
        if !self.fullscreen
            && self.parent.is_none()
            && let Some((window, _)) = &self.window
            && !window.is_maximized()
        {
            let bounds = self.layout.bounds(index);
            let bar_h = self.tab_bar.as_ref().map_or(0, TabBar::height);
            let target = fitted_window_inner_size(
                bounds.width,
                bounds.height,
                window.current_monitor().map(|monitor| monitor.size()),
                bar_h,
            );
            let _ = window.request_inner_size(target);
        }
        self.update_title();
        info!(
            screen = index + 1,
            total = self.layout.len(),
            %label,
            "切换虚拟屏"
        );
        self.request_redraw();
    }

    fn apply_tab_shortcut(&mut self, action: TabAction) {
        let count = self.layout.len();
        if count == 0 {
            return;
        }
        let target = match action {
            TabAction::Select(index) => Some(index).filter(|&index| index < count),
            TabAction::Prev => Some((self.active_screen + count - 1) % count),
            TabAction::Next => Some((self.active_screen + 1) % count),
        };
        if let Some(index) = target {
            self.set_active_screen(index);
        }
    }

    fn is_over_tab_bar(&self) -> bool {
        if self.fullscreen {
            return false;
        }
        self.tab_bar
            .as_ref()
            .is_some_and(|bar| bar.contains_y(self.cursor_pos.1))
    }

    fn tab_at_cursor(&self) -> Option<usize> {
        if self.fullscreen {
            return None;
        }
        let bar = self.tab_bar.as_ref()?;
        bar.tab_at(self.cursor_pos.0, self.cursor_pos.1)
    }

    /// 切换无边框全屏；全屏下隐藏标签栏，多屏仍可用快捷键切换。
    fn toggle_fullscreen(&mut self) {
        #[cfg(windows)]
        if let Some(parent) = self.parent {
            embedded::toggle(parent);
            return;
        }
        let fullscreen = !self.fullscreen;
        self.fullscreen = fullscreen;
        #[cfg(windows)]
        if let Some(hook) = &self.hotkey_hook {
            hook.set_fullscreen(fullscreen);
        }
        if let Some((window, _)) = &self.window {
            if fullscreen {
                window.set_fullscreen(Some(Fullscreen::Borderless(None)));
            } else {
                window.set_fullscreen(None);
            }
        }
        info!(fullscreen, "切换全屏");
        self.request_redraw();
    }

    /// 把共享帧中当前虚拟屏的区域绘制到窗口内容区，再绘制顶部标签栏并呈现。
    fn draw(&mut self) {
        let Some((window, surface)) = self.window.as_mut() else {
            return;
        };

        if self.parent.is_some() && window.is_visible() == Some(false) {
            return;
        }
        let size = window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return; // 窗口最小化时没有可绘制区域。
        };

        if let Err(error) = surface.resize(width, height) {
            if let Some(h) = &mut self.presentation {
                h.failure();
            }
            warn!(%error, "调整渲染表面尺寸失败");
            return;
        }

        let mut buffer = match surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(error) => {
                if let Some(h) = &mut self.presentation {
                    h.failure();
                }
                warn!(%error, "获取渲染缓冲失败");
                return;
            }
        };

        let bar_height = if self.fullscreen {
            0
        } else {
            self.tab_bar
                .as_ref()
                .map_or(0, TabBar::height)
                .min(size.height.saturating_sub(1))
        };
        let bounds = self.layout.bounds(self.active_screen);
        let source = SourceRegion {
            x: bounds.x,
            y: bounds.y,
            width: u32::from(bounds.width),
            height: u32::from(bounds.height),
        };
        self.frame
            .render_region_fitted(&mut buffer, size.width, size.height, bar_height, source);
        if !self.fullscreen
            && let Some(tab_bar) = &self.tab_bar
        {
            tab_bar.draw(
                self.font.get_or_insert_with(TextRenderer::new),
                &mut buffer,
                size.width,
                size.height,
            );
        }

        if let Err(error) = buffer.present() {
            if let Some(h) = &mut self.presentation {
                h.failure();
            }
            warn!(%error, "呈现画面失败");
            return;
        }

        // 绘制期间若又有新画面到达，再请求一次重绘以尽快呈现。
        if self.frame.is_dirty() {
            window.request_redraw();
        }
        if let Some(h) = &mut self.presentation {
            h.success(self.active_screen + 1);
        }
        if self.stats {
            self.stats_frames += 1;
            if self.parent.is_none() && self.stats_since.elapsed() >= STATS_INTERVAL {
                self.report_stats();
            }
        }
    }

    fn report_stats(&mut self) {
        if self.active()
            && let Some(h) = &mut self.presentation
        {
            let visible = self
                .window
                .as_ref()
                .is_some_and(|(w, _)| w.is_visible() != Some(false));
            h.report(self.active_screen + 1, visible);
        }
        let elapsed = self.stats_since.elapsed().as_secs_f64();
        if self.sidecar
            && self.active()
            && std::env::var_os("QUICKDESK_DISPLAY_DIAGNOSTICS").is_some()
        {
            eprintln!(
                "QDLAYOUT present screen={} frames={} elapsed_ms={:.0}",
                self.active_screen + 1,
                self.stats_frames,
                elapsed * 1000.
            );
        }
        info!(
            frames = self.stats_frames,
            elapsed,
            fps = self.stats_frames as f64 / elapsed,
            "界面绘制帧率"
        );
        self.stats_frames = 0;
        self.stats_since = Instant::now();
    }

    fn handle_keyboard(&mut self, event: &KeyEvent) {
        let PhysicalKey::Code(key_code) = event.physical_key else {
            for operation in input::keyboard_operations(event) {
                self.send(InputMessage::Operation(operation));
            }
            return;
        };

        #[cfg(windows)]
        if matches!(key_code, KeyCode::SuperLeft | KeyCode::SuperRight) {
            // Windows still receives uncaptured system keys. Never duplicate them over RDP.
            return;
        }
        #[cfg(windows)]
        if event.state == ElementState::Pressed && crate::hotkeys::local_win_down() {
            self.suppressed_keys.insert(key_code);
            return;
        }
        #[cfg(windows)]
        if event.state == ElementState::Released && self.suppressed_keys.remove(&key_code) {
            return;
        }
        #[cfg(windows)]
        if self.workspace_key(event, key_code) {
            return;
        }

        // 跟踪本地修饰键状态（仅用于标签切换快捷键）。
        match key_code {
            KeyCode::ControlLeft | KeyCode::ControlRight => {
                self.ctrl_down = event.state == ElementState::Pressed;
            }
            KeyCode::AltLeft | KeyCode::AltRight => {
                self.alt_down = event.state == ElementState::Pressed;
            }
            _ => {}
        }
        #[cfg(windows)]
        if key_code == KeyCode::Tab && self.alt_down && event.state == ElementState::Pressed {
            self.suppressed_keys.insert(key_code);
            return;
        }

        // 本机全屏切换：F11 由本机处理，不发送给远端。
        if key_code == KeyCode::F11 {
            match event.state {
                ElementState::Pressed => {
                    if self.suppressed_keys.insert(key_code) {
                        self.toggle_fullscreen();
                    }
                }
                ElementState::Released => {
                    self.suppressed_keys.remove(&key_code);
                }
            }
            return;
        }

        // 多虚拟屏快捷键：Ctrl+Alt+1..9 直达对应屏，Ctrl+Alt+←/→ 或 PageUp/PageDown 前后切换。
        if self.tab_bar.is_some()
            && self.ctrl_down
            && self.alt_down
            && let Some(action) = tab_shortcut(key_code)
        {
            match event.state {
                ElementState::Pressed => {
                    self.suppressed_keys.insert(key_code);
                    self.apply_tab_shortcut(action);
                }
                ElementState::Released => {
                    self.suppressed_keys.remove(&key_code);
                }
            }
            return;
        }

        // Ctrl+Alt+End 映射为远端 Ctrl+Alt+Delete（Ctrl/Alt 已作为普通按键转发）。
        if input::is_ctrl_alt_del_shortcut(self.ctrl_down, self.alt_down, key_code) {
            match event.state {
                ElementState::Pressed => {
                    if self.suppressed_keys.insert(key_code) {
                        for operation in input::remote_ctrl_alt_del_operations() {
                            self.send(InputMessage::Operation(operation));
                        }
                    }
                }
                ElementState::Released => {
                    self.suppressed_keys.remove(&key_code);
                }
            }
            return;
        }

        // 被拦截快捷键的抬起事件同样不发给远端。
        if event.state == ElementState::Released && self.suppressed_keys.remove(&key_code) {
            return;
        }

        for operation in input::keyboard_operations(event) {
            self.send(InputMessage::Operation(operation));
        }
    }

    fn send_cursor_position(&self) -> bool {
        let Some((window, _)) = &self.window else {
            return false;
        };
        let size = window.inner_size();
        let bar_height = if self.fullscreen {
            0
        } else {
            self.tab_bar.as_ref().map_or(0, TabBar::height)
        };
        let Some(position) = screen_position(
            self.cursor_pos,
            size,
            bar_height,
            self.layout.bounds(self.active_screen),
        ) else {
            return false;
        };
        self.send(InputMessage::Operation(Operation::MouseMove(position)));
        true
    }
}

fn screen_position(
    cursor: (f64, f64),
    size: PhysicalSize<u32>,
    bar_height: u32,
    bounds: crate::screens::ScreenBounds,
) -> Option<ironrdp::input::MousePosition> {
    let viewport = Viewport::fit(
        size.width,
        size.height.checked_sub(bar_height)?,
        u32::from(bounds.width),
        u32::from(bounds.height),
    )?;
    input::to_remote_position_with_viewport(
        cursor.0,
        cursor.1 - f64::from(bar_height),
        viewport,
        (bounds.x, bounds.y),
        bounds.width,
        bounds.height,
    )
}

mod events;
mod view;

#[cfg(test)]
mod tests;
