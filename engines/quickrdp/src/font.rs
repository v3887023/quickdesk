//! 基于 fontdue 的轻量文本光栅化：加载系统字体（优先中文字体），把文字以 alpha 混合写入 0RGB 缓冲。

#[cfg(windows)]
use std::collections::HashMap;

#[cfg(windows)]
use tracing::{debug, info, warn};

#[cfg(windows)]
use fontdue::{Font, FontSettings};

/// Windows 上的候选字体（按优先级）：路径与 TTC 内的字体索引。
#[cfg(windows)]
const FONT_CANDIDATES: &[(&str, u32)] = &[
    (r"C:\Windows\Fonts\msyh.ttc", 1),   // 微软雅黑 UI
    (r"C:\Windows\Fonts\msyh.ttc", 0),   // 微软雅黑
    (r"C:\Windows\Fonts\simsun.ttc", 0), // 宋体
    (r"C:\Windows\Fonts\segoeui.ttf", 0),
    (r"C:\Windows\Fonts\arial.ttf", 0),
];

#[cfg(windows)]
type GlyphCache = HashMap<(char, u32), (fontdue::Metrics, Vec<u8>)>;

/// 文本渲染器：缓存已光栅化的字形位图，供标签栏等界面元素复用。
pub struct TextRenderer {
    #[cfg(windows)]
    font: Option<Font>,
    #[cfg(windows)]
    glyphs: GlyphCache,
}

