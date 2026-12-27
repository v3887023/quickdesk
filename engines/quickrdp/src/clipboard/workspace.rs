//! 每个 QuickRDP 进程独占一条 CLIPRDR 通道。只有前台、可见且可输入的面板能发布新内容。
//! 已经复制到本机的延迟呈现数据允许在切回本地应用后粘贴。
pub(super) mod transfers;
use super::bitmap;
use super::download::Download;
use super::upload::Upload;
use ironrdp::cliprdr::{
    CliprdrClient,
    backend::{
        ClipboardMessage as Msg, ClipboardMessageProxy, CliprdrBackend, CliprdrBackendFactory,
    },
    pdu::{
        ClipboardFormat, ClipboardFormatId as Id, ClipboardFormatName,
        ClipboardGeneralCapabilityFlags as Caps, FileContentsRequest, FileContentsResponse,
        FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId, OwnedFormatDataResponse,
    },
};
use ironrdp::session::ActiveStage;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
    mpsc::Sender,
};
use std::{collections::VecDeque, num::NonZeroIsize};
use std::{sync::Mutex, time::Instant};
use windows::{
    Win32::{
        Foundation::HWND,
        System::DataExchange::{
            GetClipboardOwner, GetClipboardSequenceNumber, RemoveClipboardFormatListener,
        },
        UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
    },
    core::w,
};

fn sequence() -> u32 {
    // SAFETY: 仅读取当前窗口站的剪贴板序号，不访问内容。
    unsafe { GetClipboardSequenceNumber() }
}

// OLE 文件剪贴板的所有者可能是同一进程内的另一个隐藏窗口，按所属进程判断。
fn monitor(pid: u32) -> Option<HWND> {
    let mut after = None;
    // SAFETY: 只查询 IronRDP 创建的顶层窗口，不跨进程发送消息。
    unsafe {
        while let Ok(h) = FindWindowExW(None, after, w!("IronRDPClipboardMonitor"), None) {
            let mut owner = 0;
            GetWindowThreadProcessId(h, Some(&mut owner));
            if owner == pid {
                return Some(h);
            }
            after = Some(h);
        }
    }
    None
}

fn from_remote() -> bool {
    // SAFETY: 不打开剪贴板；只检查所有者是否为另一个 RDP 剪贴板后端。
    unsafe {
        let Ok(h) = GetClipboardOwner() else {
            return false;
        };
        let mut owner = 0;
        GetWindowThreadProcessId(h, Some(&mut owner));
        owner != 0 && monitor(owner).is_some()
    }
}

pub(super) fn manual_updates() -> anyhow::Result<()> {
    // 让原生后端继续负责 OLE 和延迟呈现，避免后台进程在每次系统复制时枚举文件。
    let hwnd = monitor(std::process::id()).ok_or_else(|| anyhow::anyhow!("剪贴板窗口不可用"))?;
    // SAFETY: 仅取消本进程刚创建的监听器。后续由当前会话在前台请求格式列表。
    unsafe { RemoveClipboardFormatListener(hwnd) }?;
    Ok(())
}

fn basic(id: Id) -> bool {
    matches!(id, Id::CF_UNICODETEXT | Id::CF_DIB | Id::CF_DIBV5)
}

fn portable(format: &ClipboardFormat) -> bool {
    basic(format.id())
        || format.name().is_some_and(|n| {
            n == &ClipboardFormatName::FILE_LIST || n == &ClipboardFormatName::PREFERRED_DROP_EFFECT
        })
}

#[derive(Debug, Clone)]
pub(super) struct Scope {
    tx: Sender<Msg>,
    panels: Arc<[NonZeroIsize]>,
    offered: Arc<AtomicU32>,
    queued: Arc<Mutex<VecDeque<u32>>>,
    bitmap: Arc<AtomicU32>,
    download: Arc<Mutex<Download>>,
    upload: Arc<Mutex<Upload>>,
}

impl Scope {
    pub fn new(tx: Sender<Msg>, panels: Vec<NonZeroIsize>) -> Self {
        Self {
            tx,
            panels: panels.into(),
            offered: Arc::default(),
            queued: Arc::default(),
            bitmap: Arc::default(),
            download: Arc::default(),
            upload: Arc::default(),
        }
    }

    fn active(&self) -> bool {
        #[cfg(test)]
        if let Some(active) = transfer_test::FOCUS.get() {
            return active;
        }
        // SAFETY: 面板已经由宿主和渲染进程校验。每次都重新查询父窗口，支持拖出与合并。
        unsafe {
            let front = GetForegroundWindow();
            if front.is_invalid() || IsIconic(front).as_bool() {
                return false;
            }
            self.panels.iter().any(|p| {
                let h = HWND(p.get() as _);
                IsWindowVisible(h).as_bool()
                    && IsWindowEnabled(h).as_bool()
                    && GetAncestor(h, GA_ROOT) == front
            })
        }
    }

