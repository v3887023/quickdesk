fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sdf_rounded_box(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = px.abs() - (half_w - radius);
    let qy = py.abs() - (half_h - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - radius
}

fn sdf_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn sample_icon_pixel(nx: f32, ny: f32, size_px: f32) -> [f32; 4] {
    let px = nx - 0.5;
    let py = ny - 0.5;
    let aa = 1.2 / size_px;

    // Outer squircle tile
    let d_bg = sdf_rounded_box(px, py, 0.45, 0.45, 0.18);
    let bg_alpha = 1.0 - smoothstep(-aa, aa, d_bg);
    if bg_alpha <= 0.001 {
        return [0.0, 0.0, 0.0, 0.0];
    }

    // Deep neutral-slate gradient (#1D222D top-left -> #11141B bottom-right)
    let grad_t = ((nx + ny) * 0.5).clamp(0.0, 1.0);
    let mut r = 29.0 - 12.0 * grad_t;
    let mut g = 34.0 - 14.0 * grad_t;
    let mut b = 45.0 - 18.0 * grad_t;

    // Subtle top specular inner rim (smooth vertical fade)
    if d_bg > -0.045 && py < 0.0 {
        let top_fade = smoothstep(0.0, -0.32, py);
        let edge_factor = (1.0 - (-d_bg / 0.045).clamp(0.0, 1.0)) * 0.16 * top_fade;
        r += (255.0 - r) * edge_factor;
        g += (255.0 - g) * edge_factor;
        b += (255.0 - b) * edge_factor;
    }

    // Monitor frame (hollow rounded rectangle)
    let frame_outer = sdf_rounded_box(px, py + 0.07, 0.30, 0.20, 0.062);
    let frame_inner = sdf_rounded_box(px, py + 0.07, 0.245, 0.145, 0.025);
    let frame_d = frame_outer.max(-frame_inner);

    // Monitor stand (neck + horizontal base)
    let neck_d = sdf_rounded_box(px, py - 0.165, 0.052, 0.05, 0.01);
    let base_d = sdf_rounded_box(px, py - 0.235, 0.17, 0.03, 0.028);
    let monitor_white_d = frame_d.min(neck_d).min(base_d);
    let white_alpha = 1.0 - smoothstep(-aa, aa, monitor_white_d);

    // Inner display: luminous blue-cyan gradient (#38BDF8 -> #3B82F6 -> #6366F1)
    let screen_alpha = 1.0 - smoothstep(-aa, aa, frame_inner);
    if screen_alpha > 0.001 {
        let st = ((nx - 0.25) / 0.50 * 0.55 + (ny - 0.25) / 0.35 * 0.45).clamp(0.0, 1.0);
        let (sr, sg, sb) = if st < 0.5 {
            let k = st * 2.0;
            (
                56.0 + (59.0 - 56.0) * k,
                189.0 + (130.0 - 189.0) * k,
                248.0 + (246.0 - 248.0) * k,
            )
        } else {
            let k = (st - 0.5) * 2.0;
            (
                59.0 + (99.0 - 59.0) * k,
                130.0 + (102.0 - 130.0) * k,
                246.0 + (241.0 - 246.0) * k,
            )
        };
        r = r + (sr - r) * screen_alpha;
        g = g + (sg - g) * screen_alpha;
        b = b + (sb - b) * screen_alpha;

        // Crisp minimalist white remote-link chevron (>) centered inside screen
        let chev_top = sdf_segment(px, py, -0.04, -0.14, 0.055, -0.07) - 0.028;
        let chev_bot = sdf_segment(px, py, 0.055, -0.07, -0.04, 0.00) - 0.028;
        let chev_d = chev_top.min(chev_bot);
        let chev_alpha = (1.0 - smoothstep(-aa, aa, chev_d)) * screen_alpha;
        r = r + (255.0 - r) * chev_alpha;
        g = g + (255.0 - g) * chev_alpha;
        b = b + (255.0 - b) * chev_alpha;
    }

    let out_r = r + (255.0 - r) * white_alpha;
    let out_g = g + (255.0 - g) * white_alpha;
    let out_b = b + (255.0 - b) * white_alpha;

    [
        (out_r / 255.0).clamp(0.0, 1.0),
        (out_g / 255.0).clamp(0.0, 1.0),
        (out_b / 255.0).clamp(0.0, 1.0),
        bg_alpha.clamp(0.0, 1.0),
    ]
}

/// Render a crisp supersampled RGBA8 icon of `size x size`.
pub fn render_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let s = size as f32;
    let offsets = [0.25f32, 0.75f32];

    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for oy in offsets {
                for ox in offsets {
                    let nx = (x as f32 + ox) / s;
                    let ny = (y as f32 + oy) / s;
                    let p = sample_icon_pixel(nx, ny, s);
                    acc[0] += p[0] * p[3];
                    acc[1] += p[1] * p[3];
                    acc[2] += p[2] * p[3];
                    acc[3] += p[3];
                }
            }
            let a = (acc[3] / 4.0).clamp(0.0, 1.0);
            let (r, g, b) = if acc[3] > 1e-4 {
                (acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3])
            } else {
                (0.0, 0.0, 0.0)
            };
            rgba.push((r * 255.0).round() as u8);
            rgba.push((g * 255.0).round() as u8);
            rgba.push((b * 255.0).round() as u8);
            rgba.push((a * 255.0).round() as u8);
        }
    }
    rgba
}

pub fn tray_icon_rgba_32() -> Vec<u8> {
    let mut rgba = render_icon_rgba(32);
    if crate::edition::DEV {
        // Keep the monitor silhouette, but give the Dev tray a warm accent.
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tray_icon_dimensions_and_pixels() {
        let rgba = tray_icon_rgba_32();
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert_eq!(rgba[3], 0);
        let center_idx = (16 * 32 + 16) * 4;
        assert_eq!(rgba[center_idx + 3], 255);
    }
}
