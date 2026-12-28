//! 仅在 Windows 主线程管理本进程创建的面板。画面始终由独立渲染进程的子窗口绘制。
use anyhow::{ensure, Context, Result};
use std::ptr::null_mut;
use tauri::AppHandle;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{EnableWindow, GetCapture, ReleaseCapture, SetCapture, SetFocus},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub(super) async fn ui<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(work());
    })?;
    rx.await.context("主窗口线程已退出")?
}

// 仅接收本地窗口动作，确认面板处于前台，再交给工作区核查活动标签。
unsafe extern "system" fn panel_proc(
    hwnd: HWND,
    msg: u32,
    w: usize,
    l: isize,
    _: usize,
    _: usize,
) -> isize {
    if msg == WM_NCDESTROY {
        RemovePropW(hwnd, super::keys::PROPERTY.as_ptr());
    }
    if msg == super::keys::MESSAGE || msg == WM_APP + 0x471 {
        let code = if msg == super::keys::MESSAGE { w } else { 1 };
        let root = GetAncestor(hwnd, GA_ROOT);
        if matches!(code,1..=4|11..=19)
            && GetForegroundWindow() == root
            && IsIconic(root) == 0
            && IsWindowVisible(hwnd) != 0
        {
            super::post(super::Signal::Shortcut(hwnd as isize, code));
        }
        return 0;
    }
    DefSubclassProc(hwnd, msg, w, l)
}

// 只在本次标签拖动期间接管工作区窗口，不干预后续的标题栏拖动和调整大小。
unsafe extern "system" fn drag_proc(
    hwnd: HWND,
    msg: u32,
    w: usize,
    l: isize,
    _: usize,
    _: usize,
) -> isize {
    if msg == WM_LBUTTONUP && GetCapture() == hwnd {
        let mut point = POINT {
            x: l as i16 as i32,
            y: (l >> 16) as i16 as i32,
        };
        if ClientToScreen(hwnd, &mut point) != 0 {
            super::post(super::Signal::DragEnd(
                hwnd as isize,
                Some((point.x, point.y)),
            ));
        }
        ReleaseCapture();
        return 0;
    }
    if msg == WM_CAPTURECHANGED {
        RemoveWindowSubclass(hwnd, Some(drag_proc), 1);
        super::post(super::Signal::DragEnd(hwnd as isize, None));
    }
    if (msg == WM_CANCELMODE || (msg == WM_KEYDOWN && w == 27)) && GetCapture() == hwnd {
        ReleaseCapture();
        return 0;
    }
    DefSubclassProc(hwnd, msg, w, l)
}

// WebView2 在原生画面处被裁剪。越过拖动阈值后由当前窗口接管本次鼠标捕获。
pub(super) fn capture(window: isize) -> Result<bool> {
    // SAFETY: 仅接管同一前台窗口内已开始的拖动，松手后到达的异步请求无效。
    unsafe {
        let h = window as HWND;
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if h.is_null()
            || GetForegroundWindow() != h
            || GetGUIThreadInfo(0, &mut info) == 0
            || info.hwndCapture.is_null()
            || GetAncestor(info.hwndCapture, GA_ROOT) != h
        {
            return Ok(false);
        }
        // 空白页没有远端子窗口，捕获落在本应用拥有的工作区窗口上。
        if SetWindowSubclass(h, Some(drag_proc), 1, 0) == 0 {
            return Ok(false);
        }
        SetCapture(h);
        if GetCapture() != h {
            RemoveWindowSubclass(h, Some(drag_proc), 1);
            return Ok(false);
        }
        SetFocus(h);
        Ok(true)
    }
}

// 每条连接独有的隐藏父窗口。登录期间还没有可见标签，用户关掉其他窗口也不会销毁这些面板。
pub(super) struct Panels {
    app: AppHandle,
    pub holder: isize,
    pub handles: Vec<isize>,
}

