//! 进度变化只推送到正在显示该会话的窗口，不重新布局、激活或显示任何窗口。
use super::{Frame, Lab, Session};
use crate::workspace::transfer::Progress;
use serde_json::json;
use std::time::Instant;

pub(super) fn publish(frames: &[Frame], session: &Session) {
    for frame in frames {
        let index = frame.tabs.active;
        if frame.loaded && session.screens.contains(&index) {
            let detail = json!({ "index": index, "transfers": session.transfers.visible() });
            let _ = frame.web.eval(format!(
                "window.dispatchEvent(new CustomEvent('quickdesk-transfers',{{detail:{detail}}}))"
            ));
        }
    }
}

pub(super) fn publish_stats(frames: &[Frame], session: &Session) {
    let Some(stats) = &session.stats else { return };
    for frame in frames {
        let index = frame.tabs.active;
        if frame.loaded && session.screens.contains(&index) {
            let detail = json!({ "index": index, "stats": stats });
            let _ = frame.web.eval(format!(
                "window.dispatchEvent(new CustomEvent('quickdesk-stats',{{detail:{detail}}}))"
            ));
        }
    }
}

impl Lab {
    pub(super) fn transfer_progress(&mut self, key: &str, progress: Progress) {
        if let Some(session) = self.sessions.get_mut(key) {
            if session.engine != 0
                && session.retry.is_none()
                && session.transfers.apply(progress, Instant::now())
            {
                publish(&self.frames, session);
            }
        }
    }

    pub(super) fn expire_transfers(&mut self) {
        let now = Instant::now();
        for session in self.sessions.values_mut() {
            if session.transfers.expire(now) {
                publish(&self.frames, session);
            }
        }
    }
}
