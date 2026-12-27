//! 画面重采样：把源缓冲的一块矩形缩放绘制到目标缓冲的矩形区域。
//!
//! 缩小采用面积平均（按目标像素覆盖的源像素面积加权），避免最近邻抽样丢掉文字笔画；
//! 放大采用双线性插值；宽高都相同时直接逐行拷贝（1:1，零损失）。
//! 权重以 8 位定点表示（总和 256），按 0RGB 三个通道分别加权平均。

/// 源画面中待重采样的矩形区域（像素为 0RGB）。
pub struct SourcePlane<'a> {
    pub pixels: &'a [u32],
    pub stride: usize,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// 目标画面中待写入的矩形区域（像素为 0RGB）。
pub struct DestPlane<'a> {
    pub pixels: &'a mut [u32],
    pub stride: usize,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

const WEIGHT_SCALE: u32 = 256;

/// 每个目标像素对应的源像素下标与权重，权重之和恒为 [`WEIGHT_SCALE`]。
fn axis_taps(dst_len: usize, src_len: usize) -> Vec<Vec<(usize, u32)>> {
    if dst_len == 0 || src_len == 0 {
        return Vec::new();
    }
    if dst_len == src_len {
        return (0..dst_len).map(|i| vec![(i, WEIGHT_SCALE)]).collect();
    }
    if dst_len < src_len {
        // 缩小：目标像素 d 覆盖源区间 [d*src/dst, (d+1)*src/dst)，按重叠长度加权。
        (0..dst_len)
            .map(|d| {
                let start = d * src_len;
                let end = (d + 1) * src_len;
                let first = start / dst_len;
                let last = end.div_ceil(dst_len).min(src_len);
                let mut taps: Vec<(usize, u32)> = (first..last)
                    .map(|i| {
                        let overlap = end.min((i + 1) * dst_len) - start.max(i * dst_len);
                        let weight =
                            ((overlap * WEIGHT_SCALE as usize + src_len / 2) / src_len) as u32;
                        (i, weight)
                    })
                    .collect();
                normalize_weights(&mut taps);
                taps
            })
            .collect()
    } else {
        // 放大：把目标像素中心映射到源坐标（源像素 i 的中心在 i + 0.5），双线性插值。
        (0..dst_len)
            .map(|d| {
                let den = 2 * dst_len;
                let pos = (2 * d + 1) * src_len;
                let last_center = (src_len - 1) * den + dst_len;
                if pos <= dst_len {
                    vec![(0, WEIGHT_SCALE)]
                } else if pos >= last_center {
                    vec![(src_len - 1, WEIGHT_SCALE)]
                } else {
                    // pos 对应 ((pos - dst_len) / den) 个源像素，拆出整数下标与小数部分。
                    let shifted = pos - dst_len;
                    let index = (shifted / den).min(src_len - 1);
                    let frac = shifted % den;
                    let w1 = ((frac * WEIGHT_SCALE as usize + den / 2) / den) as u32;
                    if w1 == 0 {
                        vec![(index, WEIGHT_SCALE)]
                    } else if w1 >= WEIGHT_SCALE {
                        vec![(index + 1, WEIGHT_SCALE)]
                    } else {
                        vec![(index, WEIGHT_SCALE - w1), (index + 1, w1)]
                    }
                }
            })
            .collect()
    }
}

/// 把四舍五入后的权重修正为严格合计 [`WEIGHT_SCALE`]（误差补到最大权重上）。
fn normalize_weights(taps: &mut [(usize, u32)]) {
    let sum: i64 = taps.iter().map(|&(_, w)| i64::from(w)).sum();
    if let Some((_, max)) = taps.iter_mut().max_by_key(|entry| entry.1) {
        let adjusted = i64::from(*max) + (i64::from(WEIGHT_SCALE) - sum);
        *max = adjusted.clamp(0, i64::from(WEIGHT_SCALE)) as u32;
    }
}