impl Drop for Panels {
    fn drop(&mut self) {
        let holder = self.holder;
        let handles = std::mem::take(&mut self.handles);
        let _ = self.app.run_on_main_thread(move || {
            // SAFETY: 只释放本次会话创建、仍由当前进程持有的面板，隐藏父窗口最后释放。
            unsafe {
                for h in handles.into_iter().chain([holder]) {
                    let mut owner = 0;
                    GetWindowThreadProcessId(h as HWND, &mut owner);
                    if owner == std::process::id() {
                        DestroyWindow(h as HWND);
                    }
                }
            }
        });
    }
}

pub(super) fn create(app: AppHandle) -> Result<Panels> {
    // SAFETY: 顶层窗口不可见且不激活，生存期由 Panels 管理。
    let parent = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            windows_sys::core::w!("STATIC"),
            std::ptr::null(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            1280,
            720,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null(),
        )
    };
    ensure!(!parent.is_null(), "创建会话窗口失败");
    let mut panels = Panels {
        app,
        holder: parent as isize,
        handles: Vec::with_capacity(4),
    };
    for _ in 0..4 {
        // SAFETY: 所有面板起初归本会话的隐藏父窗口所有。
        unsafe {
            let panel = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                std::ptr::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1280,
                720,
                parent,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            ensure!(
                !panel.is_null() && SetWindowSubclass(panel, Some(panel_proc), 1, 0) != 0,
                "创建原生画面面板失败"
            );
            panels.handles.push(panel as isize);
        }
    }
    Ok(panels)
}

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub panel: isize,
    pub parent: isize,
    pub visible: bool,
    pub fullscreen: bool,
    pub bar_fraction: f64,
    pub modal: bool,
    pub hole: Option<[f64; 4]>,
    pub focus: bool,
}

fn panel_height(visible_bottom: i32, top: i32, fullscreen: bool) -> i32 {
    (visible_bottom - if fullscreen { 0 } else { top }).max(1)
}

// WebView2 的合成层可能盖住 Z 序更高的 GDI 子窗口。用互补区域同时控制绘制和命中。
// WRY 的内部窗口类只在这个 Windows Dev 适配器中使用，升级 WRY 时复测。
unsafe fn regions(
    panel: HWND,
    web: HWND,
    area: RECT,
    client: RECT,
    rect: Option<[f64; 4]>,
    scale: f64,
) -> bool {
    let video = CreateRectRgn(area.left, area.top, area.right, area.bottom);
    let browser = CreateRectRgn(0, 0, client.right, client.bottom);
    let mut ok = !video.is_null() && !browser.is_null();
    if let Some([x, y, w, h]) = rect {
        let px = |n: f64| (n * scale).round() as i32;
        let hole = CreateRectRgn(px(x) - 1, px(y) - 1, px(x + w) + 1, px(y + h) + 1);
        ok = ok && !hole.is_null() && CombineRgn(video, video, hole, RGN_DIFF) != 0;
        if !hole.is_null() {
            DeleteObject(hole);
        }
    }
    ok = ok
        && CombineRgn(browser, browser, video, RGN_DIFF) != 0
        && OffsetRgn(video, -area.left, -area.top) != 0;
    // SetWindowRgn 成功才转交区域的所有权。
    let applied = ok && SetWindowRgn(panel, video, 1) != 0;
    if !applied && !video.is_null() {
        DeleteObject(video);
    }
    if applied && SetWindowRgn(web, browser, 1) != 0 {
        return true;
    }
    if !browser.is_null() {
        DeleteObject(browser);
    }
    false
}

pub(super) fn cursor() -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: 仅在本应用拖动标签期间读取指针位置。
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

pub(super) fn show_browser(parent: isize) {
    // SAFETY: 参数来自本进程保存的工作区，空白页需恢复 WebView 完整的绘制和点击区域。
    unsafe {
        let web = FindWindowExW(
            parent as HWND,
            null_mut(),
            windows_sys::core::w!("WRY_WEBVIEW"),
            std::ptr::null(),
        );
        if !web.is_null() {
            SetWindowRgn(web, null_mut(), 1);
        }
    }
}

