//! 用真实 Windows 文件剪贴板和 CLIPRDR 客户端，模拟对端的锁、分块粘贴和确认。
use super::{isolation::*, *};
use crate::clipboard::LocalClipboard;
use ironrdp::{
    cliprdr::pdu::{
        Capabilities, ClipboardPdu as Pdu, ClipboardProtocolVersion, FileContentsFlags,
        FormatListResponse,
    },
    svc::SvcProcessor,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    process::Command,
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

// 仅模拟非交互窗口站不可用的前台状态。其他单测线程不受影响。
thread_local! { pub(super) static FOCUS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) }; }

fn peer(client: &mut CliprdrClient, pdu: Pdu<'_>) {
    let payload = ironrdp::core::encode_vec(&pdu).unwrap();
    client.process(&payload).unwrap();
    pump();
}
fn receive(rx: &Receiver<Msg>) -> Msg {
    pump();
    rx.recv_timeout(Duration::from_secs(2))
        .expect("no clipboard event")
}
fn outgoing(c: &mut CliprdrClient, rx: &Receiver<Msg>) -> Msg {
    let mut msg = receive(rx);
    assert!(transfers::outbound(c, &mut msg));
    msg
}
fn refresh(client: &mut CliprdrClient) {
    client.downcast_backend_mut::<Backend>().unwrap().refresh();
    pump();
}
fn ack(client: &mut CliprdrClient) {
    peer(client, Pdu::FormatListResponse(FormatListResponse::Ok));
}
#[test]
#[ignore = "独立 Windows 窗口站，创建临时大文件"]
fn private_upload() {
    let key = "QUICKRDP_CLIP_TEST_CHILD";
    let Ok(mode) = std::env::var(key) else {
        for mode in ["locked", "plain"] {
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "clipboard::workspace::transfer_test::private_upload",
                    "--nocapture",
                ])
                .env(key, mode)
                .status()
                .unwrap();
            assert!(status.success(), "{mode}");
        }
        return;
    };
    let data_id = (mode == "locked").then_some(17);
    let panel = private_panel();
    let (tx, rx) = channel();
    let path = std::env::temp_dir().join(format!(
        "qd-clip-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    let root = path.join("传输");
    fs::create_dir(&root).unwrap();
    let folder = root.join("子目录");
    fs::create_dir(&folder).unwrap();
    let small = folder.join("清单.txt");
    fs::write(&small, b"original").unwrap();
    let old = path.join("login.txt");
    fs::write(&old, b"not for sharing").unwrap();
    put(panel, Id::CF_HDROP, old.to_str().unwrap());
    let local =
        LocalClipboard::workspace(tx, vec![NonZeroIsize::new(panel.0 as isize).unwrap()]).unwrap();
    FOCUS.set(Some(true));
    let mut c = crate::clipboard::build_client(local.backend_factory().as_ref());
    let mut flags = Caps::STREAM_FILECLIP_ENABLED
        | Caps::USE_LONG_FORMAT_NAMES
        | Caps::HUGE_FILE_SUPPORT_ENABLED;
    if data_id.is_some() {
        flags |= Caps::CAN_LOCK_CLIPDATA;
    }
    peer(
        &mut c,
        Pdu::Capabilities(Capabilities::new(ClipboardProtocolVersion::V2, flags)),
    );
    peer(&mut c, Pdu::MonitorReady);
    assert!(matches!(outgoing(&mut c,&rx),Msg::SendInitiateCopy(f) if f.is_empty()));
    c.initiate_copy(&[]).unwrap();
    ack(&mut c);
    if let Ok(mut m) = rx.try_recv() {
        assert!(matches!(m, Msg::SendInitiateFileCopy(_)));
        assert!(!transfers::outbound(&mut c, &mut m));
        pump();
    }
    refresh(&mut c);
    assert!(rx.try_recv().is_err());
    assert!(
        local.workspace.as_ref().unwrap().active(),
        "private panel not in foreground"
    );
    let big = root.join("文件.bin");
    let mut file = fs::File::create_new(&big).unwrap();
    let mut expected = Sha256::new();
    for i in 0..256u32 {
        let data = i.to_le_bytes().repeat(262144);
        file.write_all(&data).unwrap();
        expected.update(&data);
    }
    drop(file);
    put(panel, Id::CF_HDROP, root.to_str().unwrap());
    assert!(!from_remote());
    refresh(&mut c);
    let Msg::SendInitiateFileCopy(list) = outgoing(&mut c, &rx) else {
        panic!("no files")
    };
    assert_eq!(list.len(), 4);
    let index = |name: &str| list.iter().position(|d| d.name == name).unwrap() as i32;
    let bin = index("文件.bin");
    let txt = index("清单.txt");
    assert_eq!(
        list[txt as usize].relative_path.as_deref(),
        Some("传输\\子目录")
    );
    c.initiate_file_copy(list).unwrap();
    ack(&mut c);
    if let Some(id) = data_id {
        peer(&mut c, Pdu::LockData(LockDataId(id)));
    }
    let mut actual = Sha256::new();
    let mut offset = 0;
    let mut replaced = false;
    while offset < 256 * 1024 * 1024 {
        let r = FileContentsRequest {
            stream_id: 9,
            index: bin,
            flags: FileContentsFlags::RANGE,
            position: offset,
            requested_size: 1048576,
            data_id,
        };
        peer(&mut c, Pdu::FileContentsRequest(r));
        let Msg::SendFileContentsResponse(data) = outgoing(&mut c, &rx) else {
            panic!("no chunk")
        };
        assert!(
            !data.is_error() && !data.data().is_empty(),
            "offset {offset}"
        );
        offset += data.data().len() as u64;
        actual.update(data.data());
        c.submit_file_contents(data).unwrap();
        if !replaced && offset >= 32 * 1024 * 1024 {
            let up = &mut c.downcast_backend_mut::<Backend>().unwrap().transfers.up;
            assert!(
                up.poll(Instant::now(), "up")
                    .unwrap()
                    .ends_with("up running 33554432 268435464 2")
            );
            replaced = true;
            FOCUS.set(Some(false));
            put(panel, Id::CF_UNICODETEXT, "local-only");
            assert!(!local.workspace.as_ref().unwrap().can_send());
        }
        if offset == 64 * 1024 * 1024 {
            put(panel, Id::CF_UNICODETEXT, "latest");
            FOCUS.set(Some(true));
        }
        if offset == 96 * 1024 * 1024 {
            FOCUS.set(Some(false));
        }
        refresh(&mut c);
        assert!(rx.try_recv().is_err());
    }
    assert!(replaced);
    assert_eq!(actual.finalize(), expected.finalize());
    let r = FileContentsRequest {
        stream_id: 10,
        index: txt,
        flags: FileContentsFlags::RANGE,
        position: 0,
        requested_size: 8,
        data_id,
    };
    peer(&mut c, Pdu::FileContentsRequest(r));
    let Msg::SendFileContentsResponse(data) = outgoing(&mut c, &rx) else {
        panic!("missing nested file")
    };
    assert_eq!(data.data(), b"original");
    c.submit_file_contents(data).unwrap();
    let up = &mut c.downcast_backend_mut::<Backend>().unwrap().transfers.up;
    assert!(
        up.poll(Instant::now(), "up")
            .unwrap()
            .ends_with("up finished 268435464 268435464 2")
    );
    if let Some(id) = data_id {
        peer(&mut c, Pdu::UnlockData(LockDataId(id)));
    } else {
        std::thread::sleep(Duration::from_millis(2100));
    }
    refresh(&mut c);
    assert!(rx.try_recv().is_err());
    FOCUS.set(Some(true));
    refresh(&mut c);
    let Msg::SendInitiateCopy(formats) = outgoing(&mut c, &rx) else {
        panic!("text not offered")
    };
    assert!(formats.iter().any(|f| f.id() == Id::CF_UNICODETEXT));
    c.initiate_copy(&formats).unwrap();
    ack(&mut c);
    peer(
        &mut c,
        Pdu::FormatDataRequest(FormatDataRequest {
            format: Id::CF_UNICODETEXT,
        }),
    );
    let Msg::SendFormatData(text) = outgoing(&mut c, &rx) else {
        panic!("text not returned")
    };
    assert_eq!(text.to_unicode_string().unwrap(), "latest");
    c.submit_format_data(text).unwrap();

    // 第一批已枚举，但入网前又复制了别的文件。不能复用被拒绝的源。
    put(panel, Id::CF_HDROP, old.to_str().unwrap());
    refresh(&mut c);
    let mut stale = receive(&rx);
    assert!(matches!(stale, Msg::SendInitiateFileCopy(_)));
    put(panel, Id::CF_HDROP, small.to_str().unwrap());
    assert!(!transfers::outbound(&mut c, &mut stale));
    refresh(&mut c);
    let Msg::SendInitiateFileCopy(files) = outgoing(&mut c, &rx) else {
        panic!("replacement not offered")
    };
    assert_eq!(files[0].name, "清单.txt");
    c.initiate_file_copy(files).unwrap();
    ack(&mut c);
    let r = FileContentsRequest {
        stream_id: 11,
        index: 0,
        flags: FileContentsFlags::RANGE,
        position: 0,
        requested_size: 32,
        data_id: None,
    };
    FOCUS.set(Some(false));
    peer(&mut c, Pdu::FileContentsRequest(r.clone()));
    assert!(matches!(outgoing(&mut c,&rx),Msg::SendFileContentsResponse(r) if r.is_error()));
    FOCUS.set(Some(true));
    peer(&mut c, Pdu::FileContentsRequest(r));
    let Msg::SendFileContentsResponse(data) = outgoing(&mut c, &rx) else {
        panic!("wrong batch")
    };
    assert_eq!(data.data(), b"original");
    c.submit_file_contents(data).unwrap();
    let _ = c
        .downcast_backend_mut::<Backend>()
        .unwrap()
        .transfers
        .up
        .poll(Instant::now(), "up");
    cancel_both(&mut c, &rx, panel, &big, &small);
    eprintln!(
        "verified cancellation and restart, {mode} {offset} bytes, nested file, latest text, rejected stale batch and background start"
    );
    for item in [old, small, big] {
        fs::remove_file(item).unwrap();
    }
    for dir in [folder, root, path] {
        fs::remove_dir(dir).unwrap();
    }
}

fn cancel_both(
    c: &mut CliprdrClient,
    rx: &Receiver<Msg>,
    panel: HWND,
    big: &std::path::Path,
    small: &std::path::Path,
) {
    let offer = |c: &mut CliprdrClient, file: &std::path::Path| {
        put(panel, Id::CF_HDROP, file.to_str().unwrap());
        refresh(c);
        let Msg::SendInitiateFileCopy(files) = outgoing(c, rx) else {
            panic!("no upload")
        };
        c.initiate_file_copy(files).unwrap();
        ack(c);
    };
    // 上一批无锁传输保护期结束。
    std::thread::sleep(Duration::from_millis(2100));
    offer(c, big);
    let r = FileContentsRequest {
        stream_id: 24,
        index: 0,
        flags: FileContentsFlags::RANGE,
        position: 0,
        requested_size: 1024,
        data_id: None,
    };
    peer(c, Pdu::FileContentsRequest(r.clone()));
    let backend = c.downcast_backend_mut::<Backend>().unwrap();
    let id = backend
        .transfers
        .up
        .poll(Instant::now(), "up")
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    backend.cancel(id);
    assert!(
        backend
            .transfers
            .up
            .poll(Instant::now(), "up")
            .unwrap()
            .contains("cancelled")
    );
    // 已经被原生线程读出但还未编码的块也必须拒绝。
    assert!(matches!(outgoing(c,rx),Msg::SendFileContentsResponse(data) if data.is_error()));
    offer(c, small);
    peer(c, Pdu::FileContentsRequest(r.clone()));
    c.downcast_backend_mut::<Backend>().unwrap().cancel(id);
    assert!(
        matches!(outgoing(c,rx),Msg::SendFileContentsResponse(data) if data.data()==b"original")
    );

    // 模拟原生 OLE 发起分块请求，取消后迟到响应不能将任务改回成功。
    let backend = c.downcast_backend_mut::<Backend>().unwrap();
    let list = [FileDescriptor::new("test").with_file_size(8)];
    backend.on_remote_file_list(&list, None);
    backend
        .scope
        .send_clipboard_message(Msg::SendFileContentsRequest(r.clone()));
    assert!(matches!(outgoing(c, rx), Msg::SendFileContentsRequest(_)));
    let backend = c.downcast_backend_mut::<Backend>().unwrap();
    let id = backend
        .transfers
        .down
        .poll(Instant::now(), "down")
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    backend.cancel(id);
    backend.on_file_contents_response(FileContentsResponse::new_data_response(24, vec![3; 8]));
    assert!(
        backend
            .transfers
            .down
            .poll(Instant::now(), "down")
            .unwrap()
            .contains("cancelled")
    );
    let mut retry = Msg::SendFileContentsRequest(r.clone());
    assert!(!transfers::outbound(c, &mut retry));
    let backend = c.downcast_backend_mut::<Backend>().unwrap();
    backend.on_remote_file_list(&list, None);
    let mut next = Msg::SendFileContentsRequest(FileContentsRequest { stream_id: 25, ..r });
    assert!(transfers::outbound(c, &mut next));
    let backend = c.downcast_backend_mut::<Backend>().unwrap();
    backend.on_file_contents_response(FileContentsResponse::new_data_response(25, vec![1; 8]));
    assert!(
        backend
            .transfers
            .down
            .poll(Instant::now(), "down")
            .unwrap()
            .ends_with("down finished 8 8 1")
    );
}