    fn upload(&self) -> std::sync::MutexGuard<'_, Upload> {
        self.upload.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn can_send(&self) -> bool {
        let advertised = self.offered.load(Ordering::Acquire);
        advertised != 0 && advertised == sequence() && self.active() && !from_remote()
    }

    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
    }

    pub fn wrap(
        &self,
        native: Box<dyn CliprdrBackendFactory + Send>,
    ) -> Box<dyn CliprdrBackendFactory + Send> {
        Box::new(Factory {
            scope: self.clone(),
            native,
        })
    }
}

impl ClipboardMessageProxy for Scope {
    fn send_clipboard_message(&self, m: Msg) {
        if let Msg::SendFileContentsRequest(request) = &m {
            self.download
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .request(request.stream_id, Instant::now());
        }
        // 文件列表由原生线程异步生成。在入队时绑定序号，避免登录前的旧列表被当成新复制。
        if matches!(m, Msg::SendInitiateCopy(_) | Msg::SendInitiateFileCopy(_)) {
            let seq = if self.can_send() { sequence() } else { 0 };
            self.queued
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_back(seq);
        }
        // 原生后端运行在 GUI 线程。排队期间用户可能已经切到另一个设备。
        let m = match m {
            Msg::SendInitiateCopy(mut formats) => {
                formats.retain(|f| basic(f.id()));
                if formats.iter().any(|f| f.id() == Id::CF_DIB)
                    && self.can_send()
                    && bitmap::original()
                {
                    formats.retain(|f| f.id() == Id::CF_DIB);
                    self.bitmap
                        .store(self.offered.load(Ordering::Acquire), Ordering::Release);
                } else {
                    self.bitmap.store(0, Ordering::Release);
                }
                Msg::SendInitiateCopy(formats)
            }
            Msg::SendFormatData(_) if !self.can_send() => {
                Msg::SendFormatData(OwnedFormatDataResponse::new_error())
            }
            Msg::SendFormatData(data) if self.bitmap.load(Ordering::Acquire) == sequence() => {
                let dib = bitmap::read_dib();
                if !self.can_send() {
                    return self.send(Msg::SendFormatData(OwnedFormatDataResponse::new_error()));
                }
                Msg::SendFormatData(dib.map(OwnedFormatDataResponse::new_data).unwrap_or(data))
            }
            Msg::SendFileContentsResponse(r)
                if !self
                    .upload()
                    .reply(r.stream_id(), !r.is_error(), Instant::now()) =>
            {
                Msg::SendFileContentsResponse(FileContentsResponse::new_error(r.stream_id()))
            }
            msg => msg,
        };
        self.send(m);
    }
}

struct Factory {
    scope: Scope,
    native: Box<dyn CliprdrBackendFactory + Send>,
}

impl CliprdrBackendFactory for Factory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        self.scope.upload().replace(0);
        self.scope.offered.store(0, Ordering::Release);
        Box::new(Backend {
            scope: self.scope.clone(),
            native: self.native.build_cliprdr_backend(),
            last: sequence(),
            requested: None,
            awaiting: None,
            transfers: Default::default(),
        })
    }
}

#[derive(Debug)]
struct Backend {
    scope: Scope,
    native: Box<dyn CliprdrBackend>,
    last: u32,
    requested: Option<Instant>,
    awaiting: Option<u32>,
    transfers: transfers::Transfers,
}

impl ironrdp::core::AsAny for Backend {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }
}

impl Backend {
    fn transferring(&self) -> bool {
        let now = Instant::now();
        self.scope.upload().busy(now)
            || self
                .scope
                .download
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .busy(now)
    }

    // 原生 LocalFiles 按 FIFO 匹配文件列表与确认。被前台检查拦下的列表也需出队，
    // 否则下次粘贴可能读到上一次复制的文件。每次只允许一个列表等待确认。
    fn announce(&mut self, files: bool) -> bool {
        let queued = self
            .scope
            .queued
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front();
        if self.requested.take().is_none() {
            // 原生 Ready 可能自动列出登录前已有的文件，不能触发再次读取。
            self.native.on_format_list_response(false);
            return false;
        }
        if queued != Some(self.last) || self.transferring() || !self.scope.can_send() {
            self.native.on_format_list_response(false);
            self.last = 0;
            return false;
        }
        self.scope.upload().replace(0);
        self.awaiting = Some(if files { self.last } else { 0 });
        true
    }

    fn refresh(&mut self) {
        let seq = sequence();
        if seq == 0 || self.awaiting.is_some() || !self.scope.active() || self.transferring() {
            return;
        }
        // 原生后端打开剪贴板失败最多重试约 5.5 秒。
        if self
            .requested
            .is_some_and(|since| since.elapsed().as_secs() < 7)
            || seq == self.last
        {
            return;
        }
        self.last = seq;
        if from_remote() {
            return;
        }
        self.scope.offered.store(seq, Ordering::Release);
        self.requested = Some(Instant::now());
        self.native.on_request_format_list();
    }
}

