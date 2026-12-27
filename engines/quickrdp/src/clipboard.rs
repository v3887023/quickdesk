//! 剪贴板重定向（MS-RDPECLIP）：本地剪贴板监听（Windows 上为 `WinClipboard`）、
//! `CLIPRDR` 静态通道处理，以及本地后端事件到 CLIPRDR 消息的转换。

use std::sync::mpsc::Sender;

use ironrdp::cliprdr::CliprdrClient;
#[cfg(windows)]
use ironrdp::cliprdr::backend::ClipboardMessageProxy;
use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackendFactory};
use ironrdp::session::ActiveStage;
use tracing::{debug, warn};

#[cfg(windows)]
mod bitmap;
#[cfg(windows)]
mod download;
#[cfg(windows)]
mod progress;
#[cfg(windows)]
mod upload;
#[cfg(windows)]
mod workspace;
#[cfg(windows)]
pub(crate) use workspace::{refresh, transfers::cancel};

/// Windows 主线程初始化 OLE（单线程套间），以便支持从远程复制文件到资源管理器粘贴。
///
/// 若线程已经以其它套间模型初始化过 COM，会返回错误；此时文本剪贴板仍可工作，仅文件粘贴不可用。
#[cfg(windows)]
pub fn init_ole_for_main_thread() {
    // SAFETY: 在当前（GUI）线程调用 OleInitialize；成功后由进程退出自动清理。
    // 若线程已以其它套间模型初始化过 COM 会返回错误（忽略即可，文本剪贴板仍可用）。
    let _ = unsafe { windows::Win32::System::Ole::OleInitialize(None) };
}

/// 本地剪贴板监听器：必须在拥有消息循环的 GUI 线程（winit 主线程）创建，并存活到程序结束。
pub struct LocalClipboard {
    #[cfg(windows)]
    inner: ironrdp_cliprdr_native::WinClipboard,
    #[cfg(windows)]
    workspace: Option<workspace::Scope>,
}

impl LocalClipboard {
    /// 创建系统剪贴板监听器；本地剪贴板变化与远程数据请求都会通过 `tx` 发到会话线程。
    pub fn new(tx: Sender<ClipboardMessage>) -> anyhow::Result<Self> {
        #[cfg(windows)]
        {
            let inner =
                ironrdp_cliprdr_native::WinClipboard::with_file_transfer(ChannelProxy { tx }, true)
                    .map_err(|error| anyhow::anyhow!("初始化系统剪贴板监听失败: {error:?}"))?;
            Ok(Self {
                inner,
                workspace: None,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = tx;
            anyhow::bail!("当前平台暂不支持系统剪贴板同步")
        }
    }

    #[cfg(windows)]
    pub(crate) fn workspace(
        tx: Sender<ClipboardMessage>,
        panels: Vec<std::num::NonZeroIsize>,
    ) -> anyhow::Result<Self> {
        let scope = workspace::Scope::new(tx, panels);
        let inner = ironrdp_cliprdr_native::WinClipboard::with_file_transfer(scope.clone(), true)
            .map_err(|error| anyhow::anyhow!("初始化窗口剪贴板失败: {error:?}"))?;
        workspace::manual_updates()?;
        Ok(Self {
            inner,
            workspace: Some(scope),
        })
    }

    /// 创建 CLIPRDR 后端工厂（可在会话线程上为每次连接构建新的后端）。
    pub fn backend_factory(&self) -> Box<dyn CliprdrBackendFactory + Send> {
        #[cfg(windows)]
        {
            let factory = self.inner.backend_factory();
            if let Some(scope) = &self.workspace {
                return scope.wrap(factory);
            }
            factory
        }
        #[cfg(not(windows))]
        {
            unreachable!("LocalClipboard 在非 Windows 平台无法创建")
        }
    }
}

/// 把本地剪贴板后端的消息转发到会话线程的代理。
#[cfg(windows)]
#[derive(Debug, Clone)]
struct ChannelProxy {
    tx: Sender<ClipboardMessage>,
}

#[cfg(windows)]
impl ClipboardMessageProxy for ChannelProxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        if let Err(error) = self.tx.send(message) {
            debug!(%error, "会话线程已结束，丢弃剪贴板消息");
        }
    }
}

