use super::*;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowThreadProcessId, IsWindow, PostMessageW, SendMessageW, WM_APP,
    WM_NCACTIVATE,
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle};
use winit::window::WindowAttributes;

const TOGGLE_FULLSCREEN: u32 = WM_APP + 0x471;

fn hwnd(raw: NonZeroIsize) -> HWND {
    HWND(raw.get() as *mut _)
}

pub(super) fn parse_parent(value: &str) -> Option<NonZeroIsize> {
    if !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    NonZeroIsize::new(value.parse().ok()?)
}

fn parse_panels(value: &str, screens: usize) -> anyhow::Result<Vec<NonZeroIsize>> {
    let mut result = Vec::with_capacity(screens);
    for item in value.split(',') {
        let panel = parse_parent(item).context("工作区面板句柄无效")?;
        anyhow::ensure!(!result.contains(&panel), "工作区面板重复");
        result.push(panel);
    }
    anyhow::ensure!(result.len() == screens, "面板与远端屏幕数量不同");
    Ok(result)
}

pub(super) fn tab_parents(screens: usize) -> anyhow::Result<Vec<NonZeroIsize>> {
    let parents = parse_panels(&std::env::var("QUICKDESK_TAB_PARENT")?, screens)?;
    let owner = std::env::var("QUICKDESK_TAB_OWNER")?.parse::<u32>()?;
    for parent in &parents {
        let mut actual = 0;
        // SAFETY: 输出指针在同步调用期间有效。每个面板必须属于同一工作区进程。
        unsafe { GetWindowThreadProcessId(hwnd(*parent), Some(&mut actual)) };
        anyhow::ensure!(owner != 0 && owner == actual, "工作区面板已失效");
    }
    Ok(parents)
}

#[test]
fn panel_order_and_count_match_layout() {
    let panels = parse_panels("423,120", 2).unwrap();
    assert_eq!(panels[0].get(), 423);
    assert_eq!(panels[1].get(), 120);
    assert_eq!(parse_panels("42", 1).unwrap()[0].get(), 42);
    for invalid in ["423", "423,", "423,423", "0,120", "423,120,3", "-1,120"] {
        assert!(parse_panels(invalid, 2).is_err());
    }
}

pub(super) fn parent() -> anyhow::Result<Option<NonZeroIsize>> {
    let Some(value) = std::env::var_os("QUICKDESK_VIEW_PARENT") else {
        return Ok(None);
    };
    let parent = value
        .to_str()
        .and_then(parse_parent)
        .context("QUICKDESK_VIEW_PARENT 需要正十进制 HWND")?;
    // SAFETY: IsWindow 接受待验证的句柄值。
    anyhow::ensure!(
        unsafe { IsWindow(Some(hwnd(parent))) }.as_bool(),
        "标签页面板已失效"
    );
    Ok(Some(parent))
}

pub(super) fn attributes(
    parent: NonZeroIsize,
    attrs: WindowAttributes,
) -> anyhow::Result<WindowAttributes> {
    let mut rect = RECT::default();
    // SAFETY: 宿主在视图存活期间保持面板有效，此处在创建窗口前再次查询。
    unsafe { GetClientRect(hwnd(parent), &mut rect) }.context("获取标签页尺寸失败")?;
    let handle = RawWindowHandle::Win32(Win32WindowHandle::new(parent));
    let size = PhysicalSize::new(rect.right.max(1) as u32, rect.bottom.max(1) as u32);
    // SAFETY: 前面已验证 Win32 面板句柄，子窗口随面板销毁。
    Ok(unsafe { attrs.with_parent_window(Some(handle)) }
        .with_decorations(false)
        .with_resizable(false)
        .with_active(false)
        .with_position(winit::dpi::PhysicalPosition::new(0, 0))
        .with_inner_size(size))
}

fn child(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(raw) => Some(hwnd(raw.hwnd)),
        _ => None,
    }
}

pub(super) fn created(window: &Window) {
    if let Some(handle) = child(window) {
        // winit 0.30 仅在收到 WM_NCACTIVATE 后才将 WM_KILLFOCUS 转为 Focused(false)。
        // WS_CHILD 不会收到顶层激活消息。给自己的子窗口同步这一状态，不抢焦点。
        // SAFETY: 在窗口线程中向自己的 HWND 发送无指针的消息。
        unsafe { SendMessageW(handle, WM_NCACTIVATE, Some(WPARAM(1)), None) };
        info!(child = handle.0 as usize, "RDP 子窗口已创建");
    }
}

pub(super) fn focus(window: &Window) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetFocus(hwnd: HWND) -> HWND;
    }
    if let Some(handle) = child(window) {
        // SAFETY: 子窗口属于当前线程。只在用户按下鼠标时请求焦点。
        unsafe { SetFocus(handle) };
    }
}

pub(super) fn toggle(parent: NonZeroIsize) {
    // SAFETY: 宿主处理自定义的无参数消息，不传递跨进程指针。
    if let Err(e) =
        unsafe { PostMessageW(Some(hwnd(parent)), TOGGLE_FULLSCREEN, WPARAM(0), LPARAM(0)) }
    {
        warn!(%e, "向宿主请求全屏失败");
    }
}
