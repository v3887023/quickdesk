//! Windows rdpclip 在下载期间收到新的本地 FormatList 可能停止响应。
//! 本地用户仍可自由复制；按未完成请求及分块间隙推迟发布，空闲后只取最新的系统剪贴板。
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_secs(2);
// 与原生 IStream 等待上限一致，孤立的请求不能永久阻止后续复制。
const STALE: Duration = Duration::from_secs(90);

#[derive(Default, Debug)]
pub(super) struct Download {
    waiting: HashMap<u32, Instant>,
    last_reply: Option<Instant>,
}
impl Download {
    pub fn request(&mut self, id: u32, now: Instant) {
        self.waiting.insert(id, now);
    }
    pub fn reply(&mut self, id: u32, now: Instant) {
        if self.waiting.remove(&id).is_some() {
            self.last_reply = Some(now);
        }
    }
    pub fn discard(&mut self, id: u32) {
        self.waiting.remove(&id);
        self.last_reply = None;
    }
    pub fn busy(&mut self, now: Instant) -> bool {
        self.waiting
            .retain(|_, since| now.saturating_duration_since(*since) < STALE);
        !self.waiting.is_empty()
            || self
                .last_reply
                .is_some_and(|last| now.saturating_duration_since(last) < QUIET)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlap_and_out_of_order_responses() {
        let mut d = Download::default();
        let t = Instant::now();
        assert!(!d.busy(t));
        d.request(12, t);
        d.request(13, t);
        d.reply(13, t);
        assert!(d.busy(t + QUIET));
        d.reply(12, t + QUIET);
        assert!(d.busy(t + QUIET + Duration::from_millis(300)));
        d.request(14, t + QUIET + Duration::from_secs(1));
        assert!(d.busy(t + QUIET * 2));
        d.reply(14, t + QUIET * 2);
        assert!(!d.busy(t + QUIET * 3));
    }
    #[test]
    fn missing_or_duplicate_replies_cannot_block_the_clipboard_forever() {
        let mut d = Download::default();
        let t = Instant::now();
        d.request(1, t);
        assert!(d.busy(t + Duration::from_secs(60)));
        assert!(!d.busy(t + STALE));
        d.reply(1, t + STALE);
        assert!(!d.busy(t + STALE));
    }
}
