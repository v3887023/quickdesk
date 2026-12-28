//! Local, best-effort diagnostics. No runtime strings, payloads or error messages.
#[path = "diagnostics/writer.rs"]
mod writer;

use std::io;
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    mpsc::{self, SyncSender},
    OnceLock,
};
use std::time::{Duration, Instant};

static QUEUE: OnceLock<SyncSender<Message>> = OnceLock::new();
static LOST: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
type Fields = [(&'static str, i64)];

enum Message {
    Line(serde_json::Value),
    Barrier(SyncSender<()>),
}

#[derive(Clone, Debug)]
pub(crate) struct Span {
    component: &'static str,
    id: u64,
    start: Instant,
}

impl Span {
    pub fn new(component: &'static str) -> Self {
        Self {
            component,
            id: NEXT.fetch_add(1, Relaxed),
            start: Instant::now(),
        }
    }

    // Same random relay request on both ends. Never store the actual rendezvous UUID.
    pub fn relay(&self, uuid: &str) {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(uuid.as_bytes());
        let mut tag = [0; 8];
        tag[2..].copy_from_slice(&digest[..6]);
        self.event("relay_request", &[("trace", i64::from_be_bytes(tag))]);
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn mark(&self, event: &'static str) {
        self.event(event, &[])
    }

    pub fn event(&self, event: &'static str, fields: &Fields) {
        self.emit(event, fields, None)
    }

    pub fn io(&self, event: &'static str, err: &io::Error) {
        self.emit(event, &[], Some(err))
    }

    pub fn error(&self, event: &'static str, err: &anyhow::Error) {
        let source = err.downcast_ref::<io::Error>();
        let timeout = err.is::<tokio::time::error::Elapsed>()
            || source.is_some_and(|e| e.kind() == io::ErrorKind::TimedOut);
        self.emit(event, if timeout { &[("timeout", 1)] } else { &[] }, source)
    }

    fn record(
        &self,
        event: &'static str,
        fields: &Fields,
        error: Option<&io::Error>,
    ) -> serde_json::Value {
        let now = time::OffsetDateTime::now_utc();
        let mut line = serde_json::json!({
            "utc": now.format(&time::format_description::well_known::Rfc3339).ok(),
            "pid": std::process::id(), "component":self.component, "span":self.id(),
            "ms":self.start.elapsed().as_millis() as u64, "event":event,
        });
        for &(name, value) in fields {
            line["metrics"][name] = value.into();
        }
        if let Some(error) = error {
            line["kind"] = format!("{:?}", error.kind()).into();
            line["os_error"] = error.raw_os_error().into();
        }
        line
    }

    fn emit(&self, event: &'static str, fields: &Fields, error: Option<&io::Error>) {
        let Some(queue) = QUEUE.get() else { return };
        let mut line = self.record(event, fields, error);
        let lost = LOST.swap(0, Relaxed);
        if lost > 0 {
            line["dropped"] = lost.into();
        }
        if queue.try_send(Message::Line(line)).is_err() {
            LOST.fetch_add(lost + 1, Relaxed);
        }
    }
}

pub(crate) fn start(role: &'static str) {
    if std::env::var("QUICKDESK_DIAGNOSTICS").as_deref() == Ok("0") {
        return;
    }
    let folder = if cfg!(windows) && role == "agent" {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("logs")))
    } else {
        None
    }
    .or_else(|| {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("HOME"))
            .map(|base| {
                std::path::PathBuf::from(base)
                    .join(crate::edition::NAME)
                    .join("logs")
            })
    });
    let Some(folder) = folder else {
        return;
    };
    let (tx, rx) = mpsc::sync_channel(512);
    if std::thread::Builder::new()
        .name("diagnostics".into())
        .spawn(move || writer::run(folder, role, rx))
        .is_err()
        || QUEUE.set(tx).is_err()
    {
        return;
    }
    Span::new("process").mark("start");
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() != Some("diagnostics") {
            Span::new("process").mark("panic");
            flush();
        }
        old(info)
    }));
}

fn flush() {
    if let Some(queue) = QUEUE.get() {
        let (tx, rx) = mpsc::sync_channel(1);
        if queue.try_send(Message::Barrier(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_millis(300));
        }
    }
}

pub(crate) fn finish() {
    Span::new("process").mark("exit");
    flush();
}

#[test]
fn no_payload_in_io_diagnostics() {
    let e = io::Error::new(io::ErrorKind::ConnectionReset, "SECRET");
    let v = Span::new("test").record("read", &[("count", 1)], Some(&e));
    assert_eq!(v["kind"], "ConnectionReset");
    assert_eq!(v["metrics"]["count"], 1);
    assert!(!v.to_string().contains("SECRET"));
}