/// 构建 `CLIPRDR` 静态通道处理器。
pub fn build_client(factory: &(dyn CliprdrBackendFactory + Send)) -> CliprdrClient {
    ironrdp::cliprdr::Cliprdr::new(factory.build_cliprdr_backend())
}

/// 把一次本地剪贴板事件转换为要发送给服务端的帧；没有需要发送的内容时返回 `Ok(None)`。
pub fn encode_message(
    stage: &mut ActiveStage,
    event: ClipboardMessage,
) -> anyhow::Result<Option<Vec<u8>>> {
    let Some(cliprdr) = stage.get_svc_processor_mut::<CliprdrClient>() else {
        warn!("收到剪贴板事件，但会话没有 CLIPRDR 通道");
        return Ok(None);
    };

    // 这些消息要求 CLIPRDR 已完成初始化，否则直接丢弃（与参考客户端行为一致）。
    let needs_ready = matches!(
        event,
        ClipboardMessage::SendInitiateFileCopy(_)
            | ClipboardMessage::SendFormatData(_)
            | ClipboardMessage::SendInitiatePaste(_)
            | ClipboardMessage::SendFileContentsResponse(_)
    );
    if needs_ready && !cliprdr.is_ready() {
        debug!("忽略 CLIPRDR 通道就绪前的剪贴板事件");
        return Ok(None);
    }

    #[cfg(windows)]
    let event = {
        let mut event = event;
        if !workspace::transfers::outbound(cliprdr, &mut event) {
            return Ok(None);
        }
        event
    };

    let messages = match event {
        ClipboardMessage::SendInitiateCopy(formats) => cliprdr.initiate_copy(&formats),
        ClipboardMessage::SendInitiateFileCopy(files) => cliprdr.initiate_file_copy(files),
        ClipboardMessage::SendFormatData(response) => cliprdr.submit_format_data(response),
        ClipboardMessage::SendInitiatePaste(format) => cliprdr.initiate_paste(format),
        ClipboardMessage::SendFileContentsRequest(request) => {
            cliprdr.request_file_contents(request)
        }
        ClipboardMessage::SendFileContentsResponse(response) => {
            cliprdr.submit_file_contents(response)
        }
        ClipboardMessage::Error(error) => {
            warn!(%error, "剪贴板后端错误");
            return Ok(None);
        }
    };
    let messages = messages.map_err(|error| anyhow::anyhow!("处理剪贴板事件失败: {error}"))?;
    encode_svc_messages(stage, messages.into())
}

/// 推进 CLIPRDR 的超时清理（如文件流传输超时），需要周期性调用。
pub fn drive_timeouts(stage: &mut ActiveStage) -> anyhow::Result<Option<Vec<u8>>> {
    let Some(cliprdr) = stage.get_svc_processor_mut::<CliprdrClient>() else {
        return Ok(None);
    };
    let messages = cliprdr
        .drive_timeouts()
        .map_err(|error| anyhow::anyhow!("剪贴板超时检查失败: {error}"))?;
    encode_svc_messages(stage, messages.into())
}

/// 把 CLIPRDR 服务消息编码成网络帧；没有消息时返回 `Ok(None)`。
fn encode_svc_messages(
    stage: &ActiveStage,
    messages: Vec<ironrdp::svc::SvcMessage>,
) -> anyhow::Result<Option<Vec<u8>>> {
    if messages.is_empty() {
        return Ok(None);
    }
    let frame = stage
        .process_svc_processor_messages::<CliprdrClient>(messages.into())
        .map_err(|error| anyhow::anyhow!("编码剪贴板消息失败: {error}"))?;
    Ok((!frame.is_empty()).then_some(frame))
}
