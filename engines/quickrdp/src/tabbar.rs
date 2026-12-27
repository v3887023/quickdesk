//! 多虚拟屏标签栏：几何计算、命中测试与绘制（直接写入 0RGB 窗口缓冲）。

use tracing::debug;

use crate::font::TextRenderer;
use crate::screens::ScreenLayout;

/// 标签栏的逻辑高度（像素），实际高度按窗口 DPI 缩放。
pub const TAB_BAR_HEIGHT: u32 = 32;
/// 标签内左右留白（逻辑像素）。
const TAB_PADDING_X: u32 = 14;
/// 标签最小宽度（逻辑像素）。
const TAB_MIN_WIDTH: u32 = 120;
/// 相邻标签之间的间隔（逻辑像素）。
const TAB_GAP: u32 = 2;
/// 标签文字字号（逻辑像素）。
const TAB_FONT_SIZE: u32 = 14;

const COLOR_BAR_BG: u32 = 0x0018_1A1F;
const COLOR_TAB_ACTIVE: u32 = 0x002F_6FEB;
const COLOR_TAB_INACTIVE: u32 = 0x0028_2B32;
const COLOR_TEXT_ACTIVE: u32 = 0x00FF_FFFF;
const COLOR_TEXT_INACTIVE: u32 = 0x00C8_CDD7;

#[derive(Debug, Clone)]
struct Tab {
    label: String,
    x: u32,
    width: u32,
}

/// 标签栏：保存每个标签的文字与矩形范围，负责绘制与点击命中测试。
#[derive(Debug)]
pub struct TabBar {
    height: u32,
    font_px: u32,
    padding_x: u32,
    tabs: Vec<Tab>,
    active: usize,
}

impl TabBar {
    /// 根据布局和窗口 DPI 缩放构建标签栏（标签按文字宽度自适应）。
    pub fn new(layout: &ScreenLayout, font: &mut TextRenderer, scale_factor: f64) -> Self {
        let scale = scale_factor.max(1.0);
        let scale_px = |value: u32| -> u32 { (f64::from(value) * scale).round().max(1.0) as u32 };
        let height = scale_px(TAB_BAR_HEIGHT);
        let font_px = scale_px(TAB_FONT_SIZE);
        let padding_x = scale_px(TAB_PADDING_X);
        let min_width = scale_px(TAB_MIN_WIDTH);
        let gap = scale_px(TAB_GAP);

        let mut tabs = Vec::with_capacity(layout.len());
        let mut x = 0_u32;
        for (index, screen) in layout.screens().iter().enumerate() {
            let label = format!("屏幕 {}  {}", index + 1, screen.label());
            let text_width = font.measure(&label, font_px);
            let width = (text_width + padding_x * 2).max(min_width);
            debug!(index, %label, width, "虚拟屏标签");
            tabs.push(Tab { label, x, width });
            x = x.saturating_add(width).saturating_add(gap);
        }

        Self {
            height,
            font_px,
            padding_x,
            tabs,
            active: 0,
        }
    }

    /// 标签栏高度（物理像素）。
    pub fn height(&self) -> u32 {
        self.height
    }

    /// 更新当前激活的标签下标。
    pub fn set_active(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// 当前激活的标签下标（用于测试与调试）。
    pub fn active(&self) -> usize {
        self.active
    }

    /// 坐标是否落在标签栏范围内。
    pub fn contains_y(&self, y: f64) -> bool {
        y >= 0.0 && y < f64::from(self.height)
    }

    /// 命中测试：坐标落在某个标签内时返回其下标。
    pub fn tab_at(&self, x: f64, y: f64) -> Option<usize> {
        if !self.contains_y(y) {
            return None;
        }
        let x = x.max(0.0);
        self.tabs
            .iter()
            .position(|tab| x >= f64::from(tab.x) && x < f64::from(tab.x + tab.width))
    }

    /// 绘制标签栏到窗口缓冲顶部（`dst` 为完整窗口缓冲，0RGB）。
    pub fn draw(&self, font: &mut TextRenderer, dst: &mut [u32], dst_width: u32, dst_height: u32) {
        let height = self.height.min(dst_height);
        let width = dst_width as usize;
        if width == 0 || height == 0 || dst.len() < width * dst_height as usize {
            return;
        }

        // 标签栏底色。
        dst[..width * height as usize].fill(COLOR_BAR_BG);

        let center_y = (height / 2) as i32;
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = index == self.active;
            let background = if active {
                COLOR_TAB_ACTIVE
            } else {
                COLOR_TAB_INACTIVE
            };
            fill_rect(
                dst, dst_width, dst_height, tab.x, 0, tab.width, height, background,
            );
            let text_color = if active {
                COLOR_TEXT_ACTIVE
            } else {
                COLOR_TEXT_INACTIVE
            };
            font.draw_centered(
                &tab.label,
                (tab.x + self.padding_x) as i32,
                center_y,
                self.font_px,
                text_color,
                dst,
                dst_width,
                dst_height,
            );
        }
    }
}

