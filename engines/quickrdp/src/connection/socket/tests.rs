use super::*;
use std::net::{Shutdown, TcpListener};
use std::thread;
use std::time::Instant;

fn pair() -> (SessionSocket, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    server.set_nodelay(true).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    (client.into(), server)
}

#[test]
fn idle_poll_preserves_socket_and_both_directions() {
    let (mut client, mut server) = pair();
    assert!(client.tcp.read_timeout().unwrap().is_some());
    client
        .set_read_timeout(Some(Duration::from_millis(4)))
        .unwrap();
    assert_eq!(client.tcp.read_timeout().unwrap(), None);
    let mut data = [0; 3];
    for _ in 0..4 {
        assert_eq!(
            client.read(&mut data).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    client.write_all(b"abc").unwrap();
    server.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"abc");
    server.write_all(b"xyz").unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    client.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"xyz");
    assert_eq!(client.read(&mut data).unwrap(), 0);
}

#[test]
fn partial_rdp_frame_survives_poll_and_eof_is_terminal() {
    let (client, mut server) = pair();
    client
        .set_read_timeout(Some(Duration::from_millis(8)))
        .unwrap();
    let mut stream = ironrdp_blocking::Framed::new(client);
    let frame = [3, 0, 0, 7, 2, 0xf0, 0x80];
    server.write_all(&frame[..5]).unwrap();
    assert_eq!(
        stream.read_pdu().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    server.write_all(&frame[5..]).unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    stream
        .get_inner()
        .0
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_eq!(stream.read_pdu().unwrap().1.as_ref(), frame);
    assert_eq!(
        stream.read_pdu().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

// 显式运行的 Windows 长测。让发送间隔反复跨过会话的 4 ms 轮询边界。
#[test]
#[ignore = "8 条本机 TCP 连接，约 70 秒"]
fn poll_soak() {
    thread::scope(|scope| {
        for n in 0..8 {
            scope.spawn(move || {
                let (mut client, mut server) = pair();
                client
                    .set_read_timeout(Some(Duration::from_millis(4)))
                    .unwrap();
                let sender = thread::spawn(move || {
                    for i in 0..10_000 {
                        thread::sleep(Duration::from_micros(3000 + (i * 997 + n * 101) % 7000));
                        server.write_all(&[(i % 251) as u8]).unwrap();
                    }
                });
                let mut received = 0;
                let deadline = Instant::now() + Duration::from_secs(120);
                loop {
                    assert!(Instant::now() < deadline);
                    let mut buf = [0; 128];
                    match client.read(&mut buf) {
                        Ok(0) => break,
                        Ok(len) => {
                            for &byte in &buf[..len] {
                                assert_eq!(byte, (received % 251) as u8);
                                received += 1;
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                        Err(e) => panic!("stream {n}, byte {received}: {e}"),
                    }
                }
                sender.join().unwrap();
                assert_eq!(received, 10_000);
            });
        }
    });
}
