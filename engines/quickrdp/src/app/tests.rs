use super::*;

#[cfg(windows)]
#[test]
fn parent_handle_is_positive_decimal() {
    assert_eq!(embedded::parse_parent("300"), NonZeroIsize::new(300));
    for invalid in [
        "",
        "0",
        " 1",
        "+1",
        "-1",
        "0xff",
        "11abc",
        "9999999999999999999999999",
    ] {
        assert!(embedded::parse_parent(invalid).is_none());
    }
}

#[test]
fn maps_tab_shortcuts() {
    for index in 0..9_usize {
        let key_code = match index {
            0 => KeyCode::Digit1,
            1 => KeyCode::Digit2,
            2 => KeyCode::Digit3,
            3 => KeyCode::Digit4,
            4 => KeyCode::Digit5,
            5 => KeyCode::Digit6,
            6 => KeyCode::Digit7,
            7 => KeyCode::Digit8,
            _ => KeyCode::Digit9,
        };
        assert_eq!(tab_shortcut(key_code), Some(TabAction::Select(index)));
    }
    assert_eq!(tab_shortcut(KeyCode::ArrowLeft), Some(TabAction::Prev));
    assert_eq!(tab_shortcut(KeyCode::PageUp), Some(TabAction::Prev));
    assert_eq!(tab_shortcut(KeyCode::ArrowRight), Some(TabAction::Next));
    assert_eq!(tab_shortcut(KeyCode::PageDown), Some(TabAction::Next));
    assert_eq!(tab_shortcut(KeyCode::KeyA), None);
}

#[test]
fn fits_window_size_to_local_monitor() {
    // 2K 远端在 2K 本机：内容区占显示器 80%。
    assert_eq!(
        fitted_window_inner_size(2560, 1440, Some(PhysicalSize::new(2560, 1440)), 0),
        PhysicalSize::new(2048, 1152)
    );
    // 2K 远端在 1080p 本机：等比缩到 1536x864，不会超出屏幕。
    assert_eq!(
        fitted_window_inner_size(2560, 1440, Some(PhysicalSize::new(1920, 1080)), 0),
        PhysicalSize::new(1536, 864)
    );
    // 多屏带标签栏：可用高度先扣除标签栏。
    assert_eq!(
        fitted_window_inner_size(2560, 1440, Some(PhysicalSize::new(1920, 1080)), 32),
        PhysicalSize::new(1479, 864)
    );
    // 远端比本机小：允许放大，但最多 1.25 倍避免过小/过度放大。
    assert_eq!(
        fitted_window_inner_size(1280, 800, Some(PhysicalSize::new(3840, 2160)), 0),
        PhysicalSize::new(1600, 1000)
    );
    // 拿不到显示器信息时退回远端原生尺寸 + 标签栏。
    assert_eq!(
        fitted_window_inner_size(1280, 800, None, 32),
        PhysicalSize::new(1280, 832)
    );
}

#[test]
fn split_panels_map_mouse_to_their_own_desktop_regions() {
    use crate::screens::{ScreenLayout, ScreenSpec};
    let layout = ScreenLayout::from_specs(&[
        ScreenSpec {
            width: 1920,
            height: 1080,
            scale: 125,
        },
        ScreenSpec {
            width: 1280,
            height: 720,
            scale: 100,
        },
    ])
    .unwrap();
    let first = layout.bounds(0);
    let second = layout.bounds(1);
    let size = PhysicalSize::new(960, 600); // 顶部和底部各有 30px 黑边。
    let a = screen_position((480., 300.), size, 0, first).unwrap();
    assert_eq!((a.x, a.y), (960, 540));
    let b = screen_position((480., 300.), size, 0, second).unwrap();
    assert_eq!((b.x, b.y), (1920 + 640, 360));
    assert!(screen_position((480., 29.), size, 0, second).is_none());
    let left = screen_position((0., 30.), size, 0, second).unwrap();
    assert_eq!((left.x, left.y), (1920, 0));
}
