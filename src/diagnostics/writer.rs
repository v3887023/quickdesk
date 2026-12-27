use super::{Message, LOST};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    sync::{atomic::Ordering, mpsc::Receiver},
};

struct Log {
    folder: PathBuf,
    role: &'static str,
    limit: u64,
}

impl Log {
    fn path(&self, n: u8) -> PathBuf {
        self.folder.join(format!("{}-{}.jsonl", self.role, n))
    }
    fn append(&self, line: &serde_json::Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        fs::create_dir_all(&self.folder)?;
        if fs::metadata(self.path(0)).is_ok_and(|m| m.len() + bytes.len() as u64 > self.limit) {
            for n in [1, 0] {
                match fs::rename(self.path(n), self.path(n + 1)) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(0))?
            .write_all(&bytes)
    }
}

pub(super) fn run(folder: PathBuf, role: &'static str, rx: Receiver<Message>) {
    let log = Log {
        folder,
        role,
        limit: 4 * 1024 * 1024,
    };
    for msg in rx {
        match msg {
            Message::Line(mut line) => {
                line["version"] = env!("CARGO_PKG_VERSION").into();
                if log.append(&line).is_err() {
                    LOST.fetch_add(1 + line["dropped"].as_u64().unwrap_or(0), Ordering::Relaxed);
                }
            }
            Message::Barrier(tx) => {
                let _ = tx.send(());
            }
        }
    }
}

#[test]
fn keeps_three_generations() {
    let log = Log {
        folder: std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
        role: "test",
        limit: 2,
    };
    for n in 0..6 {
        log.append(&n.into()).unwrap();
    }
    assert_eq!(fs::read_dir(&log.folder).unwrap().count(), 3);
    for n in 0..3 {
        assert_eq!(
            fs::read_to_string(log.path(n)).unwrap(),
            format!("{}\n", 5 - n)
        );
        fs::remove_file(log.path(n)).unwrap();
    }
    fs::remove_dir(log.folder).unwrap();
}
