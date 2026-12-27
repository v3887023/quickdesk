//! 网络线程与界面线程共享的帧缓冲：保存远程桌面像素，并负责缩放绘制到窗口缓冲。

use std::sync::Mutex;

use ironrdp::pdu::geometry::InclusiveRectangle;
use ironrdp::session::image::DecodedImage;

/// 远程桌面拼接画面中的一块源区域（某个虚拟屏的范围）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// 源画面在窗口内容区中等比居中后的目标矩形（物理像素，相对内容区左上角）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    /// 把 `src_width x src_height` 等比例缩放到能放进 `area_width x area_height` 的最大尺寸并居中。
    /// 宽高比不一致时在两侧/上下留黑边；任一尺寸为 0 时返回 `None`。
    pub fn fit(area_width: u32, area_height: u32, src_width: u32, src_height: u32) -> Option<Self> {
        if area_width == 0 || area_height == 0 || src_width == 0 || src_height == 0 {
            return None;
        }
        let scale = (f64::from(area_width) / f64::from(src_width))
            .min(f64::from(area_height) / f64::from(src_height));
        let width = ((f64::from(src_width) * scale).round() as u32).clamp(1, area_width);
        let height = ((f64::from(src_height) * scale).round() as u32).clamp(1, area_height);
        Some(Self {
            x: (area_width - width) / 2,
            y: (area_height - height) / 2,
            width,
            height,
        })
    }
}

/// 线程安全的共享帧缓冲。
///
/// 像素格式为 0RGB（每个像素一个 `u32`：红在 16-23 位，绿在 8-15 位，蓝在 0-7 位）。
/// 这与 `DecodedImage` 的 `BgrX32` 内存字节序一致，也与 softbuffer 要求的缓冲格式一致，
/// 因此更新和呈现都可以按 `u32` 直接拷贝，无需逐像素转换。
pub struct SharedFrame {
    inner: Mutex<FrameInner>,
}

struct FrameInner {
    width: u16,
    height: u16,
    pixels: Vec<u32>,
    /// 是否有尚未呈现的新画面。
    dirty: bool,
}

