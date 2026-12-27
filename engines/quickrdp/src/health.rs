//! 侧车 stderr 只发固定标记和计数。静态桌面也可能长时间没有画面更新。
use std::{
    io,
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_secs(15);

pub(crate) fn fault(stage: &'static str, error: Option<&io::Error>) {
    if !crate::sidecar::enabled() {
        return;
    }
    use io::ErrorKind::*;
    let kind = match error.map(io::Error::kind) {
        None => 0,
        Some(ConnectionReset) => 1,
        Some(ConnectionAborted) => 2,
        Some(ConnectionRefused) => 3,
        Some(UnexpectedEof) => 4,
        Some(BrokenPipe) => 5,
        Some(TimedOut) => 6,
        Some(NotConnected) => 7,
        Some(NetworkDown) => 8,
        Some(NetworkUnreachable) => 9,
        Some(HostUnreachable) => 10,
        Some(InvalidData) => 11,
        Some(WriteZero) => 12,
        Some(PermissionDenied) => 13,
        Some(_) => 14,
    };
    eprintln!(
        "QDLAYOUT v1 {stage} {kind} {}",
        error.and_then(io::Error::raw_os_error).unwrap_or_default()
    );
}

#[derive(Default)]
struct Activity {
    count: u64,
    last: Option<Instant>,
    peak_ms: u128,
}

impl Activity {
    fn age(&self, now: Instant) -> i64 {
        self.last.map_or(-1, |t| (now - t).as_millis() as i64)
    }

    fn tick(&mut self, now: Instant) -> bool {
        self.count += 1;
        let Some(last) = self.last.replace(now) else {
            return true;
        };
        self.peak_ms = self.peak_ms.max((now - last).as_millis());
        false
    }

    fn reset(&mut self) {
        self.count = 0;
        self.peak_ms = 0;
    }
}

pub(crate) struct Stream {
    since: Instant,
    pdus: Activity,
    frames: Activity,
}

impl Stream {
    pub(crate) fn new() -> Self {
        eprintln!("QDLAYOUT v1 negotiated");
        Self {
            since: Instant::now(),
            pdus: Activity::default(),
            frames: Activity::default(),
        }
    }
    pub(crate) fn sample(&mut self, pdu: bool, updated: bool) {
        let now = Instant::now();
        if pdu {
            self.pdus.tick(now);
        }
        if updated && self.frames.tick(now) {
            eprintln!("QDLAYOUT v1 first_update");
        }
        if now - self.since >= PERIOD {
            self.report(now);
        }
    }
    fn report(&mut self, now: Instant) {
        eprintln!(
            "QDLAYOUT v1 stream {} {} {} {} {} {} {}",
            (now - self.since).as_millis(),
            self.pdus.count,
            self.pdus.age(now),
            self.pdus.peak_ms,
            self.frames.count,
            self.frames.age(now),
            self.frames.peak_ms
        );
        self.since = now;
        self.pdus.reset();
        self.frames.reset();
    }
}

// 断流时也保留最后一个不足 15 秒的样本。
impl Drop for Stream {
    fn drop(&mut self) {
        self.report(Instant::now());
    }
}

pub(crate) struct Presentation {
    since: Instant,
    frames: Activity,
    errors: u64,
}
impl Presentation {
    pub(crate) fn new() -> Self {
        Self {
            since: Instant::now(),
            frames: Activity::default(),
            errors: 0,
        }
    }
    pub(crate) fn success(&mut self, screen: usize) {
        if self.frames.tick(Instant::now()) {
            eprintln!("QDLAYOUT v1 first_present {screen}");
        }
    }
    pub(crate) fn failure(&mut self) {
        self.errors += 1;
        if self.errors == 1 {
            eprintln!("QDLAYOUT v1 render_failure");
        }
    }
    pub(crate) fn report(&mut self, screen: usize, visible: bool) {
        let now = Instant::now();
        if now - self.since < PERIOD {
            return;
        }
        eprintln!(
            "QDLAYOUT v1 present {screen} {} {} {} {} {} {}",
            u8::from(visible),
            (now - self.since).as_millis(),
            self.frames.count,
            self.frames.age(now),
            self.frames.peak_ms,
            self.errors
        );
        self.since = now;
        self.frames.reset();
        self.errors = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gaps_span_windows_without_counting_idle_as_new_frames() {
        let mut a = Activity::default();
        let start = Instant::now();
        assert_eq!(a.age(start), -1);
        assert!(a.tick(start));
        a.reset();
        assert_eq!(a.age(start + PERIOD), 15000);
        assert_eq!(a.count, 0);
        assert!(!a.tick(start + PERIOD));
        assert_eq!(a.peak_ms, 15000);
        a.reset();
        assert_eq!(a.peak_ms, 0);
    }
}