/// 将 `src` 指定的源矩形重采样绘制到 `dst` 指定的目标矩形。
///
/// 两个矩形必须位于各自缓冲范围内（调用方负责裁剪）；尺寸为 0 时直接返回。
pub fn resample(src: &SourcePlane<'_>, dst: DestPlane<'_>) {
    let (sw, sh) = (src.width, src.height);
    let (dw, dh) = (dst.width, dst.height);
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return;
    }

    if sw == dw && sh == dh {
        for row in 0..dh {
            let src_start = (src.y + row) * src.stride + src.x;
            let dst_start = (dst.y + row) * dst.stride + dst.x;
            dst.pixels[dst_start..dst_start + dw]
                .copy_from_slice(&src.pixels[src_start..src_start + sw]);
        }
        return;
    }

    let x_taps = axis_taps(dw, sw);
    let y_taps = axis_taps(dh, sh);
    for (dy, yt) in y_taps.iter().enumerate() {
        let dst_start = (dst.y + dy) * dst.stride + dst.x;
        let dst_row = &mut dst.pixels[dst_start..dst_start + dw];
        for (out, xt) in dst_row.iter_mut().zip(&x_taps) {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for &(sy, wy) in yt {
                let row_start = (src.y + sy) * src.stride + src.x;
                for &(sx, wx) in xt {
                    let pixel = src.pixels[row_start + sx];
                    let w = wx * wy;
                    r += ((pixel >> 16) & 0xFF) * w;
                    g += ((pixel >> 8) & 0xFF) * w;
                    b += (pixel & 0xFF) * w;
                }
            }
            // 权重和为 256 * 256 = 65536。
            let r = ((r + 0x8000) >> 16).min(255);
            let g = ((g + 0x8000) >> 16).min(255);
            let b = ((b + 0x8000) >> 16).min(255);
            *out = (r << 16) | (g << 8) | b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u32, g: u32, b: u32) -> u32 {
        (r << 16) | (g << 8) | b
    }

    #[test]
    fn copies_identical_sizes_including_padding_bits() {
        let src_pixels = vec![0xAA12_3456, 0xBB78_9ABC, 0xCCDE_F012, 0xDDFE_DCBA];
        let mut dst_pixels = vec![0u32; 4];
        resample(
            &SourcePlane {
                pixels: &src_pixels,
                stride: 2,
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            DestPlane {
                pixels: &mut dst_pixels,
                stride: 2,
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
        );
        assert_eq!(dst_pixels, src_pixels);
    }

    #[test]
    fn downscale_averages_covered_source_pixels() {
        // 2x2 像素缩到 1x1：应得到四像素平均值。
        let src_pixels = vec![
            rgb(0, 0, 0),
            rgb(200, 100, 0),
            rgb(100, 50, 200),
            rgb(255, 255, 255),
        ];
        let mut dst_pixels = vec![0u32; 1];
        resample(
            &SourcePlane {
                pixels: &src_pixels,
                stride: 2,
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            DestPlane {
                pixels: &mut dst_pixels,
                stride: 1,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
        );
        // R=(0+200+100+255)/4=138.75→139, G=(0+100+50+255)/4=101.25→101, B=(0+0+200+255)/4=113.75→114
        assert_eq!(dst_pixels[0], rgb(139, 101, 114));
    }

    #[test]
    fn downscale_preserves_thin_line_instead_of_dropping_it() {
        // 4x1 源：黑 黑 白 黑 缩到 3x1（类似 0.8 倍缩放），白色笔画不能被抽样丢掉。
        let src_pixels = vec![rgb(0, 0, 0), rgb(0, 0, 0), rgb(255, 255, 255), rgb(0, 0, 0)];
        let mut dst_pixels = vec![0u32; 3];
        resample(
            &SourcePlane {
                pixels: &src_pixels,
                stride: 4,
                x: 0,
                y: 0,
                width: 4,
                height: 1,
            },
            DestPlane {
                pixels: &mut dst_pixels,
                stride: 3,
                x: 0,
                y: 0,
                width: 3,
                height: 1,
            },
        );
        // 目标 0 覆盖 [0,4/3) 全是黑；目标 1 覆盖 [4/3,8/3) 黑/白各一半；目标 2 覆盖 [8/3,4) 含 1/4 白。
        assert_eq!(dst_pixels[0], rgb(0, 0, 0));
        assert_eq!(dst_pixels[1], rgb(128, 128, 128));
        assert_eq!(dst_pixels[2], rgb(64, 64, 64));
    }

    #[test]
    fn upscale_interpolates_between_pixel_centers() {
        // 2x1 源（黑、白）放大到 4x1：双线性应得到 0, 64, 191, 255 左右。
        let src_pixels = vec![rgb(0, 0, 0), rgb(255, 255, 255)];
        let mut dst_pixels = vec![0u32; 4];
        resample(
            &SourcePlane {
                pixels: &src_pixels,
                stride: 2,
                x: 0,
                y: 0,
                width: 2,
                height: 1,
            },
            DestPlane {
                pixels: &mut dst_pixels,
                stride: 4,
                x: 0,
                y: 0,
                width: 4,
                height: 1,
            },
        );
        let reds: Vec<u32> = dst_pixels.iter().map(|&p| (p >> 16) & 0xFF).collect();
        assert_eq!(reds, vec![0, 64, 191, 255]);
    }

    #[test]
    fn writes_only_inside_destination_rectangle() {
        let src_pixels = vec![rgb(10, 20, 30)];
        let mut dst_pixels = vec![0xFFFF_FFFF; 3 * 3];
        resample(
            &SourcePlane {
                pixels: &src_pixels,
                stride: 1,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            DestPlane {
                pixels: &mut dst_pixels,
                stride: 3,
                x: 1,
                y: 1,
                width: 1,
                height: 1,
            },
        );
        assert_eq!(dst_pixels[4], rgb(10, 20, 30));
        for (i, &px) in dst_pixels.iter().enumerate() {
            if i != 4 {
                assert_eq!(px, 0xFFFF_FFFF, "越界改写了像素 {i}");
            }
        }
    }
}
