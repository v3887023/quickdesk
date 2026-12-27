//! 独立测试进程的私有窗口站。创建失败直接退出，绝不回退到交互用户的剪贴板。
use super::*;
use windows::{
    Win32::{
        Foundation::{GENERIC_ALL, HANDLE},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            StationsAndDesktops::*,
        },
    },
    core::{HSTRING, PCWSTR},
};

pub(super) fn private_panel() -> HWND {
    let name = HSTRING::from(format!("QDClipTest{}", std::process::id()));
    // SAFETY: 在专用子进程创建独立的窗口站与桌面，进程退出时回收其句柄。
    unsafe {
        let original = GetProcessWindowStation().unwrap();
        let station = CreateWindowStationW(&name, 0, 0x3f, None).unwrap();
        SetProcessWindowStation(station).unwrap();
        assert_ne!(GetProcessWindowStation().unwrap(), original);
        let desk = CreateDesktopW(
            w!("ClipboardTest"),
            PCWSTR::null(),
            None,
            Default::default(),
            GENERIC_ALL.0,
            None,
        )
        .unwrap();
        SetThreadDesktop(desk).unwrap();
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("QuickRDP clipboard test"),
            WS_POPUP,
            0,
            0,
            120,
            80,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }
}

pub(super) fn pump() {
    let mut msg = MSG::default();
    // SAFETY: 仅分发本测试线程的消息。
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

pub(super) fn put(panel: HWND, format: Id, value: &str) {
    let mut bytes = Vec::new();
    if format == Id::CF_HDROP {
        // DROPFILES: pFiles=20，fWide=TRUE，文件列表双零结尾。
        for n in [20u32, 0, 0, 0, 1] {
            bytes.extend(n.to_le_bytes());
        }
    }
    for ch in value.encode_utf16().chain([0, 0]) {
        bytes.extend(ch.to_le_bytes());
    }
    // SAFETY: 私有窗口站上的窗口持有剪贴板，写入成功后句柄归系统。
    unsafe {
        let owner = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            None,
            WS_CHILD,
            0,
            0,
            0,
            0,
            Some(panel),
            None,
            None,
            None,
        )
        .unwrap();
        OpenClipboard(Some(owner)).unwrap();
        EmptyClipboard().unwrap();
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
        let address = GlobalLock(memory);
        assert!(!address.is_null());
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), address.cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        SetClipboardData(format.value(), Some(HANDLE(memory.0))).unwrap();
        CloseClipboard().unwrap();
        DestroyWindow(owner).unwrap();
    }
    pump();
}
