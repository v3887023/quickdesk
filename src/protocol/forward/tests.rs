use super::*;
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn reverse_traffic_survives_half_close() {
    let (mut a, mut local) = duplex(128);
    let (mut b, mut peer) = duplex(128);
    let span = Span::new("test");
    let cancel = CancellationToken::new();
    let test = async {
        let payload = vec![42u8; 180_000];
        let (sent, received) = tokio::join!(
            async {
                a.write_all(&payload).await.unwrap();
                a.shutdown().await.unwrap();
                let mut reply = Vec::new();
                a.read_to_end(&mut reply).await.unwrap();
                reply
            },
            async {
                let mut buf = Vec::new();
                b.read_to_end(&mut buf).await.unwrap();
                b.write_all(b"ok").await.unwrap();
                b.shutdown().await.unwrap();
                buf
            }
        );
        assert_eq!(sent, b"ok");
        assert_eq!(received, payload);
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(copy(&mut local, &mut peer, &cancel, &span), test);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn cancellation_interrupts_blocked_write() {
    let (mut a, mut local) = duplex(64);
    let (_b, mut peer) = duplex(1);
    a.write_all(b"blocked").await.unwrap();
    let cancel = CancellationToken::new();
    let span = Span::new("test");
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(copy(&mut local, &mut peer, &cancel, &span), async {
            tokio::task::yield_now().await;
            cancel.cancel();
        });
    })
    .await
    .unwrap();
}

// Exercise the real bounded writer in an isolated child. A global queue in the parent
// would accidentally collect events from unrelated tests running in parallel.
#[test]
fn persisted_direction_and_error() {
    const CHILD: &str = "QUICKDESK_TEST_LOG_CHILD";
    if std::env::var_os(CHILD).is_some() {
        crate::diagnostics::start("test");
        reverse_traffic_survives_half_close();
        cancellation_interrupts_blocked_write();
        failed_peer_write();
        crate::diagnostics::finish();
        return;
    }
    let tmp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "protocol::forward::tests::persisted_direction_and_error",
        ])
        .env(CHILD, "1")
        .env("LOCALAPPDATA", &tmp)
        .env("QUICKDESK_DIAGNOSTICS", "1")
        .status()
        .unwrap();
    assert!(status.success());
    let folder = tmp.join(crate::edition::NAME).join("logs");
    let path = folder.join("test-0.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("secret-payload"));
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let index = |name: &str| records.iter().position(|r| r["event"] == name).unwrap();
    assert!(index("local_eof") < index("peer_eof"));
    let totals = &records[index("forward_complete")]["metrics"];
    assert_eq!(totals["peer_written"], 180000);
    assert_eq!(totals["local_written"], 2);
    assert!(index("cancelled") < index("peer_write_error"));
    assert_eq!(records[index("peer_write_error")]["kind"], "BrokenPipe");
    assert!(index("forward_failed") < index("exit"));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(&folder).unwrap();
    std::fs::remove_dir(folder.parent().unwrap()).unwrap();
    std::fs::remove_dir(tmp).unwrap();
}

#[tokio::test]
async fn failed_peer_write() {
    let (mut a, mut local) = duplex(64);
    let (b, mut peer) = duplex(1);
    a.write_all(b"secret-payload").await.unwrap();
    drop(b);
    tokio::time::timeout(
        Duration::from_secs(3),
        copy(
            &mut local,
            &mut peer,
            &CancellationToken::new(),
            &Span::new("test"),
        ),
    )
    .await
    .unwrap();
}
