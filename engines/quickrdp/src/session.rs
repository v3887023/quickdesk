//! 会话层：封装 IronRDP 的 `ActiveStage`、解码图像与输入状态，
//! 负责读帧/处理服务端 PDU、编码发送客户端输入、以及维护共享帧缓冲。

use core::time::Duration;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use anyhow::Context as _;
use ironrdp::cliprdr::backend::ClipboardMessage;
use ironrdp::connector::ConnectionResult;
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::graphics::pointer::DecodedPointer;
use ironrdp::pdu::geometry::InclusiveRectangle;
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use tracing::{debug, trace};

mod display;
mod keepalive;
mod reactivate;

use crate::clipboard;
use crate::connection::{NetworkFailure, RdpFramed};
use crate::framebuffer::SharedFrame;
use crate::input::{InputMessage, InputState};

/// 会话过程中产生的、调用方需要关心的事件。
#[derive(Debug)]
pub enum SessionEvent {
    /// 服务端发来了画面更新；`notify` 表示画面刚由干净变为脏，需要通知界面重绘。
    FrameUpdated { notify: bool },
    /// 服务端确认远程登录已完成。
    LogonComplete { session_id: Option<u32> },
    /// 会话被服务端终止。
    Terminated { reason: String },
    /// 服务端要求客户端显示默认的系统光标（箭头）。
    PointerDefault,
    /// 服务端要求隐藏光标。
    PointerHidden,
    /// 服务端下发了新的光标位图（RGBA，预乘 alpha）。
    PointerBitmap(Arc<DecodedPointer>),
}

/// 一个已建立（完成连接序列）的 RDP 会话。
pub struct Session {
    framed: RdpFramed,
    stage: ActiveStage,
    image: DecodedImage,
    input: InputState,
    display: display::DisplayControl,
    activation: reactivate::Activation,
    keepalive: keepalive::Keepalive,
    suppress_output_support: bool,
    #[cfg(target_os = "android")]
    output_suppressed: bool,
}

impl Session {
    /// 用连接阶段的结果构建会话状态机。
    pub fn new(result: ConnectionResult, framed: RdpFramed) -> Self {
        #[cfg(target_os = "android")]
        let pixel_format = PixelFormat::RgbX32;
        #[cfg(not(target_os = "android"))]
        let pixel_format = PixelFormat::BgrX32;

        let image = DecodedImage::new(
            pixel_format,
            result.desktop_size.width,
            result.desktop_size.height,
        );
        let stage = ActiveStageBuilder {
            static_channels: result.static_channels,
            user_channel_id: result.user_channel_id,
            io_channel_id: result.io_channel_id,
            message_channel_id: result.message_channel_id,
            share_id: result.share_id,
            compression_type: result.compression_type,
            enable_server_pointer: result.enable_server_pointer,
            pointer_software_rendering: result.pointer_software_rendering,
        }
        .build();

        Self {
            framed,
            stage,
            image,
            input: InputState::new(),
            display: display::DisplayControl::default(),
            activation: reactivate::Activation::new(result.activation_factory),
            keepalive: keepalive::Keepalive::new(result.refresh_rect_support),
            suppress_output_support: result.suppress_output_support,
            #[cfg(target_os = "android")]
            output_suppressed: false,
        }
    }

    /// 远程桌面尺寸（宽, 高）。
    pub fn desktop_size(&self) -> (u16, u16) {
        (self.image.width(), self.image.height())
    }

    /// 当前已解码的完整画面。
    pub fn image(&self) -> &DecodedImage {
        &self.image
    }

    /// 当前 EGFX 图形管线协商到的能力集（未启用 EGFX 或尚未协商时为 `None`）。
    pub fn egfx_capabilities(&self) -> Option<String> {
        self.stage
            .get_dvc::<ironrdp_egfx::client::GraphicsPipelineClient>()
            .and_then(|channel| channel.processor().negotiated_capabilities().cloned())
            .map(|capabilities| format!("{capabilities:?}"))
    }

