//! 文件读取的授权属于本次已确认的文件列表。开始传输后不再依赖系统剪贴板。
//! 仅保留请求标识和时间，实际文件由 IronRDP 的 LocalFiles 按已确认的列表读取。
use ironrdp::cliprdr::pdu::{FileContentsFlags, FileContentsRequest};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_secs(2);
const STALE: Duration = Duration::from_secs(90);
const MAX_REQUESTS: usize = 128;

#[derive(Debug, Default)]
pub(super) struct Upload {
    sequence: u32,
    locks: HashSet<u32>,
    waiting: HashMap<u32, (Option<u32>, Instant)>,
    // Some(None) 表示未使用 clipDataId 的对端。只查询大小不能开启后台读取。
    started: Option<Option<u32>>,
    last_reply: Option<Instant>,
}

impl Upload {
    pub fn replace(&mut self, sequence: u32) {
        *self = Self {
            sequence,
            ..Self::default()
        };
    }

    pub fn lock(&mut self, id: u32) {
        self.unlock(id);
        if self.sequence != 0 {
            self.locks.insert(id);
        }
    }

    pub fn unlock(&mut self, id: u32) {
        self.locks.remove(&id);
        self.waiting.retain(|_, (lock, _)| *lock != Some(id));
        if self.started == Some(Some(id)) {
            self.started = None;
            self.last_reply = None;
        }
    }

    pub fn busy(&mut self, now: Instant) -> bool {
        self.waiting
            .retain(|_, (_, since)| now.saturating_duration_since(*since) < STALE);
        let recent = self
            .last_reply
            .is_some_and(|t| now.saturating_duration_since(t) < QUIET);
        if !recent
            && !self
                .waiting
                .values()
                .any(|(lock, _)| Some(*lock) == self.started)
        {
            self.started = None;
        }
        recent || !self.waiting.is_empty()
    }

    pub fn request(
        &mut self,
        r: &FileContentsRequest,
        foreground: Option<u32>,
        now: Instant,
    ) -> bool {
        self.busy(now);
        if self.sequence == 0
            || r.data_id.is_some_and(|id| !self.locks.contains(&id))
            || self.waiting.len() >= MAX_REQUESTS
            || self.waiting.contains_key(&r.stream_id)
        {
            return false;
        }
        if foreground != Some(self.sequence) && self.started != Some(r.data_id) {
            return false;
        }
        if r.flags == FileContentsFlags::RANGE
            && r.requested_size > 0
            && self.started != Some(r.data_id)
        {
            self.started = Some(r.data_id);
            self.last_reply = None;
        }
        self.waiting.insert(r.stream_id, (r.data_id, now));
        true
    }

    pub fn reply(&mut self, stream: u32, ok: bool, now: Instant) -> bool {
        let Some((lock, since)) = self.waiting.remove(&stream) else {
            return false;
        };
        if now.saturating_duration_since(since) >= STALE {
            return false;
        }
        if Some(lock) == self.started {
            if ok {
                self.last_reply = Some(now);
            } else {
                self.started = None;
                self.last_reply = None;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: Option<u32>) -> FileContentsRequest {
        FileContentsRequest {
            stream_id: 10,
            index: 0,
            flags: FileContentsFlags::RANGE,
            position: 0,
            requested_size: 65536,
            data_id: id,
        }
    }

    #[test]
    fn only_continue_started_batch_until_idle() {
        let mut u = Upload::default();
        let t = Instant::now();
        let mut r = chunk(None);
        u.replace(23);
        assert!(!u.request(&r, None, t));
        assert!(!u.request(&r, Some(24), t));
        r.flags = FileContentsFlags::SIZE;
        assert!(u.request(&r, Some(23), t));
        assert!(u.reply(10, true, t));
        r.flags = FileContentsFlags::RANGE;
        assert!(!u.request(&r, None, t));
        assert!(u.request(&r, Some(23), t));
        assert!(!u.request(&r, None, t));
        assert!(u.reply(10, true, t));
        r.index = 1;
        assert!(u.request(&r, None, t + Duration::from_secs(1)));
        assert!(u.busy(t + QUIET));
        assert!(u.reply(10, true, t + QUIET));
        assert!(!u.request(&r, None, t + QUIET * 2));
    }

    #[test]
    fn changing_lock_or_generation_never_reuses_access() {
        let mut u = Upload::default();
        let t = Instant::now();
        u.replace(23);
        let r = chunk(Some(42));
        assert!(!u.request(&r, Some(23), t));
        u.lock(42);
        u.lock(43);
        assert!(u.request(&r, Some(23), t));
        assert!(u.reply(10, true, t));
        assert!(!u.request(&chunk(Some(43)), None, t));
        assert!(!u.request(&chunk(None), None, t));
        assert!(u.request(&r, None, t));
        u.unlock(42);
        assert!(!u.reply(10, true, t));
        assert!(!u.request(&r, None, t));
        u.lock(42);
        assert!(u.request(&r, Some(23), t));
        u.replace(24);
        assert!(!u.reply(10, true, t));
        assert!(!u.request(&r, Some(24), t));
    }

    #[test]
    fn abandoned_and_failed_reads_do_not_authorize_more() {
        let mut u = Upload::default();
        let t = Instant::now();
        let r = chunk(None);
        u.replace(23);
        assert!(u.request(&r, Some(23), t));
        assert!(u.reply(10, false, t));
        assert!(!u.request(&r, None, t));
        assert!(u.request(&r, Some(23), t));
        assert!(!u.busy(t + STALE));
        assert!(!u.reply(10, true, t + STALE));
        assert!(!u.request(&r, None, t + STALE));
    }
}