/// 把 `dst` 中的矩形区域填充为纯色（自动裁剪到缓冲范围）。
#[allow(clippy::too_many_arguments)]
fn fill_rect(
    dst: &mut [u32],
    dst_width: u32,
    dst_height: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    color: u32,
) {
    let left = x.min(dst_width) as usize;
    let right = x.saturating_add(width).min(dst_width) as usize;
    let top = y.min(dst_height) as usize;
    let bottom = y.saturating_add(height).min(dst_height) as usize;
    if left >= right || top >= bottom {
        return;
    }
    let stride = dst_width as usize;
    for row in top..bottom {
        dst[row * stride + left..row * stride + right].fill(color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{ScreenSpec, parse_screen_spec};

    fn test_layout() -> ScreenLayout {
        ScreenLayout::from_specs(&[
            parse_screen_spec("1280x800@150").unwrap(),
            parse_screen_spec("1024x768").unwrap(),
            ScreenSpec {
                width: 800,
                height: 600,
                scale: 100,
            },
        ])
        .unwrap()
    }

    #[test]
    fn builds_tabs_and_hit_tests_them() {
        let layout = test_layout();
        let mut font = TextRenderer::new();
        let bar = TabBar::new(&layout, &mut font, 1.0);
        assert_eq!(bar.height(), TAB_BAR_HEIGHT);
        assert!(bar.contains_y(0.0));
        assert!(bar.contains_y(f64::from(TAB_BAR_HEIGHT) - 0.5));
        assert!(!bar.contains_y(f64::from(TAB_BAR_HEIGHT)));

        // 每个标签自身范围内都能命中。
        let mut start = 0.0_f64;
        for (index, tab) in bar.tabs.iter().enumerate() {
            assert_eq!(tab.x as f64, start, "标签 {index} 起点不连续");
            assert!(tab.width >= TAB_MIN_WIDTH);
            assert_eq!(bar.tab_at(start + 1.0, 10.0), Some(index));
            start = f64::from(tab.x + tab.width + TAB_GAP);
        }
        // 标签间的空隙与标签栏外部不命中。
        let first_end = f64::from(bar.tabs[0].x + bar.tabs[0].width);
        assert_eq!(bar.tab_at(first_end + 0.5, 10.0), None);
        assert_eq!(bar.tab_at(5.0, f64::from(TAB_BAR_HEIGHT) + 1.0), None);
    }

    #[test]
    fn draws_bar_background_and_active_tab() {
        let layout = test_layout();
        let mut font = TextRenderer::new();
        let mut bar = TabBar::new(&layout, &mut font, 1.0);
        bar.set_active(1);
        assert_eq!(bar.active(), 1);

        let (width, height) = (1600_u32, 80_u32);
        let mut dst = vec![0x0012_3456_u32; (width * height) as usize];
        bar.draw(&mut font, &mut dst, width, height);

        // 第一行是标签栏：第一个标签为非激活色，第二个标签为激活色。
        assert_eq!(dst[0], COLOR_TAB_INACTIVE);
        assert_eq!(dst[bar.tabs[1].x as usize + 2], COLOR_TAB_ACTIVE);
        // 标签栏下方内容区保持原样。
        assert_eq!(
            dst[(TAB_BAR_HEIGHT as usize + 2) * width as usize],
            0x0012_3456
        );
    }

    #[test]
    fn scales_with_dpi() {
        let layout = test_layout();
        let mut font = TextRenderer::new();
        let bar = TabBar::new(&layout, &mut font, 1.5);
        assert_eq!(bar.height(), 48);
        assert!(bar.contains_y(47.0));
        assert!(!bar.contains_y(48.0));
    }
}
