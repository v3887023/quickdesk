//! 每个会话按上传和下载各维护一个批次。只记文件大小和成功应答的区间，
//! 不保留路径、文件名或内容。重复读取、回退和并发预读不会重复计数。
use ironrdp::cliprdr::pdu::{
    ClipboardFileAttributes, FileContentsFlags, FileContentsRequest, FileContentsResponse,
    FileDescriptor,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
const UPDATE: Duration = Duration::from_millis(150);
const IDLE: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Default)]
struct Coverage {
    ranges: BTreeMap<u64, u64>,
}

impl Coverage {
    fn add(&mut self, mut start: u64, mut end: u64) -> u64 {
        if start >= end {
            return 0;
        }
        if let Some((&left, &right)) = self.ranges.range(..=start).next_back()
            && right >= start
        {
            if right >= end {
                return 0;
            }
            start = left;
        }
        let mut merged = 0;
        while let Some((&left, &right)) = self.ranges.range(start..).next() {
            if left > end {
                break;
            }
            self.ranges.remove(&left);
            end = end.max(right);
            merged += right - left;
        }
        // 离散随机读取过多时只统计已跟踪的区间，避免辅助进度占用无限内存。
        if self.ranges.len() >= 1024 {
            return 0;
        }
        self.ranges.insert(start, end);
        end - start - merged
    }
}

#[derive(Debug)]
struct Read {
    file: usize,
    offset: Option<u64>,
}

#[derive(Debug, Default)]
struct Batch {
    id: u64,
    done: u64,
    covered: HashMap<usize, Coverage>,
    changed: bool,
    sent: Option<Instant>,
    activity: Option<Instant>,
}

#[derive(Debug, Default)]
pub(super) struct Progress {
    sizes: Vec<Option<u64>>,
    total: Option<u64>,
    files: usize,
    pending: HashMap<u32, Read>,
    batch: Batch,
    cancelled: bool,
    terminal: Option<(u64, String)>,
}

impl Progress {
    pub fn offer(&mut self, files: &[FileDescriptor]) {
        self.end("stopped");
        self.cancelled = false;
        self.pending.clear();
        self.sizes.clear();
        self.files = 0;
        for f in files {
            if f.attributes
                .is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY))
            {
                self.sizes.push(Some(0));
            } else {
                self.sizes.push(f.file_size);
                self.files += 1;
            }
        }
        self.total = self.sum();
    }

    fn sum(&self) -> Option<u64> {
        self.sizes
            .iter()
            .try_fold(0u64, |sum, size| sum.checked_add((*size)?))
    }

    pub fn request(&mut self, r: &FileContentsRequest, now: Instant) -> bool {
        if self.cancelled {
            return false;
        }
        let Ok(file) = usize::try_from(r.index) else {
            return true;
        };
        if file >= self.sizes.len() || self.files == 0 {
            return true;
        }
        let range = r.flags == FileContentsFlags::RANGE && r.requested_size != 0;
        if range && self.sizes[file].is_some_and(|size| r.position >= size) {
            return true;
        }
        if range && self.batch.id == 0 {
            self.batch.id = NEXT.fetch_add(1, Ordering::Relaxed);
            self.batch.changed = true;
        }
        self.batch.activity = Some(now);
        self.pending.insert(
            r.stream_id,
            Read {
                file,
                offset: range.then_some(r.position),
            },
        );
        true
    }

    pub fn response(&mut self, r: &FileContentsResponse<'_>, now: Instant) {
        let Some(read) = self.pending.remove(&r.stream_id()) else {
            return;
        };
        self.batch.activity = Some(now);
        if r.is_error() {
            if read.offset.is_some() {
                self.pending.clear();
                self.end("failed");
            }
            return;
        }
        let Some(offset) = read.offset else {
            if self.sizes[read.file].is_none()
                && let Ok(size) = r.data_as_size()
            {
                self.sizes[read.file] = Some(size);
                self.total = self.sum();
                self.batch.changed = true;
            }
            self.check_complete();
            return;
        };
        if self.batch.id == 0 {
            return;
        }
        let limit = self.sizes[read.file].unwrap_or(u64::MAX);
        let end = offset.saturating_add(r.data().len() as u64).min(limit);
        let added = self
            .batch
            .covered
            .entry(read.file)
            .or_default()
            .add(offset, end);
        self.batch.done = self.batch.done.saturating_add(added);
        self.batch.changed |= added > 0;
        self.check_complete();
    }

    fn check_complete(&mut self) {
        if self.total == Some(self.batch.done) && self.pending.is_empty() {
            self.end("finished");
        }
    }

    fn report(&self, status: &str) -> String {
        let total = self.total.map_or_else(|| "?".to_owned(), |n| n.to_string());
        format!("{status} {} {total} {}", self.batch.done, self.files)
    }

    fn end(&mut self, status: &str) {
        if self.batch.id != 0 {
            self.terminal = Some((self.batch.id, self.report(status)));
            self.batch = Batch::default();
        }
    }

    pub fn cancel(&mut self, id: u64) -> Option<Vec<u32>> {
        if id == 0 || id != self.batch.id {
            return None;
        }
        self.cancelled = true;
        self.end("cancelled");
        Some(self.pending.drain().map(|(id, _)| id).collect())
    }

    pub fn blocked(&self) -> bool {
        self.cancelled
    }

    pub fn poll(&mut self, now: Instant, direction: &str) -> Option<String> {
        if let Some(last) = self.batch.activity {
            let elapsed = now.saturating_duration_since(last);
            if elapsed >= TIMEOUT || (self.pending.is_empty() && elapsed >= IDLE) {
                self.pending.clear();
                self.end("stopped");
            }
        }
        if let Some((id, details)) = self.terminal.take() {
            return Some(format!("{id} {direction} {details}"));
        }
        if self.batch.id == 0
            || !self.batch.changed
            || self
                .batch
                .sent
                .is_some_and(|last| now.saturating_duration_since(last) < UPDATE)
        {
            return None;
        }
        self.batch.sent = Some(now);
        self.batch.changed = false;
        Some(format!(
            "{} {direction} {}",
            self.batch.id,
            self.report("running")
        ))
    }
}

#[cfg(test)]
mod tests;