    /// CLIPRDR 剪贴板通道是否已完成初始化（可以收发剪贴板数据）。
    pub fn clipboard_ready(&mut self) -> bool {
        self.stage
            .get_svc_processor::<ironrdp::cliprdr::CliprdrClient>()
            .is_some_and(|cliprdr| cliprdr.is_ready())
    }

    /// 设置会话线程等待下一批数据的时间，Windows 在 TCP 读取前等待可读。
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.framed.get_inner().0.set_read_timeout(timeout)
    }

    /// 绑定用于打断会话读等待的 `eventfd`（仅 Android）。
    #[cfg(target_os = "android")]
    pub fn set_wake_fd(&self, fd: i32) {
        self.framed.get_inner().0.set_wake_fd(fd);
    }

    /// 切换是否以 0ms 非阻塞模式轮询底层 TCP（用于突发性排空已到达 PDU）。
    #[cfg(target_os = "android")]
    pub fn set_nonblocking_poll(&self, nonblocking: bool) {
        self.framed.get_inner().0.set_nonblocking_poll(nonblocking);
    }

    /// 返回本次底层 TCP 连接累计接收与发送字节数（仅 Android）。
    #[cfg(target_os = "android")]
    pub fn traffic_bytes(&self) -> (u64, u64) {
        self.framed.get_inner().0.traffic_bytes()
    }

    /// 服务端是否支持 `TS_SUPPRESS_OUTPUT_PDU`（仅 Android）。
    #[cfg(target_os = "android")]
    pub fn supports_suppress_output(&self) -> bool {
        self.suppress_output_support
    }

    /// 通知服务端暂停或恢复桌面画面推送（用于 Android 退后台低流量保活与回前台秒恢复）。
    #[cfg(target_os = "android")]
    pub fn set_output_suppressed(&mut self, suppressed: bool) -> anyhow::Result<bool> {
        if !self.suppress_output_support || self.activation.pending() {
            return Ok(false);
        }
        let resume = if suppressed {
            None
        } else {
            let (w, h) = self.desktop_size();
            if w == 0 || h == 0 {
                return Ok(false);
            }
            Some((w, h))
        };
        let frame = self
            .stage
            .encode_suppress_output(resume)
            .map_err(|e| anyhow::anyhow!("编码 SuppressOutput 失败: {e}"))?;
        self.framed
            .write_all(&frame)
            .inspect_err(|e| crate::health::fault("write", Some(e)))
            .map_err(NetworkFailure::session)
            .context("发送 SuppressOutput 失败")?;
        self.output_suppressed = suppressed;
        Ok(true)
    }

    /// EGFX 异步硬解队列中是否还有尚未吐出的解码帧（仅 Android）。
    #[cfg(target_os = "android")]
    pub fn has_pending_decodes(&self) -> bool {
        self.stage
            .get_dvc::<ironrdp_egfx::client::GraphicsPipelineClient>()
            .is_some_and(|c| c.processor().has_pending_decodes())
    }

    /// 轮询 EGFX 异步硬解结果并应用到会话画面（仅 Android）。
    #[cfg(target_os = "android")]
    pub fn poll_graphics_pipeline(&mut self, now_ms: u64) -> anyhow::Result<Vec<ActiveStageOutput>> {
        self.stage
            .poll_graphics_pipeline(&mut self.image, ironrdp::core::MonotonicInstant::from_millis(now_ms))
            .map_err(|e| anyhow::anyhow!("轮询 EGFX 解码失败: {e}"))
    }

    /// 远端显示控制通道是否就绪且当前没有未完成的布局/重激活请求（仅 Android 动态分辨率用）。
    #[cfg(target_os = "android")]
    pub fn can_request_layout(&self) -> bool {
        self.stage.display_control_capabilities().is_some()
            && !self.display.is_pending()
            && !self.activation.pending()
    }

    /// 读取并处理一帧服务端数据；读取超时返回 `Ok(None)`。
    pub fn read_frame(&mut self) -> anyhow::Result<Option<Vec<ActiveStageOutput>>> {
        if self.activation.pending() {
            self.advance_activation()?;
            return Ok(None);
        }
        match self.framed.read_pdu() {
            Ok((action, payload)) => {
                self.keepalive.received();
                let received_at = self.framed.last_read_at();
                trace!(?action, len = payload.len(), "收到服务端帧");
                let outputs = self
                    .stage
                    .process(&mut self.image, action, &payload, received_at)
                    .inspect_err(|_| crate::health::fault("decode", None))
                    .map_err(|e| anyhow::anyhow!("处理服务端 PDU 失败: {e}"))?;
                Ok(Some(outputs))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                #[cfg(target_os = "android")]
                let suppress_idle = self.output_suppressed;
                #[cfg(not(target_os = "android"))]
                let suppress_idle = false;
                if !suppress_idle {
                    self.refresh_if_idle()?;
                }
                Ok(None)
            }
            Err(e) => {
                crate::health::fault("read", Some(&e));
                Err(NetworkFailure::session(e).context("读取服务端数据失败"))
            }
        }
    }

    /// 应用一批客户端输入并编码发送，返回需要处理的输出（例如软件光标移动）。
    pub fn apply_input(
        &mut self,
        messages: impl IntoIterator<Item = InputMessage>,
    ) -> anyhow::Result<Vec<ActiveStageOutput>> {
        let events = self.input.apply(messages);
        if events.is_empty() {
            return Ok(Vec::new());
        }
        trace!(events = events.len(), "发送客户端输入事件");
        let outputs = self
            .stage
            .process_fastpath_input(&mut self.image, &events)
            .map_err(|e| anyhow::anyhow!("编码输入事件失败: {e}"))?;
        Ok(outputs)
    }

    /// 取出并处理所有待发送的客户端输入。
    pub fn drain_input(
        &mut self,
        receiver: &Receiver<InputMessage>,
        frame: Option<&SharedFrame>,
    ) -> anyhow::Result<Vec<SessionEvent>> {
        if self.activation.pending() {
            return Ok(Vec::new());
        }
        let mut messages = Vec::new();
        while let Ok(message) = receiver.try_recv() {
            messages.push(message);
        }
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let outputs = self.apply_input(messages)?;
        self.handle_outputs(outputs, frame)
    }

    /// 处理 `read_frame` / `apply_input` 产生的输出：
    /// 写回响应帧、把画面改动同步到共享帧缓冲、汇总为 [`SessionEvent`]。
    pub fn handle_outputs(
        &mut self,
        outputs: Vec<ActiveStageOutput>,
        frame: Option<&SharedFrame>,
    ) -> anyhow::Result<Vec<SessionEvent>> {
        let mut events = Vec::new();
        let mut updated_rects: Vec<InclusiveRectangle> = Vec::new();
        let mut session_id: Option<u32> = None;

        // 服务器显式终止优先于同一批输出中的响应写失败，避免注销后再次拨号。
        let termination = outputs.iter().find_map(|output| {
            use ironrdp::session::GracefulDisconnectReason as Reason;
            let ActiveStageOutput::Terminate(reason) = output else {
                return None;
            };
            Some(match reason {
                Reason::UserInitiated => 1,
                Reason::ServerInitiated => 2,
                Reason::Other(_) => 3,
            })
        });
        let mut server_info = None;
        if let Some(origin) = termination {
            server_info = self.stage.take_server_error_info();
            #[cfg(not(target_os = "android"))]
            if crate::sidecar::enabled() {
                let code = server_info.map_or(-1, |info| i64::from(info.as_u32()));
                eprintln!("QDLAYOUT v1 terminate {origin} {code}");
            }
            #[cfg(target_os = "android")]
            let _ = origin;
        }
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(bytes) => {
                    if let Err(e) = self.framed.write_all(&bytes) {
                        crate::health::fault("write", Some(&e));
                        let error = if termination.is_some() {
                            e.into()
                        } else {
                            NetworkFailure::session(e)
                        };
                        return Err(error.context("发送响应帧失败"));
                    }
                }
                ActiveStageOutput::GraphicsUpdate(rect) => updated_rects.push(rect),
                ActiveStageOutput::SessionId(id) => session_id = Some(id),
                ActiveStageOutput::SaveSessionInfo { logon_complete } => {
                    if logon_complete {
                        events.push(SessionEvent::LogonComplete { session_id });
                    }
                }
                ActiveStageOutput::DeactivateAll => {
                    self.activation.start();
                }
                ActiveStageOutput::MonitorLayout(monitors) => {
                    self.display.monitors(&monitors, self.desktop_size());
                }
                ActiveStageOutput::PointerDefault => events.push(SessionEvent::PointerDefault),
                ActiveStageOutput::PointerHidden => events.push(SessionEvent::PointerHidden),
                ActiveStageOutput::PointerBitmap(pointer) => {
                    events.push(SessionEvent::PointerBitmap(pointer))
                }
                // 光标位置由本地鼠标驱动，服务端上报的位置无需处理。
                ActiveStageOutput::PointerPosition { x, y } => {
                    trace!(x, y, "忽略服务端光标位置更新");
                }
                ActiveStageOutput::Terminate(reason) => {
                    let reason = match server_info.take() {
                        Some(info) => format!("{reason:?}（服务端错误信息: {info:?}）"),
                        None => format!("{reason:?}"),
                    };
                    events.push(SessionEvent::Terminated { reason });
                }
                other => trace!(?other, "忽略的会话输出"),
            }
        }

        // 即使本次没有用户请求也要消费重置事件，防止把初始画面误认为下一次请求的确认。
        if let Some(size) = self.stage.take_graphics_output_reset() {
            self.display.reset(size);
        }
        // 优先使用状态机给出的精确损坏区域；没有时退回 GraphicsUpdate 报告的矩形。
        let damage = self.stage.take_damage_regions();
        let regions = if damage.is_empty() {
            updated_rects
        } else {
            damage
        };
        if !regions.is_empty() {
            // 没有共享帧缓冲时（例如无窗口截图模式）只需汇报"画面有更新"。
            let notify = match frame {
                Some(frame) => frame.update(&self.image, &regions),
                None => true,
            };
            events.push(SessionEvent::FrameUpdated { notify });
        }

        Ok(events)
    }

    /// 处理一个来自本地剪贴板后端的事件（编码为 CLIPRDR PDU 并发送）。
    pub fn process_clipboard_message(&mut self, event: ClipboardMessage) -> anyhow::Result<()> {
        if let Some(frame) = clipboard::encode_message(&mut self.stage, event)? {
            self.framed
                .write_all(&frame)
                .inspect_err(|e| crate::health::fault("write", Some(e)))
                .map_err(NetworkFailure::session)
                .context("发送剪贴板消息失败")?;
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(crate) fn cancel_transfer(&mut self, id: u64) {
        clipboard::cancel(&mut self.stage, id);
    }

    #[cfg(windows)]
    pub(crate) fn refresh_workspace_clipboard(&mut self) {
        clipboard::refresh(&mut self.stage);
    }

    /// 推进剪贴板超时清理（如文件流超时），需要周期性调用。
    pub fn drive_clipboard_timeouts(&mut self) -> anyhow::Result<()> {
        if let Some(frame) = clipboard::drive_timeouts(&mut self.stage)? {
            self.framed
                .write_all(&frame)
                .inspect_err(|e| crate::health::fault("write", Some(e)))
                .map_err(NetworkFailure::session)
                .context("发送剪贴板超时消息失败")?;
        }
        Ok(())
    }

    /// 尽力发送一个优雅关闭请求（不等待服务端确认）。
    pub fn send_graceful_shutdown(&mut self) {
        match self.stage.graceful_shutdown() {
            Ok(outputs) => {
                for output in outputs {
                    if let ActiveStageOutput::ResponseFrame(bytes) = output
                        && let Err(error) = self.framed.write_all(&bytes)
                    {
                        debug!(%error, "发送关闭请求失败");
                    }
                }
            }
            Err(error) => debug!(%error, "编码关闭请求失败"),
        }
    }
}
