//! Android 双向纯文本剪贴板桥接（`CF_UNICODETEXT`），仅在用户主动触发时读写系统剪贴板。

use std::sync::{Arc, Mutex, mpsc::Sender};

use ironrdp::cliprdr::{
    backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
        FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
    },
};
use ironrdp::core::AsAny;

use crate::connection::WakeFd;

const MAX_TEXT_BYTES: usize = 1024 * 1024;
const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;

#[derive(Default)]
struct State {
    local_text: Option<String>,
    remote_text: Option<String>,
}

#[derive(Clone)]
pub(crate) struct AndroidClipboard {
    state: Arc<Mutex<State>>,
    tx: Sender<ClipboardMessage>,
    wake: Arc<WakeFd>,
}

impl AndroidClipboard {
    pub(super) fn new(tx: Sender<ClipboardMessage>, wake: Arc<WakeFd>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            tx,
            wake,
        }
    }

    pub(super) fn factory(&self) -> Box<dyn CliprdrBackendFactory + Send> {
        Box::new(self.clone())
    }

    pub(super) fn push_local_text(&self, text: String) -> bool {
        if text.is_empty() || text.contains('\0') || text.len() > MAX_TEXT_BYTES {
            return false;
        }
        {
            let mut state = self.state.lock().expect("Android clipboard lock");
            state.local_text = Some(text);
        }
        self.send(ClipboardMessage::SendInitiateCopy(vec![
            ClipboardFormat::new(TEXT),
        ]));
        true
    }

    pub(super) fn latest_remote_text(&self) -> Option<String> {
        self.state
            .lock()
            .expect("Android clipboard lock")
            .remote_text
            .clone()
    }

    pub(super) fn take_local_text(&self) -> Option<String> {
        self.state
            .lock()
            .expect("Android clipboard lock")
            .local_text
            .take()
    }

    pub(super) fn set_remote_text(&self, text: String) {
        if !text.is_empty() && text.len() <= MAX_TEXT_BYTES && !text.contains('\0') {
            self.state
                .lock()
                .expect("Android clipboard lock")
                .remote_text = Some(text);
        }
    }

    fn send(&self, message: ClipboardMessage) {
        let _ = self.tx.send(message);
        self.wake.signal();
    }
}

impl CliprdrBackendFactory for AndroidClipboard {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Backend {
            shared: self.clone(),
            requested: false,
            offer: false,
        })
    }
}

struct Backend {
    shared: AndroidClipboard,
    requested: bool,
    offer: bool,
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidTextClipboard").finish_non_exhaustive()
    }
}

impl AsAny for Backend {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl Backend {
    fn request_latest(&mut self) {
        if !self.requested && self.offer {
            self.offer = false;
            self.requested = true;
            self.shared.send(ClipboardMessage::SendInitiatePaste(TEXT));
        }
    }
}

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        Some(2 * MAX_TEXT_BYTES + 1024)
    }

    fn temporary_directory(&self) -> &str {
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        let has_text = self
            .shared
            .state
            .lock()
            .expect("Android clipboard lock")
            .local_text
            .is_some();
        let formats = if has_text {
            vec![ClipboardFormat::new(TEXT)]
        } else {
            Vec::new()
        };
        self.shared
            .send(ClipboardMessage::SendInitiateCopy(formats));
    }

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        self.offer = formats.iter().any(|format| format.id() == TEXT);
        self.requested = false;
        self.request_latest();
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let response = if request.format == TEXT {
            self.shared
                .state
                .lock()
                .expect("Android clipboard lock")
                .local_text
                .as_deref()
                .map(FormatDataResponse::new_unicode_string)
        } else {
            None
        };
        self.shared.send(ClipboardMessage::SendFormatData(
            response.unwrap_or_else(FormatDataResponse::new_error),
        ));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if self.requested
            && !response.is_error()
            && let Ok(text) = response.to_unicode_string()
            && text.len() <= MAX_TEXT_BYTES
            && !text.contains('\0')
        {
            self.shared
                .state
                .lock()
                .expect("Android clipboard lock")
                .remote_text = Some(text);
        }
        self.requested = false;
        self.request_latest();
    }

    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        self.shared
            .send(ClipboardMessage::SendFileContentsResponse(
                FileContentsResponse::new_error(request.stream_id),
            ));
    }

    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