impl TextRenderer {
    /// 加载系统字体；全部候选都失败时仍可用（只是不绘制文字）。
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            let font = load_system_font();
            if font.is_none() {
                warn!("未能加载任何系统字体，界面标签将不显示文字");
            }
            Self {
                font,
                glyphs: HashMap::new(),
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// 文本在给定字号（像素）下的排版宽度。
    pub fn measure(&mut self, text: &str, px: u32) -> u32 {
        #[cfg(windows)]
        {
            let Some(font) = &self.font else {
                // 没有字体时按每字符约 0.6 em 估算，保证标签仍可点击。
                return (text.chars().count() as f32 * px as f32 * 0.6).ceil() as u32;
            };
            let mut width = 0.0_f32;
            for ch in text.chars() {
                width += font.metrics(ch, px as f32).advance_width;
            }
            width.ceil() as u32
        }
        #[cfg(not(windows))]
        {
            let _ = text;
            px * 6
        }
    }

    /// 以垂直居中方式绘制单行文本：`x` 为左边界，`center_y` 为文本视觉中心，`color` 为 0RGB。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &mut self,
        text: &str,
        x: i32,
        center_y: i32,
        px: u32,
        color: u32,
        dst: &mut [u32],
        dst_width: u32,
        dst_height: u32,
    ) {
        #[cfg(windows)]
        {
            if self.font.is_none() {
                return;
            }
            // 用参考字形的度量计算基线，使文本视觉中心落在 center_y 上。
            let (ref_metrics, _) = self
                .glyph('中', px)
                .or_else(|| self.glyph('M', px))
                .unwrap_or_else(|| {
                    let metrics = self.font.as_ref().map(|font| font.metrics('M', px as f32));
                    (metrics.unwrap_or_default(), Vec::new())
                });
            let baseline = center_y + ref_metrics.ymin + ref_metrics.height as i32 / 2;

            let mut pen_x = x;
            for ch in text.chars() {
                let Some((metrics, bitmap)) = self.glyph(ch, px) else {
                    continue;
                };
                let advance = metrics.advance_width.round() as i32;
                // fontdue 的 ymin 以基线为原点、向上为正；位图第一行位于基线上方 ymin + height。
                let glyph_left = pen_x + metrics.xmin;
                let glyph_top = baseline - (metrics.ymin + metrics.height as i32);
                blend_glyph(
                    &bitmap,
                    metrics.width,
                    metrics.height,
                    glyph_left,
                    glyph_top,
                    color,
                    dst,
                    dst_width,
                    dst_height,
                );
                pen_x += advance;
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (text, x, center_y, px, color, dst, dst_width, dst_height);
        }
    }

    #[cfg(windows)]
    fn glyph(&mut self, ch: char, px: u32) -> Option<(fontdue::Metrics, Vec<u8>)> {
        if let Some(cached) = self.glyphs.get(&(ch, px)) {
            return Some(cached.clone());
        }
        let font = self.font.as_ref()?;
        let (metrics, bitmap) = font.rasterize(ch, px as f32);
        self.glyphs.insert((ch, px), (metrics, bitmap.clone()));
        Some((metrics, bitmap))
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

/// 把单个字形位图（覆盖度 alpha）混合进 0RGB 目标缓冲。
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
fn blend_glyph(
    bitmap: &[u8],
    width: usize,
    height: usize,
    left: i32,
    top: i32,
    color: u32,
    dst: &mut [u32],
    dst_width: u32,
    dst_height: u32,
) {
    if width == 0 || height == 0 || bitmap.len() < width * height {
        return;
    }
    let (dst_w, dst_h) = (dst_width as i32, dst_height as i32);
    let fg_r = (color >> 16) & 0xFF;
    let fg_g = (color >> 8) & 0xFF;
    let fg_b = color & 0xFF;

    for row in 0..height {
        let y = top + row as i32;
        if y < 0 || y >= dst_h {
            continue;
        }
        for col in 0..width {
            let coverage = bitmap[row * width + col];
            if coverage == 0 {
                continue;
            }
            let x = left + col as i32;
            if x < 0 || x >= dst_w {
                continue;
            }
            let alpha = u32::from(coverage);
            let inv = 255 - alpha;
            let index = (y as u32 * dst_width + x as u32) as usize;
            let bg = dst[index];
            let bg_r = (bg >> 16) & 0xFF;
            let bg_g = (bg >> 8) & 0xFF;
            let bg_b = bg & 0xFF;
            let r = (fg_r * alpha + bg_r * inv) / 255;
            let g = (fg_g * alpha + bg_g * inv) / 255;
            let b = (fg_b * alpha + bg_b * inv) / 255;
            dst[index] = (r << 16) | (g << 8) | b;
        }
    }
}

#[cfg(windows)]
fn load_system_font() -> Option<fontdue::Font> {
    for &(path, index) in FONT_CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let settings = FontSettings {
            collection_index: index,
            load_substitutions: false,
            ..Default::default()
        };
        match fontdue::Font::from_bytes(bytes, settings) {
            Ok(font) => {
                info!(path, index, "已加载界面字体");
                return Some(font);
            }
            Err(error) => debug!(path, index, ?error, "加载字体失败"),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blends_glyph_into_buffer() {
        let mut dst = vec![0u32; 4 * 3];
        // 2x2 全不透明字形。
        blend_glyph(
            &[255, 255, 255, 255],
            2,
            2,
            1,
            1,
            0x00FF_8040,
            &mut dst,
            4,
            3,
        );
        assert_eq!(dst[0], 0);
        assert_eq!(dst[4 + 1], 0x00FF_8040);
        assert_eq!(dst[4 + 2], 0x00FF_8040);
        assert_eq!(dst[2 * 4 + 2], 0x00FF_8040);
        assert_eq!(dst[2 * 4 + 3], 0);
    }

    #[cfg(windows)]
    #[test]
    fn loads_font_and_measures_text() {
        let mut renderer = TextRenderer::new();
        // 测试机是 Windows，应至少加载到一种字体。
        assert!(renderer.font.is_some(), "未能加载任何系统字体");
        let width = renderer.measure("屏幕 1  1280x800@150%", 15);
        assert!(width > 50, "文本宽度异常: {width}");
        let mut dst = vec![0u32; 400 * 32];
        renderer.draw_centered(
            "屏幕 1  1280x800@150%",
            4,
            16,
            15,
            0x00FF_FFFF,
            &mut dst,
            400,
            32,
        );
        assert!(dst.iter().any(|&px| px != 0), "文字未绘制到缓冲");
    }
}