pub(crate) fn refresh(stage: &mut ActiveStage) {
    let Some(client) = stage.get_svc_processor_mut::<CliprdrClient>() else {
        return;
    };
    if !client.is_ready() {
        return;
    }
    let Some(backend) = client.downcast_backend_mut::<Backend>() else {
        return;
    };
    backend.refresh();
    backend.publish();
}

impl CliprdrBackend for Backend {
    fn temporary_directory(&self) -> &str {
        self.native.temporary_directory()
    }
    fn client_capabilities(&self) -> Caps {
        self.native.client_capabilities()
    }
    fn on_ready(&mut self) {
        self.native.on_ready();
    }
    fn on_request_format_list(&mut self) {
        // 握手必须应答，但不把连接前的密码或文件作为首次复制发送。
        self.scope.send(Msg::SendInitiateCopy(Vec::new()));
    }
    fn on_process_negotiated_capabilities(&mut self, caps: Caps) {
        self.native.on_process_negotiated_capabilities(caps);
    }
    fn on_format_list_response(&mut self, ok: bool) {
        // 握手时主动发送的空列表没有原生文件源，不能消费原生队列。
        if let Some(seq) = self.awaiting.take() {
            self.scope.upload().replace(if ok { seq } else { 0 });
            self.native.on_format_list_response(ok);
        }
    }
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if !self.scope.active() {
            return;
        }
        let safe: Vec<_> = formats.iter().filter(|f| portable(f)).cloned().collect();
        if !safe.is_empty() {
            self.scope.offered.store(0, Ordering::Release);
            self.last = sequence();
            self.native.on_remote_copy(&safe);
        }
    }
    fn on_remote_empty_copy(&mut self) {}
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let bitmap = self.scope.bitmap.load(Ordering::Acquire) == sequence();
        if basic(request.format)
            && (!bitmap || request.format == Id::CF_DIB)
            && self.scope.can_send()
        {
            self.native.on_format_data_request(request);
        } else {
            self.scope
                .send(Msg::SendFormatData(OwnedFormatDataResponse::new_error()));
        }
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        self.native.on_format_data_response(response);
    }
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let foreground = self
            .scope
            .can_send()
            .then(|| self.scope.offered.load(Ordering::Acquire));
        let allowed = self
            .scope
            .upload()
            .request(&request, foreground, Instant::now());
        if allowed && self.transfers.up.request(&request, Instant::now()) {
            self.native.on_file_contents_request(request);
        } else {
            self.scope.send(Msg::SendFileContentsResponse(
                FileContentsResponse::new_error(request.stream_id),
            ));
        }
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        self.scope
            .download
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reply(response.stream_id(), Instant::now());
        self.transfers.down.response(&response, Instant::now());
        self.native.on_file_contents_response(response);
    }
    fn on_lock(&mut self, id: LockDataId) {
        self.scope.upload().lock(id.0);
        self.native.on_lock(id);
    }
    fn on_unlock(&mut self, id: LockDataId) {
        self.scope.upload().unlock(id.0);
        self.native.on_unlock(id);
    }
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], id: Option<u32>) {
        self.transfers.down.offer(files);
        self.native.on_remote_file_list(files, id);
    }
    fn on_outgoing_locks_cleared(&mut self, ids: &[LockDataId]) {
        self.native.on_outgoing_locks_cleared(ids);
    }
    fn on_outgoing_locks_expired(&mut self, ids: &[LockDataId]) {
        self.native.on_outgoing_locks_expired(ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_text_bitmaps_and_virtual_file_formats() {
        assert!(basic(Id::CF_UNICODETEXT) && basic(Id::CF_DIB) && basic(Id::CF_DIBV5));
        assert!(!basic(Id::CF_HDROP));
        let custom = ClipboardFormat::new(Id::new(0xc000));
        assert!(!portable(
            &custom.clone().with_name(ClipboardFormatName::HTML)
        ));
        assert!(portable(&custom.with_name(ClipboardFormatName::FILE_LIST)));
    }
    #[test]
    fn inactive_panels_refuse_payloads() {
        let (tx, rx) = std::sync::mpsc::channel();
        let scope = Scope::new(tx, vec![]);
        assert!(!scope.can_send());
        scope.send_clipboard_message(Msg::SendFileContentsResponse(
            FileContentsResponse::new_data_response(7, vec![1]),
        ));
        assert!(matches!(rx.try_recv(),Ok(Msg::SendFileContentsResponse(r)) if r.is_error()));
        scope.send_clipboard_message(Msg::SendFormatData(
            OwnedFormatDataResponse::new_unicode_string("sample"),
        ));
        assert!(matches!(rx.try_recv(),Ok(Msg::SendFormatData(r)) if r.is_error()));
    }
}

#[cfg(test)]
mod isolation;
#[cfg(test)]
mod transfer_test;
