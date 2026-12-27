//! Only loopback sockets and synthetic identities are used.
use super::*;
use crate::protocol::host::make_host_runtime_state;
use crate::protocol::proto::{rendezvous_message::Union, RegisterPeerResponse, RendezvousMessage};
use prost::Message;
use std::net::SocketAddr;
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

async fn receive_registration(socket: &UdpSocket) -> SocketAddr {
    let mut buf = [0u8; 2048];
    let (n, source) = socket.recv_from(&mut buf).await.unwrap();
    let msg = RendezvousMessage::decode(&buf[..n]).unwrap();
    assert!(matches!(msg.union,Some(Union::RegisterPeer(p)) if p.id=="test-only"));
    source
}

async fn acknowledge(socket: &UdpSocket, peer: SocketAddr) {
    let data = RendezvousMessage {
        union: Some(Union::RegisterPeerResponse(RegisterPeerResponse {
            request_pk: false,
        })),
    }
    .encode_to_vec();
    socket.send_to(&data, peer).await.unwrap();
}

fn test_host() -> Arc<Mutex<HostRuntimeState>> {
    Arc::new(Mutex::new(make_host_runtime_state(
        "test-only".into(),
        vec![0; 16],
        [5; 32],
        "loopback".into(),
        vec![],
        String::new(),
        vec![],
    )))
}

fn observe(tx: mpsc::UnboundedSender<(bool, String)>) -> HostCallbacks {
    HostCallbacks {
        on_status: Arc::new(move |online, text| {
            tx.send((online, text)).unwrap();
        }),
        on_session_change: Arc::new(|_, _| panic!("no session expected")),
        on_log: Arc::new(|_| {}),
        on_paired: Arc::new(|_| panic!("no pairing expected")),
    }
}

#[tokio::test]
async fn lost_confirmation_reloads_server_and_recovers() {
    let a = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let b = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cfg = Arc::new(Mutex::new(ServerConfig {
        id_server: a.local_addr().unwrap().to_string(),
        key: "local-test".into(),
        ..Default::default()
    }));
    let current = cfg.clone();
    let token = CancellationToken::new();
    let (tx, mut status) = mpsc::unbounded_channel();
    let job = tokio::spawn(retry_loop(
        move || current.lock().unwrap().clone(),
        test_host(),
        token.clone(),
        observe(tx),
        Duration::from_millis(100),
        Duration::from_millis(20),
    ));
    timeout(Duration::from_secs(5), async {
        let first = receive_registration(&a).await;
        acknowledge(&a, first).await;
        assert!(!status.recv().await.unwrap().0);
        assert!(status.recv().await.unwrap().0);
        // Simulate an unreachable old address. The replacement server is on a
        // different port so stale responses cannot masquerade as a reconnect.
        cfg.lock().unwrap().id_server = b.local_addr().unwrap().to_string();
        let offline = status.recv().await.unwrap();
        assert!(!offline.0 && offline.1.contains("确认超时"));
        let next = receive_registration(&b).await;
        acknowledge(&b, next).await;
        assert!(!status.recv().await.unwrap().0);
        assert!(status.recv().await.unwrap().0);
        token.cancel();
        job.await.unwrap();
    })
    .await
    .expect("registration must recover and respect stop");
}

#[tokio::test]
async fn explicit_stop_interrupts_backoff() {
    let token = CancellationToken::new();
    let (tx, mut events) = mpsc::unbounded_channel();
    let job = tokio::spawn(retry_loop(
        ServerConfig::default,
        test_host(),
        token.clone(),
        observe(tx),
        HEARTBEAT,
        MAX_DELAY,
    ));
    let (online, message) = timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(!online && message.contains("60 秒后重试"));
    token.cancel();
    timeout(Duration::from_secs(2), job).await.unwrap().unwrap();
    assert!(events.recv().await.is_none());
}