impl SharedFrame {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            inner: Mutex::new(FrameInner {
                width,
                height,
                pixels: vec![0; usize::from(width) * usize::from(height)],
                dirty: false,
            }),
        }
    }

    pub fn width(&self) -> u16 {
        self.inner.lock().expect("帧缓冲锁中毒").width
    }

    pub fn height(&self) -> u16 {
        self.inner.lock().expect("帧缓冲锁中毒").height
    }

    /// 把 `image`（要求为 4 字节/像素的 `BgrX32` 格式）中 `regions` 指定的区域拷贝到共享帧缓冲。
    ///
    /// 返回 `true` 表示画面刚刚从"干净"变为"脏"（调用方据此通知界面重绘一次即可）。
    pub fn update(&self, image: &DecodedImage, regions: &[InclusiveRectangle]) -> bool {
        debug_assert_eq!(image.bytes_per_pixel(), 4);
        self.update_from_bgra_bytes(
            image.data(),
            image.stride(),
            image.width(),
            image.height(),
            regions,
        )
    }

    /// 从 B、G、R、X 字节序的源缓冲拷贝指定区域。
    fn update_from_bgra_bytes(
        &self,
        src: &[u8],
        src_stride: usize,
        src_width: u16,
        src_height: u16,
        regions: &[InclusiveRectangle],
    ) -> bool {
        let mut inner = self.inner.lock().expect("帧缓冲锁中毒");
        // ResetGraphics 或重激活会更换图像。持锁更新尺寸、像素和脏标志，
        // 让仍持有旧布局的渲染线程在同一把锁下按实际边界裁剪。
        if (inner.width, inner.height) != (src_width, src_height) {
            inner.width = src_width;
            inner.height = src_height;
            inner.pixels = vec![0; usize::from(src_width) * usize::from(src_height)];
            inner.dirty = false;
        }
        let (dst_width, dst_height) = (usize::from(inner.width), usize::from(inner.height));
        let (src_width, src_height) = (usize::from(src_width), usize::from(src_height));

        let mut changed = false;
        for region in regions {
            let left = usize::from(region.left).min(dst_width).min(src_width);
            let right = (usize::from(region.right) + 1)
                .min(dst_width)
                .min(src_width);
            let top = usize::from(region.top).min(dst_height).min(src_height);
            let bottom = (usize::from(region.bottom) + 1)
                .min(dst_height)
                .min(src_height);
            if left >= right || top >= bottom {
                continue;
            }

            for y in top..bottom {
                let src_start = y * src_stride + left * 4;
                let src_row = &src[src_start..src_start + (right - left) * 4];
                let dst_row = &mut inner.pixels[y * dst_width + left..y * dst_width + right];
                for (dst_pixel, bytes) in dst_row.iter_mut().zip(src_row.chunks_exact(4)) {
                    *dst_pixel = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                }
            }
            changed = true;
        }

        if changed {
            let was_dirty = inner.dirty;
            inner.dirty = true;
            !was_dirty
        } else {
            false
        }
    }

    /// 画面是否有尚未呈现的更新。
    pub fn is_dirty(&self) -> bool {
        self.inner.lock().expect("帧缓冲锁中毒").dirty
    }

    /// 把当前画面按最近邻缩放绘制到 `dst`（窗口缓冲，尺寸为 `dst_width * dst_height`），
    /// 并把画面标记为已呈现（清除脏标记）。
    pub fn render_scaled(&self, dst: &mut [u32], dst_width: u32, dst_height: u32) {
        let (width, height) = {
            let inner = self.inner.lock().expect("帧缓冲锁中毒");
            (inner.width, inner.height)
        };
        self.render_region_scaled(
            dst,
            dst_width,
            dst_height,
            0,
            SourceRegion {
                x: 0,
                y: 0,
                width: u32::from(width),
                height: u32::from(height),
            },
        );
    }

    /// 把共享画面中 `src` 指定的区域按最近邻缩放绘制到窗口缓冲 `dst` 的内容区
    ///（第 `dst_y_offset` 行以下，窗口尺寸 `dst_width * dst_height`），并清除脏标记。
    pub fn render_region_scaled(
        &self,
        dst: &mut [u32],
        dst_width: u32,
        dst_height: u32,
        dst_y_offset: u32,
        src: SourceRegion,
    ) {
        let mut inner = self.inner.lock().expect("帧缓冲锁中毒");
        let (frame_w, frame_h) = (usize::from(inner.width), usize::from(inner.height));
        inner.dirty = false;

        let dw = dst_width as usize;
        let offset_rows = (dst_y_offset as usize).min(dst_height as usize);
        let dh = (dst_height as usize).saturating_sub(offset_rows);
        if dw == 0 || dh == 0 || dst.len() < dw * (offset_rows + dh) || frame_w == 0 || frame_h == 0
        {
            return;
        }

        // 源区域裁剪到帧范围。
        let sx = (src.x as usize).min(frame_w);
        let sy = (src.y as usize).min(frame_h);
        let sw = (src.width as usize).min(frame_w - sx);
        let sh = (src.height as usize).min(frame_h - sy);
        if sw == 0 || sh == 0 {
            dst[offset_rows * dw..(offset_rows + dh) * dw].fill(0);
            return;
        }

        // 快速路径：源区域与目标内容区同尺寸时逐行原样拷贝。
        if sw == dw && sh == dh {
            for y in 0..dh {
                let src_start = (sy + y) * frame_w + sx;
                let dst_start = (offset_rows + y) * dw;
                dst[dst_start..dst_start + dw]
                    .copy_from_slice(&inner.pixels[src_start..src_start + sw]);
            }
            return;
        }

        // 预计算每个目标列对应的源列，避免在内层循环里做除法。
        let x_map: Vec<usize> = (0..dw).map(|x| (x * sw / dw).min(sw - 1)).collect();
        for y in 0..dh {
            let src_y = sy + (y * sh / dh).min(sh - 1);
            let src_row = &inner.pixels[src_y * frame_w + sx..src_y * frame_w + sx + sw];
            let dst_row = &mut dst[(offset_rows + y) * dw..(offset_rows + y + 1) * dw];
            for (dst_pixel, &src_x) in dst_row.iter_mut().zip(&x_map) {
                *dst_pixel = src_row[src_x];
            }
        }
    }

    /// 把共享画面中 `src` 指定的区域按原始宽高比等比例缩放并居中绘制到窗口内容区
    ///（第 `dst_y_offset` 行以下），剩余区域填充黑色黑边，并清除脏标记。
    pub fn render_region_fitted(
        &self,
        dst: &mut [u32],
        dst_width: u32,
        dst_height: u32,
        dst_y_offset: u32,
        src: SourceRegion,
    ) {
        let mut inner = self.inner.lock().expect("帧缓冲锁中毒");
        let (frame_w, frame_h) = (usize::from(inner.width), usize::from(inner.height));
        inner.dirty = false;

        let dw = dst_width as usize;
        let offset_rows = (dst_y_offset as usize).min(dst_height as usize);
        let dh = (dst_height as usize).saturating_sub(offset_rows);
        if dw == 0 || dh == 0 || dst.len() < dw * (offset_rows + dh) || frame_w == 0 || frame_h == 0
        {
            return;
        }

        // 内容区先全部清成黑色，之后画面只覆盖居中的等比视口，其余即为黑边。
        dst[offset_rows * dw..(offset_rows + dh) * dw].fill(0);

        // 源区域裁剪到帧范围。
        let sx = (src.x as usize).min(frame_w);
        let sy = (src.y as usize).min(frame_h);
        let sw = (src.width as usize).min(frame_w - sx);
        let sh = (src.height as usize).min(frame_h - sy);
        if sw == 0 || sh == 0 {
            return;
        }
        let Some(viewport) = Viewport::fit(dw as u32, dh as u32, sw as u32, sh as u32) else {
            return;
        };
        let vx = viewport.x as usize;
        let vy = viewport.y as usize;
        let vw = viewport.width as usize;
        let vh = viewport.height as usize;

        // 等比缩放到视口：1:1 直接拷贝；缩小面积平均、放大双线性（见 resample 模块）。
        crate::resample::resample(
            &crate::resample::SourcePlane {
                pixels: &inner.pixels,
                stride: frame_w,
                x: sx,
                y: sy,
                width: sw,
                height: sh,
            },
            crate::resample::DestPlane {
                pixels: dst,
                stride: dw,
                x: vx,
                y: offset_rows + vy,
                width: vw,
                height: vh,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: u16, top: u16, right: u16, bottom: u16) -> InclusiveRectangle {
        InclusiveRectangle {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn resize_clears_old_pixels_and_clips_retired_view() {
        let frame = SharedFrame::new(4, 2);
        frame.update_from_bgra_bytes(&[255; 32], 16, 4, 2, &[rect(0, 0, 3, 1)]);
        assert!(frame.update_from_bgra_bytes(&[17; 16], 8, 2, 2, &[rect(0, 0, 0, 0)]));
        let mut dst = [1; 4];
        frame.render_scaled(&mut dst, 2, 2);
        assert_eq!(dst, [0x11111111, 0, 0, 0]);
        frame.render_region_fitted(
            &mut dst,
            2,
            2,
            0,
            SourceRegion {
                x: 2,
                y: 0,
                width: 2,
                height: 2,
            },
        );
        assert_eq!(dst, [0; 4]);
        assert!(frame.update_from_bgra_bytes(&[23; 32], 16, 4, 2, &[rect(2, 0, 3, 1)]));
        assert_eq!((frame.width(), frame.height()), (4, 2));
    }

    #[test]
    fn updates_only_requested_region_in_0rgb_layout() {
        let frame = SharedFrame::new(3, 2);
        // 3x2 的 BgrX32 像素：bytes = [B, G, R, X]。
        let mut src = vec![0u8; 3 * 2 * 4];
        src[0..4].copy_from_slice(&[0x11, 0x22, 0x33, 0xFF]);

        assert!(frame.update_from_bgra_bytes(&src, 3 * 4, 3, 2, &[rect(0, 0, 0, 0)]));
        // 再次更新同一区域时画面已经是脏的，不再重复通知。
        assert!(!frame.update_from_bgra_bytes(&src, 3 * 4, 3, 2, &[rect(0, 0, 0, 0)]));

        let mut out = vec![0u32; 3 * 2];
        frame.render_scaled(&mut out, 3, 2);
        assert_eq!(out[0], 0xFF33_2211);
        assert_eq!(out[1], 0);
        assert!(!frame.is_dirty());
    }

    #[test]
    fn renders_scaled_with_nearest_neighbor() {
        let frame = SharedFrame::new(2, 2);
        let mut src = vec![0u8; 2 * 2 * 4];
        for (i, px) in src.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[i as u8, 0, 0, 0xFF]);
        }
        frame.update_from_bgra_bytes(&src, 2 * 4, 2, 2, &[rect(0, 0, 1, 1)]);

        let mut out = vec![0u32; 4 * 4];
        frame.render_scaled(&mut out, 4, 4);
        // 每个源像素被放大为 2x2。
        assert_eq!(out[0], 0xFF00_0000);
        assert_eq!(out[1], 0xFF00_0000);
        assert_eq!(out[2], 0xFF00_0001);
        assert_eq!(out[3], 0xFF00_0001);
        assert_eq!(out[4], 0xFF00_0000);
        // (x=2, y=2) 与 (x=3, y=3) 都映射到源像素 (1, 1)，即 i = 3。
        assert_eq!(out[10], 0xFF00_0003);
        assert_eq!(out[15], 0xFF00_0003);
    }

    #[test]
    fn renders_only_requested_region_below_offset() {
        // 4x2 帧：像素值 = x + y * 4。
        let frame = SharedFrame::new(4, 2);
        let mut src = vec![0u8; 4 * 2 * 4];
        for (i, px) in src.chunks_exact_mut(4).enumerate() {
            px[0] = i as u8; // 蓝色通道
            px[3] = 0xFF;
        }
        frame.update_from_bgra_bytes(&src, 4 * 4, 4, 2, &[rect(0, 0, 3, 1)]);

        // 窗口 2x(1 行标签栏 + 2 行内容)，只显示源区域 x=2..4, y=0..2。
        let mut out = vec![0xDEAD_BEEF_u32; 2 * 3];
        frame.render_region_scaled(
            &mut out,
            2,
            3,
            1,
            SourceRegion {
                x: 2,
                y: 0,
                width: 2,
                height: 2,
            },
        );
        // 标签栏行保持原样。
        assert_eq!(out[0], 0xDEAD_BEEF);
        assert_eq!(out[1], 0xDEAD_BEEF);
        // 内容区显示源像素 (2,0)、(3,0)、(2,1)、(3,1)，即 i = 2、3、6、7。
        assert_eq!(out[2], 0xFF00_0002);
        assert_eq!(out[3], 0xFF00_0003);
        assert_eq!(out[4], 0xFF00_0006);
        assert_eq!(out[5], 0xFF00_0007);
        assert!(!frame.is_dirty());
    }

    #[test]
    fn fits_viewport_preserving_aspect_ratio() {
        assert_eq!(
            Viewport::fit(160, 90, 2560, 1440),
            Some(Viewport {
                x: 0,
                y: 0,
                width: 160,
                height: 90
            })
        );
        // 16:9 源放进 4:3 区域：宽度撑满，上下居中留黑边。
        assert_eq!(
            Viewport::fit(160, 120, 2560, 1440),
            Some(Viewport {
                x: 0,
                y: 15,
                width: 160,
                height: 90
            })
        );
        // 4:3 源放进 16:9 区域：高度撑满，左右居中留黑边。
        assert_eq!(
            Viewport::fit(160, 90, 1024, 768),
            Some(Viewport {
                x: 20,
                y: 0,
                width: 120,
                height: 90
            })
        );
        assert_eq!(Viewport::fit(0, 90, 100, 100), None);
        assert_eq!(Viewport::fit(100, 100, 0, 100), None);
    }

    #[test]
    fn renders_fitted_with_black_bars() {
        let frame = SharedFrame::new(2, 2);
        let mut src = vec![0u8; 2 * 2 * 4];
        for (i, px) in src.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[i as u8, 0, 0, 0xFF]);
        }
        frame.update_from_bgra_bytes(&src, 2 * 4, 2, 2, &[rect(0, 0, 1, 1)]);

        // 2x2 源放进 4x2 内容区：视口在中间 x=1..3，左右两列为黑边。
        let mut out = vec![0xDEAD_BEEF_u32; 4 * 2];
        frame.render_region_fitted(
            &mut out,
            4,
            2,
            0,
            SourceRegion {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
        );
        assert_eq!(
            out,
            vec![
                0,
                0xFF00_0000,
                0xFF00_0001,
                0,
                0,
                0xFF00_0002,
                0xFF00_0003,
                0
            ]
        );
        assert!(!frame.is_dirty());
    }

    #[test]
    fn scales_region_to_content_area() {
        let frame = SharedFrame::new(4, 2);
        let mut src = vec![0u8; 4 * 2 * 4];
        for (i, px) in src.chunks_exact_mut(4).enumerate() {
            px[0] = i as u8;
            px[3] = 0xFF;
        }
        frame.update_from_bgra_bytes(&src, 4 * 4, 4, 2, &[rect(0, 0, 3, 1)]);

        // 内容区 2x2，显示源区域 x=1..3, y=0..2（2x2 源 → 2x2 目标，1:1）。
        let mut out = vec![0u32; 2 * 2];
        frame.render_region_scaled(
            &mut out,
            2,
            2,
            0,
            SourceRegion {
                x: 1,
                y: 0,
                width: 2,
                height: 2,
            },
        );
        assert_eq!(out[0], 0xFF00_0001);
        assert_eq!(out[1], 0xFF00_0002);
        assert_eq!(out[2], 0xFF00_0005);
        assert_eq!(out[3], 0xFF00_0006);

        // 源区域 4x2 缩到内容区 2x1（最近邻）。
        let mut small = vec![0u32; 2];
        frame.render_region_scaled(
            &mut small,
            2,
            1,
            0,
            SourceRegion {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
        );
        assert_eq!(small[0], 0xFF00_0000);
        assert_eq!(small[1], 0xFF00_0002);
    }
}
