//! 仅在会话线程跟踪经 CLIPRDR 传输的字节。取消用标准文件读取失败应答，
//! 保留通道、桌面和其他方向的传输。已经复制进系统缓存的数据无法撤回。
use super::*;
use crate::clipboard::progress::Progress;

#[derive(Debug, Default)]
pub(super) struct Transfers {
    pub up: Progress,
    pub down: Progress,
}

impl Backend {
    fn outbound(&mut self, message: &mut Msg) -> bool {
        let now = Instant::now();
        match message {
            Msg::SendInitiateFileCopy(files) => {
                if !self.announce(true) {
                    return false;
                }
                self.transfers.up.offer(files);
            }
            Msg::SendInitiateCopy(_) => {
                if !self.announce(false) {
                    return false;
                }
                self.transfers.up.offer(&[]);
            }
            Msg::SendFileContentsRequest(r) => {
                if !self.transfers.down.request(r, now) {
                    // 本机流已经等待响应，即使请求尚未上网，也需要结束该次读取。
                    self.reject_download(r.stream_id);
                    return false;
                }
            }
            Msg::SendFileContentsResponse(r) => {
                if self.transfers.up.blocked() {
                    *r = FileContentsResponse::new_error(r.stream_id());
                } else {
                    self.transfers.up.response(r, now);
                }
            }
            _ => {}
        }
        true
    }

    fn reject_download(&mut self, stream: u32) {
        self.scope
            .download
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discard(stream);
        self.native
            .on_file_contents_response(FileContentsResponse::new_error(stream));
    }

    pub(super) fn cancel(&mut self, id: u64) {
        if self.transfers.up.cancel(id).is_some() {
            self.scope.upload().replace(0);
        } else if let Some(streams) = self.transfers.down.cancel(id) {
            // 唤醒已经在 OLE IStream 内等待的所有分块。迟到的响应由后端丢弃。
            for stream in streams {
                self.reject_download(stream);
            }
        }
    }

    pub(super) fn publish(&mut self) {
        if !crate::sidecar::announced() {
            return;
        }
        let now = Instant::now();
        for message in [
            self.transfers.up.poll(now, "up"),
            self.transfers.down.poll(now, "down"),
        ]
        .into_iter()
        .flatten()
        {
            crate::sidecar::transfer(&message);
        }
    }
}

pub(in crate::clipboard) fn outbound(client: &mut CliprdrClient, msg: &mut Msg) -> bool {
    !client.is_ready()
        || client
            .downcast_backend_mut::<Backend>()
            .is_none_or(|b| b.outbound(msg))
}

pub(crate) fn cancel(stage: &mut ActiveStage, id: u64) {
    if let Some(client) = stage.get_svc_processor_mut::<CliprdrClient>()
        && let Some(backend) = client.downcast_backend_mut::<Backend>()
    {
        backend.cancel(id);
    }
}
