//! 本机显示器信息探测：读取主显示器的物理分辨率与有效 DPI（Windows 缩放比例），
//! 供未显式指定 `--screen` 时自动生成与家里显示器匹配的远端虚拟屏规格。

use crate::screens::ScreenSpec;

/// 把显示器有效 DPI 换算成 RDP 的 `desktopScaleFactor` 百分比（96 DPI = 100%）。
pub fn scale_percent_from_dpi(dpi: u32) -> u32 {
    if dpi == 0 {
        return ScreenSpec::DEFAULT_SCALE;
    }
    ((dpi as f64 * 100.0 / 96.0).round() as u32).clamp(100, 500)
}

/// 由物理分辨率与有效 DPI 构造虚拟屏规格；尺寸裁剪到 `--screen` 允许的范围。
pub fn spec_from_monitor(width: i32, height: i32, dpi: u32) -> Option<ScreenSpec> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let width = (width as u32).clamp(200, 7680) as u16;
    let height = (height as u32).clamp(200, 4320) as u16;
    Some(ScreenSpec {
        width,
        height,
        scale: scale_percent_from_dpi(dpi),
    })
}

/// 探测本机主显示器的物理分辨率与缩放比例；非 Windows 平台返回 `None`。
#[cfg(windows)]
pub fn local_primary_spec() -> Option<ScreenSpec> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForSystem,
        MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    use windows::core::BOOL;

    struct Search {
        primary: Option<(i32, i32, u32)>,
        first: Option<(i32, i32, u32)>,
    }

    unsafe extern "system" fn collect(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        // SAFETY: lparam 是下面传入的 &mut Search，回调在本次 EnumDisplayMonitors 调用期间同步执行。
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut info = MONITORINFO {
            cbSize: core::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: info 是有效的 MONITORINFO 且已填写 cbSize。
        if unsafe { GetMonitorInfoW(hmonitor, &mut info) }.as_bool() {
            let width = info.rcMonitor.right - info.rcMonitor.left;
            let height = info.rcMonitor.bottom - info.rcMonitor.top;
            if width > 0 && height > 0 {
                let mut dpi_x = 0u32;
                let mut dpi_y = 0u32;
                // SAFETY: hmonitor 来自系统枚举，dpi_x/dpi_y 为有效可写指针。
                let dpi = if unsafe {
                    GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y)
                }
                .is_ok()
                    && dpi_x > 0
                {
                    dpi_x
                } else {
                    // SAFETY: GetDpiForSystem 无参数、可随时调用。
                    unsafe { GetDpiForSystem() }.max(96)
                };
                let candidate = (width, height, dpi);
                if info.dwFlags & MONITORINFOF_PRIMARY != 0 {
                    search.primary = Some(candidate);
                }
                if search.first.is_none() {
                    search.first = Some(candidate);
                }
            }
        }
        BOOL(1)
    }

    // 拿到物理像素坐标与真实有效 DPI；若进程已经设置过 DPI 感知则忽略这里的失败。
    // SAFETY: 只设置当前进程的 DPI 感知模式。
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let mut search = Search {
        primary: None,
        first: None,
    };
    // SAFETY: 回调同步执行，search 在整个枚举期间存活。
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&mut search as *mut Search) as isize),
        )
    };
    let (width, height, dpi) = search.primary.or(search.first)?;
    spec_from_monitor(width, height, dpi)
}

#[cfg(not(windows))]
pub fn local_primary_spec() -> Option<ScreenSpec> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_dpi_to_scale_percent() {
        assert_eq!(scale_percent_from_dpi(96), 100);
        assert_eq!(scale_percent_from_dpi(120), 125);
        assert_eq!(scale_percent_from_dpi(144), 150);
        assert_eq!(scale_percent_from_dpi(168), 175);
        assert_eq!(scale_percent_from_dpi(192), 200);
        assert_eq!(scale_percent_from_dpi(0), 100);
        assert_eq!(scale_percent_from_dpi(96 * 6), 500);
    }

    #[test]
    fn builds_spec_from_monitor() {
        assert_eq!(
            spec_from_monitor(2560, 1440, 144),
            Some(ScreenSpec {
                width: 2560,
                height: 1440,
                scale: 150
            })
        );
        assert_eq!(spec_from_monitor(0, 1080, 96), None);
        assert_eq!(
            spec_from_monitor(10000, 5000, 96),
            Some(ScreenSpec {
                width: 7680,
                height: 4320,
                scale: 100
            })
        );
    }
}
