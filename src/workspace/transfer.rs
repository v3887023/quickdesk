//! 侧车只报告批次号和统计量。浏览器只见本次主程序分配的 ID，因此重连后
//! 即使引擎从 1 重新编号，旧窗口中排队的取消也不会命中新批次。
use serde::Serialize;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const HOLD: Duration = Duration::from_secs(4);
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Up,
    Down,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Running,
    Finished,
    Cancelled,
    Failed,
    Stopped,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Progress {
    #[serde(skip)]
    engine_id: u64,
    direction: Direction,
    status: Status,
    done: u64,
    total: Option<u64>,
    files: u32,
}

fn number(field: &str) -> Option<u64> {
    if field.bytes().all(|b| b.is_ascii_digit()) {
        field.parse().ok()
    } else {
        None
    }
}

impl Progress {
    pub(super) fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 104 {
            return None;
        }
        let mut fields = raw.split(' ');
        let engine_id = number(fields.next()?)?;
        let direction = match fields.next()? {
            "up" => Direction::Up,
            "down" => Direction::Down,
            _ => return None,
        };
        let status = match fields.next()? {
            "running" => Status::Running,
            "finished" => Status::Finished,
            "cancelled" => Status::Cancelled,
            "failed" => Status::Failed,
            "stopped" => Status::Stopped,
            _ => return None,
        };
        let done = number(fields.next()?)?;
        let total = match fields.next()? {
            "?" => None,
            n => Some(number(n)?),
        };
        let files = u32::try_from(number(fields.next()?)?).ok()?;
        if fields.next().is_some()
            || engine_id == 0
            || files == 0
            || total.is_some_and(|n| done > n)
        {
            return None;
        }
        Some(Self {
            engine_id,
            direction,
            status,
            done,
            total,
            files,
        })
    }
}

#[derive(Serialize)]
pub(super) struct Entry {
    id: String,
    #[serde(flatten)]
    progress: Progress,
    cancelling: bool,
    #[serde(skip)]
    expires: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Transfers {
    // 两个方向的事件可能交错，按方向保留已见批次号，过期后也不会让旧消息复活。
    latest: [u64; 2],
    entries: [Option<Entry>; 2],
}

impl Transfers {
    pub(super) fn visible(&self) -> Vec<&Entry> {
        self.entries.iter().flatten().collect()
    }

    pub(super) fn apply(&mut self, next: Progress, now: Instant) -> bool {
        let i = next.direction as usize;
        let id = next.engine_id;
        if id < self.latest[i] || id == self.latest[1 - i] {
            return false;
        }
        let expires = (next.status != Status::Running).then_some(now + HOLD);
        if id == self.latest[i] {
            let Some(entry) = &mut self.entries[i] else {
                return false;
            };
            if entry.expires.is_some() || entry.progress.done > next.done || entry.progress == next
            {
                return false;
            }
            if expires.is_some() {
                entry.cancelling = false;
            }
            entry.progress = next;
            entry.expires = expires;
        } else {
            self.latest[i] = id;
            self.entries[i] = Some(Entry {
                id: NEXT.fetch_add(1, Ordering::Relaxed).to_string(),
                progress: next,
                cancelling: false,
                expires,
            });
        }
        true
    }

    pub(super) fn cancel(&mut self, id: &str) -> Option<u64> {
        let entry = self.entries.iter_mut().flatten().find(|e| e.id == id)?;
        if entry.expires.is_some() || entry.cancelling {
            return None;
        }
        entry.cancelling = true;
        Some(entry.progress.engine_id)
    }

    pub(super) fn expiring(&self) -> bool {
        self.entries.iter().flatten().any(|e| e.expires.is_some())
    }

    pub(super) fn expire(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            if entry
                .as_ref()
                .and_then(|e| e.expires)
                .is_some_and(|t| t <= now)
            {
                *entry = None;
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(raw: &str) -> Progress {
        Progress::parse(raw).unwrap()
    }

    #[test]
    fn validates_fields_and_serializes_only_display_data() {
        for raw in [
            "0 up running 1 2 1",
            "1 down running 3 2 1",
            "1 down RUNNING 1 2 1",
            "1 up stopped 1 2 0",
            "+1 up running 0 2 3",
            "1 up running 0 2 4294967296",
            "1 down failed 0 ? 1\nLAYOUT 800x600@100",
            "1 other running 1 2 3",
            "1 up finished 4 4 2 path",
        ] {
            assert!(Progress::parse(raw).is_none(), "{raw}");
        }
        let mut jobs = Transfers::default();
        assert!(jobs.apply(
            event("18446744073709551615 down running 42 ? 3"),
            Instant::now()
        ));
        let id = jobs.visible()[0].id.clone();
        assert_eq!(
            serde_json::to_value(jobs.visible()).unwrap(),
            json!([{
                "id":id, "cancelling":false, "direction":"down","status":"running","done":42,"total":null,"files":3
            }])
        );
        assert_eq!(jobs.cancel(&id), Some(u64::MAX));
    }

    #[test]
    fn concurrent_transfers_have_independent_lifetimes() {
        let now = Instant::now();
        let mut jobs = Transfers::default();
        assert!(jobs.apply(event("5 up running 11 100 1"), now));
        assert!(jobs.apply(event("6 down running 0 ? 2"), now));
        let up = jobs.visible()[0].id.clone();
        let down = jobs.visible()[1].id.clone();
        assert_eq!(jobs.cancel(&up), Some(5));
        assert!(jobs.apply(event("5 up running 15 100 1"), now));
        assert_eq!(jobs.cancel(&up), None);
        assert!(jobs.visible()[0].cancelling);
        assert!(!jobs.visible()[1].cancelling);
        assert!(jobs.apply(event("5 up cancelled 15 100 1"), now));
        assert!(!jobs.visible()[0].cancelling);
        assert!(!jobs.apply(event("5 up running 20 100 1"), now));
        assert!(!jobs.expire(now + Duration::from_secs(3)));
        assert!(jobs.expire(now + HOLD));
        assert!(!jobs.expiring());
        assert!(!jobs.apply(event("5 up cancelled 15 100 1"), now));
        assert_eq!(jobs.visible().len(), 1);
        assert_eq!(jobs.cancel(&down), Some(6));
    }

    #[test]
    fn stale_clicks_do_not_cancel_another_session_or_batch() {
        let now = Instant::now();
        let mut jobs = Transfers::default();
        jobs.apply(event("1 up running 7 10 1"), now);
        let first = jobs.visible()[0].id.clone();
        assert!(!jobs.apply(event("1 up running 6 10 1"), now));
        assert!(!jobs.apply(event("1 down running 8 10 1"), now));
        assert!(jobs.apply(event("2 up finished 10 10 1"), now));
        assert!(!jobs.apply(event("1 up failed 7 10 1"), now));
        assert_eq!(jobs.cancel(&first), None);
        let second = jobs.visible()[0].id.clone();
        assert_eq!(jobs.cancel(&second), None);
        let mut reconnected = Transfers::default();
        reconnected.apply(event("1 up running 0 98 1"), now);
        assert_eq!(reconnected.cancel(&first), None);
        let fresh = reconnected.visible()[0].id.clone();
        assert_eq!(reconnected.cancel(&fresh), Some(1));
    }
}