unsafe fn renderer(panel: HWND, engine: u32) -> Option<HWND> {
    let child = GetWindow(panel, GW_CHILD);
    let mut pid = 0;
    GetWindowThreadProcessId(child, &mut pid);
    (!child.is_null() && pid == engine && GetParent(child) == panel).then_some(child)
}

pub(super) fn mac_cursor(panel: isize, engine: u32, style: u8) -> Result<()> {
    ensure!(engine != 0 && style <= 2, "Mac 光标设置无效");
    // SAFETY: 面板来自本会话，按 PID 和父窗口校验后仅传递样式编号。
    unsafe {
        let child = renderer(panel as HWND, engine).context("Mac 画面已关闭")?;
        ensure!(
            PostMessageW(child, WM_APP + 0x473, style as usize, 0) != 0,
            "无法更新 Mac 光标"
        );
    }
    Ok(())
}

pub(super) fn quickview_sas(panel: isize, engine: u32) -> Result<()> {
    ensure!(engine != 0, "QuickView 会话未就绪");
    // SAFETY: 面板来自本会话，按 PID 和父窗口校验后仅投递 Ctrl+Alt+Del 指令。
    unsafe {
        let child = renderer(panel as HWND, engine).context("QuickView 画面已关闭")?;
        ensure!(
            PostMessageW(child, WM_APP + 0x474, 0, 0) != 0,
            "无法发送 Ctrl+Alt+Del"
        );
    }
    Ok(())
}

pub(super) fn quickview_privacy(panel: isize, engine: u32, enabled: bool) -> Result<()> {
    ensure!(engine != 0, "QuickView 会话未就绪");
    // SAFETY: 面板来自本会话，按 PID 和父窗口校验后仅投递隐私屏开关状态。
    unsafe {
        let child = renderer(panel as HWND, engine).context("QuickView 画面已关闭")?;
        ensure!(
            PostMessageW(child, WM_APP + 0x475, usize::from(enabled), 0) != 0,
            "无法切换隐私屏"
        );
    }
    Ok(())
}

pub(super) fn quickview_bitrate(panel: isize, engine: u32, kbps: u32) -> Result<()> {
    ensure!(
        engine != 0 && (kbps == 0 || (1000..=40000).contains(&kbps)),
        "无效的码率设置"
    );
    // SAFETY: 面板来自本会话，按 PID 和父窗口校验后仅投递目标码率 (kbps)。
    unsafe {
        let child = renderer(panel as HWND, engine).context("QuickView 画面已关闭")?;
        ensure!(
            PostMessageW(child, WM_APP + 0x476, kbps as usize, 0) != 0,
            "无法更新画质码率"
        );
    }
    Ok(())
}

pub(super) fn check_renderers(panels: &[isize], engine: u32) -> Result<()> {
    // SAFETY: 面板来自当前会话。只读核实每个已声明屏幕的子窗口属于启动的渲染进程。
    for &panel in panels {
        ensure!(
            unsafe { renderer(panel as HWND, engine) }.is_some(),
            "渲染窗口已退出或归属不符"
        );
    }
    Ok(())
}

pub(super) fn arrange(placements: Vec<Placement>, engine: u32, bindings: u64) -> Result<()> {
    // SAFETY: 句柄不从前端接收。每次转移前检查进程及父子关系。
    unsafe {
        for p in placements {
            let panel = p.panel as HWND;
            let parent = p.parent as HWND;
            let mut pid = 0;
            GetWindowThreadProcessId(panel, &mut pid);
            ensure!(pid == std::process::id(), "工作区面板失效");
            let key = super::keys::PROPERTY.as_ptr();
            let bindings = if p.fullscreen && p.visible && !p.modal {
                bindings | super::keys::FULLSCREEN_SYSTEM_KEYS
            } else {
                bindings
            };
            if GetPropW(panel, key) as usize != bindings as usize {
                ensure!(
                    SetPropW(panel, key, bindings as usize as _) != 0,
                    "无法更新面板快捷键"
                );
            }
            GetWindowThreadProcessId(parent, &mut pid);
            ensure!(pid == std::process::id(), "目标窗口已退出");
            if GetParent(panel) != parent {
                ShowWindow(panel, SW_HIDE);
                SetParent(panel, parent);
                ensure!(GetParent(panel) == parent, "转移屏幕失败");
            }
            if !p.visible {
                ShowWindow(panel, SW_HIDE);
                continue;
            }
            // 旧进程可能先销毁子窗口，随后管道才通知会话退出。勿让它中断其他设备的布局。
            let Some(child) = renderer(panel, engine) else {
                ShowWindow(panel, SW_HIDE);
                continue;
            };
            if IsIconic(parent) != 0 {
                continue;
            }
            let mut area: RECT = std::mem::zeroed();
            ensure!(GetClientRect(parent, &mut area) != 0, "无法获取画面区域");
            let client = area;
            let web = FindWindowExW(
                parent,
                null_mut(),
                windows_sys::core::w!("WRY_WEBVIEW"),
                std::ptr::null(),
            );
            ensure!(!web.is_null(), "未找到 WebView 宿主");
            let scale = GetDpiForWindow(parent) as f64 / 96.;
            let edge = if p.fullscreen || IsZoomed(parent) != 0 {
                0
            } else {
                (4. * scale).round() as i32
            };
            area.left = edge;
            area.right -= edge;
            area.bottom -= edge;
            area.top = (46. * scale * p.bar_fraction).round() as i32;
            let w = (area.right - area.left).max(1);
            // The parent clips the shifted panel. A fullscreen renderer retains its viewport.
            let h = panel_height(area.bottom, area.top, p.fullscreen);
            // 覆盖层显示时禁止鼠标和键盘落到远端，保留周围的实时画面。
            EnableWindow(panel, (!p.modal) as i32);
            if (p.modal && p.hole.is_none()) || !regions(panel, web, area, client, p.hole, scale) {
                SetWindowRgn(web, null_mut(), 1);
                ShowWindow(panel, SW_HIDE);
                continue;
            }
            SetWindowPos(
                panel,
                HWND_TOP,
                area.left,
                area.top,
                w,
                h,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
            SetWindowPos(child, HWND_TOP, 0, 0, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
            InvalidateRect(child, std::ptr::null(), 0);
            if p.focus && !p.modal && GetForegroundWindow() == parent {
                SetFocus(child);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn fullscreen_toolbar_keeps_the_renderer_height() {
    for top in [0, 23, 46, 58, 69] {
        assert_eq!(panel_height(1080, top, true), 1080);
        assert_eq!(panel_height(1080, top, false), 1080 - top);
    }
}

pub(super) fn client_point(parent: isize, point: Option<(i32, i32)>) -> Option<(f64, f64, f64)> {
    let hwnd = parent as HWND;
    // SAFETY: 只读查询应用持有的窗口，失效、最小化或不可见时不参与命中。
    unsafe {
        if IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
            return None;
        }
        let mut pos = POINT { x: 0, y: 0 };
        let mut area: RECT = std::mem::zeroed();
        if let Some((x, y)) = point {
            pos = POINT { x, y };
        } else if GetForegroundWindow() != hwnd || GetCursorPos(&mut pos) == 0 {
            return None;
        }
        if ScreenToClient(hwnd, &mut pos) == 0 || GetClientRect(hwnd, &mut area) == 0 {
            return None;
        }
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            return None;
        }
        let s = 96. / dpi as f64;
        Some((pos.x as f64 * s, pos.y as f64 * s, area.right as f64 * s))
    }
}
