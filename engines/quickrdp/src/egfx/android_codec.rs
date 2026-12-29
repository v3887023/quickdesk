//! Android NDK `AMediaCodec` H.264 硬件解码器与 YUV420 平面解包实现。

use std::sync::{
    Condvar, Mutex, OnceLock,
    atomic::{AtomicU32, Ordering},
};

use ironrdp_egfx::decode::{DecoderError, DecoderResult, Yuv420Frame};

static LAST_DECODE_MS: AtomicU32 = AtomicU32::new(0);

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn last_decode_ms() -> u32 {
    LAST_DECODE_MS.load(Ordering::Relaxed)
}

pub const COLOR_FORMAT_YUV420_PLANAR: i32 = 19;
pub const COLOR_FORMAT_YUV420_SEMIPLANAR: i32 = 21;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const COLOR_FORMAT_QCOM_YUV420_SEMIPLANAR_32M: i32 = 0x7FA3_0C04;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const COLOR_FORMAT_YUV420_FLEXIBLE: i32 = 0x7F42_0888;

/// `AMediaCodec` 输出缓冲区的像素布局描述。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YuvOutputFormat {
    pub color_format: i32,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub slice_height: usize,
    pub crop_left: usize,
    pub crop_top: usize,
    pub crop_width: usize,
    pub crop_height: usize,
}

impl Default for YuvOutputFormat {
    fn default() -> Self {
        Self {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: 0,
            height: 0,
            stride: 0,
            slice_height: 0,
            crop_left: 0,
            crop_top: 0,
            crop_width: 0,
            crop_height: 0,
        }
    }
}

/// 将 `AMediaCodec` 输出的线性 NV12 / I420 缓冲按 `stride`、`slice_height` 与 `crop` 裁剪解包到 `Yuv420Frame`。
pub fn unpack_yuv_into(
    buf: &[u8],
    fmt: &YuvOutputFormat,
    scratch_y: &mut Vec<u8>,
    scratch_u: &mut Vec<u8>,
    scratch_v: &mut Vec<u8>,
    out: &mut Yuv420Frame,
) -> DecoderResult<()> {
    if fmt.crop_width == 0 || fmt.crop_height == 0 {
        return Err(DecoderError::msg("YUV output crop dimensions are zero"));
    }
    if fmt.crop_left + fmt.crop_width > fmt.width || fmt.width > fmt.stride {
        return Err(DecoderError::msg("YUV output horizontal bounds/stride invalid"));
    }
    if fmt.crop_top + fmt.crop_height > fmt.height || fmt.height > fmt.slice_height {
        return Err(DecoderError::msg("YUV output vertical bounds/slice_height invalid"));
    }

    let crop_w_u16 = u16::try_from(fmt.crop_width)
        .map_err(|_| DecoderError::msg("YUV output width exceeds u16"))?;
    let crop_h_u16 = u16::try_from(fmt.crop_height)
        .map_err(|_| DecoderError::msg("YUV output height exceeds u16"))?;

    let chroma_w = fmt.crop_width.div_ceil(2);
    let chroma_h = fmt.crop_height.div_ceil(2);
    let crop_chroma_x = fmt.crop_left / 2;
    let crop_chroma_y = fmt.crop_top / 2;

    let y_slice: &[u8] = if fmt.crop_left == 0 && fmt.crop_width == fmt.stride {
        let start = fmt
            .crop_top
            .checked_mul(fmt.stride)
            .ok_or_else(|| DecoderError::msg("YUV luma offset overflow"))?;
        let len = fmt
            .crop_height
            .checked_mul(fmt.stride)
            .ok_or_else(|| DecoderError::msg("YUV luma size overflow"))?;
        buf.get(start..start + len)
            .ok_or_else(|| DecoderError::msg("YUV buffer too small for luma plane"))?
    } else {
        scratch_y.clear();
        scratch_y.reserve(fmt.crop_width * fmt.crop_height);
        for row in 0..fmt.crop_height {
            let start = (fmt.crop_top + row)
                .checked_mul(fmt.stride)
                .and_then(|v| v.checked_add(fmt.crop_left))
                .ok_or_else(|| DecoderError::msg("YUV luma offset overflow"))?;
            let slice = buf
                .get(start..start + fmt.crop_width)
                .ok_or_else(|| DecoderError::msg("YUV buffer too small for luma plane"))?;
            scratch_y.extend_from_slice(slice);
        }
        scratch_y.as_slice()
    };

    scratch_u.clear();
    scratch_v.clear();
    scratch_u.reserve(chroma_w * chroma_h);
    scratch_v.reserve(chroma_w * chroma_h);

    if fmt.color_format == COLOR_FORMAT_YUV420_PLANAR {
        let c_stride = fmt.stride.div_ceil(2);
        let c_slice = fmt.slice_height.div_ceil(2);
        let u_base = fmt
            .stride
            .checked_mul(fmt.slice_height)
            .ok_or_else(|| DecoderError::msg("YUV I420 U plane offset overflow"))?;
        let v_base = c_stride
            .checked_mul(c_slice)
            .and_then(|v| u_base.checked_add(v))
            .ok_or_else(|| DecoderError::msg("YUV I420 V plane offset overflow"))?;

        for row in 0..chroma_h {
            let u_start = u_base + (crop_chroma_y + row) * c_stride + crop_chroma_x;
            let v_start = v_base + (crop_chroma_y + row) * c_stride + crop_chroma_x;
            let u_slice = buf
                .get(u_start..u_start + chroma_w)
                .ok_or_else(|| DecoderError::msg("YUV buffer too small for I420 U plane"))?;
            let v_slice = buf
                .get(v_start..v_start + chroma_w)
                .ok_or_else(|| DecoderError::msg("YUV buffer too small for I420 V plane"))?;
            scratch_u.extend_from_slice(u_slice);
            scratch_v.extend_from_slice(v_slice);
        }
    } else {
        // NV12 semi-planar (21, 0x7FA30C04, or fallback)
        let chroma_rows_needed = crop_chroma_y + chroma_h;
        let uv_needed = chroma_rows_needed.saturating_sub(1) * fmt.stride
            + (fmt.crop_left & !1)
            + chroma_w * 2;
        let uv_base_slice = fmt
            .stride
            .checked_mul(fmt.slice_height)
            .ok_or_else(|| DecoderError::msg("YUV NV12 UV plane offset overflow"))?;
        let uv_base = if buf.len() >= uv_base_slice.saturating_add(uv_needed) {
            uv_base_slice
        } else {
            let fallback = fmt.stride.saturating_mul(fmt.height);
            if buf.len() >= fallback.saturating_add(uv_needed) {
                fallback
            } else {
                return Err(DecoderError::msg("YUV buffer too small for NV12 UV plane"));
            }
        };

        let chroma_x_even = fmt.crop_left & !1;
        scratch_u.resize(chroma_w * chroma_h, 0);
        scratch_v.resize(chroma_w * chroma_h, 0);
        for row in 0..chroma_h {
            let row_start = uv_base + (crop_chroma_y + row) * fmt.stride + chroma_x_even;
            let row_bytes = buf
                .get(row_start..row_start + chroma_w * 2)
                .ok_or_else(|| DecoderError::msg("YUV buffer too small for NV12 UV row"))?;
            let dst_u = &mut scratch_u[row * chroma_w..(row + 1) * chroma_w];
            let dst_v = &mut scratch_v[row * chroma_w..(row + 1) * chroma_w];
            let mut pairs = row_bytes.chunks_exact(32);
            let mut u_chunks = dst_u.chunks_exact_mut(16);
            let mut v_chunks = dst_v.chunks_exact_mut(16);
            for ((src, uc), vc) in (&mut pairs).zip(&mut u_chunks).zip(&mut v_chunks) {
                for i in 0..16 {
                    uc[i] = src[i * 2];
                    vc[i] = src[i * 2 + 1];
                }
            }
            let rem_offset = (chroma_w / 16) * 16;
            for (idx, pair) in pairs.remainder().chunks_exact(2).enumerate() {
                dst_u[rem_offset + idx] = pair[0];
                dst_v[rem_offset + idx] = pair[1];
            }
        }
    }

    out.refill(
        crop_w_u16,
        crop_h_u16,
        y_slice,
        fmt.crop_width,
        scratch_u,
        scratch_v,
        chroma_w,
    )
}

#[inline(always)]
fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

#[inline(always)]
fn write_bt709_pixel(dst: &mut [u8], y: u8, rv: i32, guv: i32, bu: i32) {
    let luma = i32::from(y) << 8;
    dst[0] = clamp_u8((luma + rv) >> 8);
    dst[1] = clamp_u8((luma + guv) >> 8);
    dst[2] = clamp_u8((luma + bu) >> 8);
    dst[3] = 0xFF;
}

struct YuvBandTask {
    buf_ptr: usize,
    buf_len: usize,
    fmt: YuvOutputFormat,
    chroma: ChromaPlanes,
    rgba_ptr: usize,
    rgba_len: usize,
    row_bytes: usize,
    band_rows: usize,
    band_count: usize,
}

#[derive(Default)]
struct PoolState {
    generation: u64,
    remaining: usize,
    task: Option<YuvBandTask>,
}

struct YuvWorkerPool {
    lock: Mutex<PoolState>,
    work_cv: Condvar,
    done_cv: Condvar,
}

static YUV_POOL: OnceLock<YuvWorkerPool> = OnceLock::new();

const YUV_WORKERS: usize = 3;

fn yuv_worker_pool() -> &'static YuvWorkerPool {
    YUV_POOL.get_or_init(|| {
        let pool = YuvWorkerPool {
            lock: Mutex::new(PoolState::default()),
            work_cv: Condvar::new(),
            done_cv: Condvar::new(),
        };
        for worker_idx in 0..YUV_WORKERS {
            let _ = std::thread::Builder::new()
                .name(format!("quickrdp-yuv-{worker_idx}"))
                .spawn(move || yuv_worker_loop(worker_idx + 1));
        }
        pool
    })
}

fn yuv_worker_loop(band_idx: usize) {
    let pool = yuv_worker_pool();
    let mut seen_gen = 0u64;
    loop {
        let mut guard = pool.lock.lock().expect("yuv pool lock");
        while guard.generation == seen_gen {
            guard = pool.work_cv.wait(guard).expect("yuv pool wait");
        }
        seen_gen = guard.generation;
        let task_ref = guard.task.as_ref().map(|t| {
            (
                t.buf_ptr,
                t.buf_len,
                t.fmt,
                t.chroma,
                t.rgba_ptr,
                t.rgba_len,
                t.row_bytes,
                t.band_rows,
                t.band_count,
            )
        });
        drop(guard);

        if let Some((buf_ptr, buf_len, fmt, chroma, rgba_ptr, rgba_len, row_bytes, band_rows, band_count)) = task_ref
            && band_idx < band_count
        {
            let start_row = band_idx * band_rows;
            let end_row = ((band_idx + 1) * band_rows).min(fmt.crop_height);
            if start_row < end_row {
                let start_byte = start_row * row_bytes;
                let byte_len = (end_row - start_row) * row_bytes;
                if start_byte + byte_len <= rgba_len {
                    // SAFETY: `buf` 与 `rgba` 由调用方在 `done_cv` 完成前独占借用且各 worker 条带互不重叠。
                    let buf = unsafe { core::slice::from_raw_parts(buf_ptr as *const u8, buf_len) };
                    let band_rgba = unsafe {
                        core::slice::from_raw_parts_mut((rgba_ptr + start_byte) as *mut u8, byte_len)
                    };
                    convert_band_slice(buf, &fmt, &chroma, row_bytes, start_row, band_rgba);
                }
            }
        }

        let mut guard = pool.lock.lock().expect("yuv pool done lock");
        guard.remaining = guard.remaining.saturating_sub(1);
        if guard.remaining == 0 {
            pool.done_cv.notify_one();
        }
    }
}

#[derive(Clone, Copy)]
enum ChromaPlanes {
    Planar {
        u_base: usize,
        v_base: usize,
        c_stride: usize,
    },
    Nv12 {
        uv_base: usize,
    },
}

/// 将 `AMediaCodec` 输出的线性 NV12 / I420 缓冲直接按 MS-RDPEGFX BT.709 转为 RGBA8888。
///
/// 按 2×2 像素块复用色度系数，并在高度 >= 256 时使用最多 4 线程分段并行转换。
pub fn convert_yuv_to_rgba(buf: &[u8], fmt: &YuvOutputFormat) -> DecoderResult<Vec<u8>> {
    if fmt.crop_width == 0 || fmt.crop_height == 0 {
        return Err(DecoderError::msg("YUV output crop dimensions are zero"));
    }
    if fmt.crop_left + fmt.crop_width > fmt.width || fmt.width > fmt.stride {
        return Err(DecoderError::msg("YUV output horizontal bounds/stride invalid"));
    }
    if fmt.crop_top + fmt.crop_height > fmt.height || fmt.height > fmt.slice_height {
        return Err(DecoderError::msg("YUV output vertical bounds/slice_height invalid"));
    }
    let _ = u16::try_from(fmt.crop_width)
        .map_err(|_| DecoderError::msg("YUV output width exceeds u16"))?;
    let _ = u16::try_from(fmt.crop_height)
        .map_err(|_| DecoderError::msg("YUV output height exceeds u16"))?;

    let last_luma_end = (fmt.crop_top + fmt.crop_height - 1)
        .checked_mul(fmt.stride)
        .and_then(|v| v.checked_add(fmt.crop_left + fmt.crop_width))
        .ok_or_else(|| DecoderError::msg("YUV luma offset overflow"))?;
    if buf.len() < last_luma_end {
        return Err(DecoderError::msg("YUV buffer too small for luma plane"));
    }

    let crop_chroma_x = fmt.crop_left / 2;
    let crop_chroma_y = fmt.crop_top / 2;
    let chroma_w = (fmt.crop_left + fmt.crop_width).div_ceil(2) - crop_chroma_x;
    let chroma_h = (fmt.crop_top + fmt.crop_height).div_ceil(2) - crop_chroma_y;

    let chroma = if fmt.color_format == COLOR_FORMAT_YUV420_PLANAR {
        let c_stride = fmt.stride.div_ceil(2);
        let c_slice = fmt.slice_height.div_ceil(2);
        let u_base = fmt
            .stride
            .checked_mul(fmt.slice_height)
            .ok_or_else(|| DecoderError::msg("YUV I420 U plane offset overflow"))?;
        let v_base = c_stride
            .checked_mul(c_slice)
            .and_then(|v| u_base.checked_add(v))
            .ok_or_else(|| DecoderError::msg("YUV I420 V plane offset overflow"))?;
        let last_chroma_end = v_base
            + (crop_chroma_y + chroma_h.saturating_sub(1)) * c_stride
            + crop_chroma_x
            + chroma_w;
        if buf.len() < last_chroma_end {
            return Err(DecoderError::msg("YUV buffer too small for I420 UV planes"));
        }
        ChromaPlanes::Planar {
            u_base,
            v_base,
            c_stride,
        }
    } else {
        let chroma_x_even = fmt.crop_left & !1;
        let uv_needed = (crop_chroma_y + chroma_h.saturating_sub(1)) * fmt.stride
            + chroma_x_even
            + chroma_w * 2;
        let uv_base_slice = fmt
            .stride
            .checked_mul(fmt.slice_height)
            .ok_or_else(|| DecoderError::msg("YUV NV12 UV plane offset overflow"))?;
        let uv_base = if buf.len() >= uv_base_slice.saturating_add(uv_needed) {
            uv_base_slice
        } else {
            let fallback = fmt.stride.saturating_mul(fmt.height);
            if buf.len() >= fallback.saturating_add(uv_needed) {
                fallback
            } else {
                return Err(DecoderError::msg("YUV buffer too small for NV12 UV plane"));
            }
        };
        ChromaPlanes::Nv12 { uv_base }
    };

    let row_bytes = fmt.crop_width * 4;
    let total_bytes = fmt.crop_height * row_bytes;
    let mut rgba = Vec::<u8>::with_capacity(total_bytes);
    // SAFETY: 下方 `convert_band_slice` 会按行完整覆盖 `0..fmt.crop_height` 的全部 `total_bytes` 字节。
    unsafe {
        rgba.set_len(total_bytes);
    }

    if fmt.crop_height >= 256 {
        let band_rows = (fmt.crop_height.div_ceil(4).max(2) + 1) & !1;
        let band_count = fmt.crop_height.div_ceil(band_rows).min(YUV_WORKERS + 1);
        let pool = yuv_worker_pool();
        {
            let mut guard = pool.lock.lock().expect("yuv pool dispatch lock");
            guard.task = Some(YuvBandTask {
                buf_ptr: buf.as_ptr() as usize,
                buf_len: buf.len(),
                fmt: *fmt,
                chroma,
                rgba_ptr: rgba.as_mut_ptr() as usize,
                rgba_len: rgba.len(),
                row_bytes,
                band_rows,
                band_count,
            });
            guard.remaining = YUV_WORKERS;
            guard.generation = guard.generation.wrapping_add(1);
            pool.work_cv.notify_all();
        }

        let band0_rows = band_rows.min(fmt.crop_height);
        convert_band_slice(buf, fmt, &chroma, row_bytes, 0, &mut rgba[..band0_rows * row_bytes]);

        let mut guard = pool.lock.lock().expect("yuv pool wait lock");
        while guard.remaining > 0 {
            guard = pool.done_cv.wait(guard).expect("yuv pool done wait");
        }
        guard.task = None;
    } else {
        convert_band_slice(buf, fmt, &chroma, row_bytes, 0, &mut rgba);
    }

    Ok(rgba)
}

fn convert_band_slice(
    buf: &[u8],
    fmt: &YuvOutputFormat,
    chroma: &ChromaPlanes,
    row_bytes: usize,
    band_start_row: usize,
    band_rgba: &mut [u8],
) {
    let crop_chroma_x = fmt.crop_left / 2;
    let chroma_w = (fmt.crop_left + fmt.crop_width).div_ceil(2) - crop_chroma_x;
    let band_rows = band_rgba.len() / row_bytes;
    let even_origin = (fmt.crop_left & 1) == 0 && (fmt.crop_top & 1) == 0;

    if even_origin {
        let mut row = 0usize;
        while row + 1 < band_rows {
            let y_off0 = (fmt.crop_top + band_start_row + row) * fmt.stride + fmt.crop_left;
            let y_off1 = y_off0 + fmt.stride;
            let y_row0 = &buf[y_off0..y_off0 + fmt.crop_width];
            let y_row1 = &buf[y_off1..y_off1 + fmt.crop_width];

            let (out_top, out_rest) = band_rgba[row * row_bytes..].split_at_mut(row_bytes);
            let out_bot = &mut out_rest[..row_bytes];
            let crow = (fmt.crop_top + band_start_row + row) / 2;

            match *chroma {
                ChromaPlanes::Nv12 { uv_base } => {
                    let uv_off = uv_base + crow * fmt.stride + fmt.crop_left;
                    let uv_row = &buf[uv_off..uv_off + chroma_w * 2];
                    let pairs = fmt.crop_width / 2;
                    for p in 0..pairs {
                        let u = i32::from(uv_row[p * 2]) - 128;
                        let v = i32::from(uv_row[p * 2 + 1]) - 128;
                        let rv = 403 * v;
                        let guv = -48 * u - 120 * v;
                        let bu = 475 * u;
                        let x0 = p * 2;
                        let dx0 = p * 8;
                        write_bt709_pixel(&mut out_top[dx0..dx0 + 4], y_row0[x0], rv, guv, bu);
                        write_bt709_pixel(
                            &mut out_top[dx0 + 4..dx0 + 8],
                            y_row0[x0 + 1],
                            rv,
                            guv,
                            bu,
                        );
                        write_bt709_pixel(&mut out_bot[dx0..dx0 + 4], y_row1[x0], rv, guv, bu);
                        write_bt709_pixel(
                            &mut out_bot[dx0 + 4..dx0 + 8],
                            y_row1[x0 + 1],
                            rv,
                            guv,
                            bu,
                        );
                    }
                    if fmt.crop_width & 1 != 0 {
                        let x = fmt.crop_width - 1;
                        let u = i32::from(uv_row[pairs * 2]) - 128;
                        let v = i32::from(uv_row[pairs * 2 + 1]) - 128;
                        let rv = 403 * v;
                        let guv = -48 * u - 120 * v;
                        let bu = 475 * u;
                        let dx = x * 4;
                        write_bt709_pixel(&mut out_top[dx..dx + 4], y_row0[x], rv, guv, bu);
                        write_bt709_pixel(&mut out_bot[dx..dx + 4], y_row1[x], rv, guv, bu);
                    }
                }
                ChromaPlanes::Planar {
                    u_base,
                    v_base,
                    c_stride,
                } => {
                    let c_off = crow * c_stride + crop_chroma_x;
                    let u_row = &buf[u_base + c_off..u_base + c_off + chroma_w];
                    let v_row = &buf[v_base + c_off..v_base + c_off + chroma_w];
                    let pairs = fmt.crop_width / 2;
                    for p in 0..pairs {
                        let u = i32::from(u_row[p]) - 128;
                        let v = i32::from(v_row[p]) - 128;
                        let rv = 403 * v;
                        let guv = -48 * u - 120 * v;
                        let bu = 475 * u;
                        let x0 = p * 2;
                        let dx0 = p * 8;
                        write_bt709_pixel(&mut out_top[dx0..dx0 + 4], y_row0[x0], rv, guv, bu);
                        write_bt709_pixel(
                            &mut out_top[dx0 + 4..dx0 + 8],
                            y_row0[x0 + 1],
                            rv,
                            guv,
                            bu,
                        );
                        write_bt709_pixel(&mut out_bot[dx0..dx0 + 4], y_row1[x0], rv, guv, bu);
                        write_bt709_pixel(
                            &mut out_bot[dx0 + 4..dx0 + 8],
                            y_row1[x0 + 1],
                            rv,
                            guv,
                            bu,
                        );
                    }
                    if fmt.crop_width & 1 != 0 {
                        let x = fmt.crop_width - 1;
                        let u = i32::from(u_row[pairs]) - 128;
                        let v = i32::from(v_row[pairs]) - 128;
                        let rv = 403 * v;
                        let guv = -48 * u - 120 * v;
                        let bu = 475 * u;
                        let dx = x * 4;
                        write_bt709_pixel(&mut out_top[dx..dx + 4], y_row0[x], rv, guv, bu);
                        write_bt709_pixel(&mut out_bot[dx..dx + 4], y_row1[x], rv, guv, bu);
                    }
                }
            }
            row += 2;
        }
        if row < band_rows {
            convert_single_row(
                buf,
                fmt,
                chroma,
                band_start_row + row,
                &mut band_rgba[row * row_bytes..(row + 1) * row_bytes],
            );
        }
    } else {
        for row in 0..band_rows {
            convert_single_row(
                buf,
                fmt,
                chroma,
                band_start_row + row,
                &mut band_rgba[row * row_bytes..(row + 1) * row_bytes],
            );
        }
    }
}

fn convert_single_row(
    buf: &[u8],
    fmt: &YuvOutputFormat,
    chroma: &ChromaPlanes,
    row: usize,
    out_row: &mut [u8],
) {
    let y_off = (fmt.crop_top + row) * fmt.stride + fmt.crop_left;
    let y_row = &buf[y_off..y_off + fmt.crop_width];
    let crow = (fmt.crop_top + row) / 2;

    match *chroma {
        ChromaPlanes::Nv12 { uv_base } => {
            let uv_off = uv_base + crow * fmt.stride;
            for (col, &y) in y_row.iter().enumerate() {
                let cx = ((fmt.crop_left + col) / 2) * 2;
                let u = i32::from(buf[uv_off + cx]) - 128;
                let v = i32::from(buf[uv_off + cx + 1]) - 128;
                let rv = 403 * v;
                let guv = -48 * u - 120 * v;
                let bu = 475 * u;
                write_bt709_pixel(&mut out_row[col * 4..col * 4 + 4], y, rv, guv, bu);
            }
        }
        ChromaPlanes::Planar {
            u_base,
            v_base,
            c_stride,
        } => {
            let c_off = crow * c_stride;
            for (col, &y) in y_row.iter().enumerate() {
                let cx = (fmt.crop_left + col) / 2;
                let u = i32::from(buf[u_base + c_off + cx]) - 128;
                let v = i32::from(buf[v_base + c_off + cx]) - 128;
                let rv = 403 * v;
                let guv = -48 * u - 120 * v;
                let bu = 475 * u;
                write_bt709_pixel(&mut out_row[col * 4..col * 4 + 4], y, rv, guv, bu);
            }
        }
    }
}

#[cfg(target_os = "android")]
mod ndk_impl {
    use core::ffi::{CStr, c_char, c_void};
    use core::ptr;
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    use ironrdp_egfx::decode::{
        DecodeStatus, DecodedFrame, DecodedPicture, DecoderError, DecoderResult, H264Decoder,
        Yuv420Frame,
    };
    use ironrdp_egfx::pdu::{avc_to_annex_b_into, is_avc_format};

    use super::{
        COLOR_FORMAT_QCOM_YUV420_SEMIPLANAR_32M, COLOR_FORMAT_YUV420_FLEXIBLE,
        COLOR_FORMAT_YUV420_PLANAR, COLOR_FORMAT_YUV420_SEMIPLANAR, YuvOutputFormat,
        convert_yuv_to_rgba, unpack_yuv_into,
    };

    const INFO_TRY_AGAIN_LATER: isize = -1;
    const INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
    const INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;

    const INPUT_TIMEOUT_US: i64 = 5_000;
    const OUTPUT_POLL_US: i64 = 500;
    const DECODE_DEADLINE: Duration = Duration::from_millis(120);
    const PTS_STEP_US: u64 = 16_667;

    #[repr(C)]
    struct AMediaCodec {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct AMediaFormat {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct AMediaCodecBufferInfo {
        offset: i32,
        size: i32,
        presentation_time_us: i64,
        flags: u32,
    }

    #[link(name = "mediandk")]
    unsafe extern "C" {
        fn AMediaCodec_createDecoderByType(mime_type: *const c_char) -> *mut AMediaCodec;
        fn AMediaCodec_configure(
            codec: *mut AMediaCodec,
            format: *const AMediaFormat,
            surface: *mut c_void,
            crypto: *mut c_void,
            flags: u32,
        ) -> i32;
        fn AMediaCodec_start(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_stop(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_flush(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_delete(codec: *mut AMediaCodec) -> i32;

        fn AMediaCodec_dequeueInputBuffer(codec: *mut AMediaCodec, timeout_us: i64) -> isize;
        fn AMediaCodec_getInputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            out_size: *mut usize,
        ) -> *mut u8;
        fn AMediaCodec_queueInputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            offset: isize,
            size: usize,
            time: u64,
            flags: u32,
        ) -> i32;

        fn AMediaCodec_dequeueOutputBuffer(
            codec: *mut AMediaCodec,
            info: *mut AMediaCodecBufferInfo,
            timeout_us: i64,
        ) -> isize;
        fn AMediaCodec_getOutputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            out_size: *mut usize,
        ) -> *const u8;
        fn AMediaCodec_releaseOutputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            render: bool,
        ) -> i32;
        fn AMediaCodec_getOutputFormat(codec: *mut AMediaCodec) -> *mut AMediaFormat;

        fn AMediaFormat_new() -> *mut AMediaFormat;
        fn AMediaFormat_delete(format: *mut AMediaFormat) -> i32;
        fn AMediaFormat_toString(format: *mut AMediaFormat) -> *const c_char;
        fn AMediaFormat_setString(
            format: *mut AMediaFormat,
            name: *const c_char,
            value: *const c_char,
        );
        fn AMediaFormat_setInt32(format: *mut AMediaFormat, name: *const c_char, value: i32);
        fn AMediaFormat_getInt32(
            format: *mut AMediaFormat,
            name: *const c_char,
            out: *mut i32,
        ) -> bool;
        fn AMediaFormat_getRect(
            format: *mut AMediaFormat,
            name: *const c_char,
            left: *mut i32,
            top: *mut i32,
            right: *mut i32,
            bottom: *mut i32,
        ) -> bool;
    }

    pub struct AndroidMediaCodecH264Decoder {
        codec: *mut AMediaCodec,
        output_format: YuvOutputFormat,
        pts_us: u64,
        frames_decoded: u64,
        pending_submitted: VecDeque<Instant>,
        annex_b: Vec<u8>,
        scratch_y: Vec<u8>,
        scratch_u: Vec<u8>,
        scratch_v: Vec<u8>,
    }

    // SAFETY: `AMediaCodec` 实例由本结构独占并在同一线程/互斥所有权下调用。
    unsafe impl Send for AndroidMediaCodecH264Decoder {}

    impl AndroidMediaCodecH264Decoder {
        pub fn new() -> DecoderResult<Self> {
            let codec = open_codec()?;
            Ok(Self {
                codec,
                output_format: YuvOutputFormat::default(),
                pts_us: 0,
                frames_decoded: 0,
                pending_submitted: VecDeque::new(),
                annex_b: Vec::new(),
                scratch_y: Vec::new(),
                scratch_u: Vec::new(),
                scratch_v: Vec::new(),
            })
        }

        fn ensure_codec(&mut self) -> DecoderResult<*mut AMediaCodec> {
            if self.codec.is_null() {
                self.codec = open_codec()?;
                self.output_format = YuvOutputFormat::default();
            }
            Ok(self.codec)
        }

        fn close_codec(&mut self) {
            self.pending_submitted.clear();
            if !self.codec.is_null() {
                // SAFETY: `self.codec` 来自 `AMediaCodec_createDecoderByType`。
                unsafe {
                    AMediaCodec_stop(self.codec);
                    AMediaCodec_delete(self.codec);
                }
                self.codec = ptr::null_mut();
            }
        }

        fn update_output_format(&mut self) {
            update_output_format_for(self.codec, &mut self.output_format);
        }

        fn queue_input(&mut self, data: &[u8]) -> DecoderResult<u64> {
            let codec = self.ensure_codec()?;
            let input = if is_avc_format(data) {
                avc_to_annex_b_into(data, &mut self.annex_b);
                self.annex_b.as_slice()
            } else {
                data
            };
            if input.is_empty() {
                return Err(DecoderError::msg("empty H.264 access unit"));
            }

            let mut input_idx = -1isize;
            for _ in 0..20 {
                // SAFETY: `codec` 有效。
                input_idx = unsafe { AMediaCodec_dequeueInputBuffer(codec, INPUT_TIMEOUT_US) };
                if input_idx >= 0 || input_idx < INFO_TRY_AGAIN_LATER {
                    break;
                }
                drain_nonblocking_for(codec, &mut self.output_format);
            }
            if input_idx < 0 {
                return Err(DecoderError::msg(format!(
                    "AMediaCodec dequeueInputBuffer timeout/error: {input_idx}"
                )));
            }

            let mut cap = 0usize;
            // SAFETY: `input_idx >= 0` 由上一步保证。
            let ptr = unsafe { AMediaCodec_getInputBuffer(codec, input_idx as usize, &mut cap) };
            if ptr.is_null() || cap < input.len() {
                return Err(DecoderError::msg(format!(
                    "AMediaCodec input buffer too small: cap={cap}, need={}",
                    input.len()
                )));
            }
            // SAFETY: `ptr` 至少包含 `cap >= input.len()` 字节可写。
            unsafe {
                ptr::copy_nonoverlapping(input.as_ptr(), ptr, input.len());
            }

            let sent_pts = self.pts_us;
            self.pts_us = self.pts_us.saturating_add(PTS_STEP_US);
            // SAFETY: `input_idx` 有效且已填充 `input.len()` 字节。
            let q_status = unsafe {
                AMediaCodec_queueInputBuffer(codec, input_idx as usize, 0, input.len(), sent_pts, 0)
            };
            if q_status != 0 {
                self.close_codec();
                return Err(DecoderError::msg(format!(
                    "AMediaCodec queueInputBuffer failed: {q_status}"
                )));
            }
            Ok(sent_pts)
        }

        fn try_dequeue_rgba(&mut self, timeout_us: i64) -> DecoderResult<Option<DecodedFrame>> {
            let codec = self.codec;
            if codec.is_null() {
                return Ok(None);
            }
            loop {
                let mut info = AMediaCodecBufferInfo {
                    offset: 0,
                    size: 0,
                    presentation_time_us: 0,
                    flags: 0,
                };
                // SAFETY: `codec` 与 `info` 有效。
                let out_idx =
                    unsafe { AMediaCodec_dequeueOutputBuffer(codec, &mut info, timeout_us) };
                if out_idx >= 0 {
                    let idx = out_idx as usize;
                    if info.size > 0 {
                        let mut buf_size = 0usize;
                        // SAFETY: `idx` 为有效输出缓冲索引。
                        let out_ptr =
                            unsafe { AMediaCodec_getOutputBuffer(codec, idx, &mut buf_size) };
                        let output_res = if out_ptr.is_null() {
                            Err(DecoderError::msg("AMediaCodec getOutputBuffer returned null"))
                        } else {
                            let offset = usize::try_from(info.offset.max(0)).unwrap_or(0);
                            let size = usize::try_from(info.size).unwrap_or(0);
                            if offset.saturating_add(size) > buf_size {
                                Err(DecoderError::msg("AMediaCodec output buffer bounds invalid"))
                            } else {
                                // SAFETY: `out_ptr` 在 `releaseOutputBuffer` 前保持只读有效。
                                let slice = unsafe { core::slice::from_raw_parts(out_ptr, buf_size) };
                                let rgba = convert_yuv_to_rgba(&slice[offset..offset + size], &self.output_format)?;
                                let w = u16::try_from(self.output_format.crop_width).unwrap_or(0);
                                let h = u16::try_from(self.output_format.crop_height).unwrap_or(0);
                                Ok((DecodedFrame::new(rgba, u32::from(w), u32::from(h)), w, h))
                            }
                        };
                        // SAFETY: 无论转换是否成功都必须归还输出缓冲。
                        unsafe {
                            AMediaCodec_releaseOutputBuffer(codec, idx, false);
                        }
                        if let Ok((frame, w, h)) = output_res {
                            let elapsed_ms = self
                                .pending_submitted
                                .pop_front()
                                .map_or(0, |t| t.elapsed().as_millis().min(u128::from(u32::MAX)) as u32);
                            super::LAST_DECODE_MS.store(elapsed_ms, std::sync::atomic::Ordering::Relaxed);
                            if self.frames_decoded == 0 || self.frames_decoded % 300 == 0 {
                                crate::android::log_info(&format!(
                                    "AMediaCodec 异步RGBA #{}: {}x{}, 耗时={}ms",
                                    self.frames_decoded + 1,
                                    w,
                                    h,
                                    elapsed_ms
                                ));
                            }
                            self.frames_decoded += 1;
                            return Ok(Some(frame));
                        }
                        return Err(output_res.unwrap_err());
                    }
                    // SAFETY: 空输出缓冲立即释放并继续等待有效图像。
                    unsafe {
                        AMediaCodec_releaseOutputBuffer(codec, idx, false);
                    }
                } else if out_idx == INFO_OUTPUT_FORMAT_CHANGED {
                    self.update_output_format();
                } else if out_idx == INFO_OUTPUT_BUFFERS_CHANGED {
                    continue;
                } else if out_idx == INFO_TRY_AGAIN_LATER {
                    return Ok(None);
                } else {
                    self.close_codec();
                    return Err(DecoderError::msg(format!(
                        "AMediaCodec dequeueOutputBuffer error: {out_idx}"
                    )));
                }
            }
        }

        fn decode_with<T>(
            &mut self,
            data: &[u8],
            label: &str,
            on_output: impl FnOnce(
                &[u8],
                &YuvOutputFormat,
                &mut Vec<u8>,
                &mut Vec<u8>,
                &mut Vec<u8>,
            ) -> DecoderResult<(T, u16, u16)>,
        ) -> DecoderResult<T> {
            let sent_pts = self.queue_input(data)?;
            let codec = self.codec;

            let started = Instant::now();
            loop {
                let mut info = AMediaCodecBufferInfo {
                    offset: 0,
                    size: 0,
                    presentation_time_us: 0,
                    flags: 0,
                };
                // SAFETY: `codec` 与 `info` 有效。
                let out_idx =
                    unsafe { AMediaCodec_dequeueOutputBuffer(codec, &mut info, OUTPUT_POLL_US) };
                if out_idx >= 0 {
                    let idx = out_idx as usize;
                    if info.size > 0 {
                        let mut buf_size = 0usize;
                        // SAFETY: `idx` 为有效输出缓冲索引。
                        let out_ptr =
                            unsafe { AMediaCodec_getOutputBuffer(codec, idx, &mut buf_size) };
                        let output_res = if out_ptr.is_null() {
                            Err(DecoderError::msg("AMediaCodec getOutputBuffer returned null"))
                        } else {
                            let offset = usize::try_from(info.offset.max(0)).unwrap_or(0);
                            let size = usize::try_from(info.size).unwrap_or(0);
                            if offset.saturating_add(size) > buf_size {
                                Err(DecoderError::msg("AMediaCodec output buffer bounds invalid"))
                            } else {
                                // SAFETY: `out_ptr` 在 `releaseOutputBuffer` 前保持只读有效。
                                let slice = unsafe { core::slice::from_raw_parts(out_ptr, buf_size) };
                                on_output(
                                    &slice[offset..offset + size],
                                    &self.output_format,
                                    &mut self.scratch_y,
                                    &mut self.scratch_u,
                                    &mut self.scratch_v,
                                )
                            }
                        };
                        // SAFETY: 无论转换是否成功都必须归还输出缓冲。
                        unsafe {
                            AMediaCodec_releaseOutputBuffer(codec, idx, false);
                        }
                        if let Ok((_, w, h)) = &output_res {
                            let elapsed_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
                            super::LAST_DECODE_MS.store(elapsed_ms, std::sync::atomic::Ordering::Relaxed);
                            if self.frames_decoded == 0 || self.frames_decoded % 300 == 0 {
                                crate::android::log_info(&format!(
                                    "AMediaCodec {label} #{}: {}x{}, pts_match={}, 耗时={}ms",
                                    self.frames_decoded + 1,
                                    w,
                                    h,
                                    info.presentation_time_us == sent_pts as i64,
                                    elapsed_ms
                                ));
                            }
                            self.frames_decoded += 1;
                        }
                        return output_res.map(|(val, _, _)| val);
                    }
                    // SAFETY: 空输出缓冲立即释放并继续等待有效图像。
                    unsafe {
                        AMediaCodec_releaseOutputBuffer(codec, idx, false);
                    }
                } else if out_idx == INFO_OUTPUT_FORMAT_CHANGED {
                    self.update_output_format();
                } else if out_idx == INFO_OUTPUT_BUFFERS_CHANGED {
                    continue;
                } else if out_idx == INFO_TRY_AGAIN_LATER {
                    if started.elapsed() >= DECODE_DEADLINE {
                        return Err(DecoderError::msg(
                            "AMediaCodec output timed out waiting for decoded frame",
                        ));
                    }
                } else {
                    self.close_codec();
                    return Err(DecoderError::msg(format!(
                        "AMediaCodec dequeueOutputBuffer error: {out_idx}"
                    )));
                }
            }
        }
    }

    fn update_output_format_for(codec: *mut AMediaCodec, output_format: &mut YuvOutputFormat) {
        if codec.is_null() {
            return;
        }
        // SAFETY: `codec` 有效；返回的 `AMediaFormat` 需由调用方释放。
        let fmt = unsafe { AMediaCodec_getOutputFormat(codec) };
        if fmt.is_null() {
            return;
        }
        let summary = unsafe {
            let raw = AMediaFormat_toString(fmt);
            if raw.is_null() {
                String::new()
            } else {
                CStr::from_ptr(raw).to_string_lossy().into_owned()
            }
        };

        let get_i32 = |key: &CStr| -> Option<i32> {
            let mut val = 0i32;
            // SAFETY: `fmt` 与 `key` 均有效。
            unsafe { AMediaFormat_getInt32(fmt, key.as_ptr(), &mut val) }.then_some(val)
        };

        let color_format = get_i32(c"color-format").unwrap_or(output_format.color_format);
        let width = get_i32(c"width")
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(output_format.width);
        let height = get_i32(c"height")
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(output_format.height);
        let stride = get_i32(c"stride")
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v >= width)
            .unwrap_or(width);
        let slice_height = get_i32(c"slice-height")
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v >= height)
            .unwrap_or(height);

        let (mut cl, mut ct, mut cr, mut cb) = (0i32, 0i32, 0i32, 0i32);
        // SAFETY: `fmt` 与输出指针均有效。
        let has_rect = unsafe {
            AMediaFormat_getRect(fmt, c"crop".as_ptr(), &mut cl, &mut ct, &mut cr, &mut cb)
        };
        let (crop_left, crop_top, crop_width, crop_height) = if has_rect && cr >= cl && cb >= ct {
            let l = usize::try_from(cl.max(0)).unwrap_or(0);
            let t = usize::try_from(ct.max(0)).unwrap_or(0);
            let r = usize::try_from(cr + 1).unwrap_or(width).min(width);
            let b = usize::try_from(cb + 1).unwrap_or(height).min(height);
            (l, t, r.saturating_sub(l), b.saturating_sub(t))
        } else if let (Some(l), Some(t), Some(r), Some(b)) = (
            get_i32(c"crop-left"),
            get_i32(c"crop-top"),
            get_i32(c"crop-right"),
            get_i32(c"crop-bottom"),
        ) && r >= l
            && b >= t
        {
            let l = usize::try_from(l.max(0)).unwrap_or(0);
            let t = usize::try_from(t.max(0)).unwrap_or(0);
            let r = usize::try_from(r + 1).unwrap_or(width).min(width);
            let b = usize::try_from(b + 1).unwrap_or(height).min(height);
            (l, t, r.saturating_sub(l), b.saturating_sub(t))
        } else {
            (0, 0, width, height)
        };

        // SAFETY: 释放 `AMediaCodec_getOutputFormat` 返回的 format。
        unsafe {
            AMediaFormat_delete(fmt);
        }

        *output_format = YuvOutputFormat {
            color_format,
            width,
            height,
            stride,
            slice_height,
            crop_left,
            crop_top,
            crop_width,
            crop_height,
        };
        crate::android::log_info(&format!(
            "AMediaCodec 输出格式变更: {:?} | {}",
            *output_format, summary
        ));
    }

    fn drain_nonblocking_for(codec: *mut AMediaCodec, output_format: &mut YuvOutputFormat) {
        if codec.is_null() {
            return;
        }
        loop {
            let mut info = AMediaCodecBufferInfo {
                offset: 0,
                size: 0,
                presentation_time_us: 0,
                flags: 0,
            };
            // SAFETY: `codec` 与 `info` 有效。
            let idx = unsafe { AMediaCodec_dequeueOutputBuffer(codec, &mut info, 0) };
            if idx >= 0 {
                // SAFETY: 释放陈旧输出缓冲。
                unsafe {
                    AMediaCodec_releaseOutputBuffer(codec, idx as usize, false);
                }
            } else if idx == INFO_OUTPUT_FORMAT_CHANGED {
                update_output_format_for(codec, output_format);
            } else {
                break;
            }
        }
    }

    impl Drop for AndroidMediaCodecH264Decoder {
        fn drop(&mut self) {
            self.close_codec();
        }
    }

    impl H264Decoder for AndroidMediaCodecH264Decoder {
        fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
            self.decode_with(data, "已解码RGBA", |slice, fmt, _, _, _| {
                let rgba = convert_yuv_to_rgba(slice, fmt)?;
                let w = u16::try_from(fmt.crop_width).unwrap_or(0);
                let h = u16::try_from(fmt.crop_height).unwrap_or(0);
                Ok((
                    DecodedFrame::new(rgba, u32::from(w), u32::from(h)),
                    w,
                    h,
                ))
            })
        }

        fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            let mut frame = Yuv420Frame::default();
            self.decode_yuv420_into(data, &mut frame)?;
            Ok(frame)
        }

        fn decode_yuv420_into(&mut self, data: &[u8], out: &mut Yuv420Frame) -> DecoderResult<()> {
            self.decode_with(data, "已解码YUV", |slice, fmt, sy, su, sv| {
                unpack_yuv_into(slice, fmt, sy, su, sv, out)?;
                Ok(((), out.width(), out.height()))
            })
        }

        fn submit(&mut self, data: &[u8]) -> DecoderResult<DecodeStatus> {
            self.queue_input(data)?;
            self.pending_submitted.push_back(Instant::now());
            if self.pending_submitted.len() == 1
                && let Some(frame) = self.try_dequeue_rgba(0)?
            {
                return Ok(DecodeStatus::Ready(DecodedPicture::Rgba(frame)));
            }
            Ok(DecodeStatus::Pending)
        }

        fn poll_decoded(&mut self) -> Option<DecoderResult<DecodedPicture>> {
            if self.pending_submitted.is_empty() {
                return None;
            }
            match self.try_dequeue_rgba(0) {
                Ok(Some(frame)) => Some(Ok(DecodedPicture::Rgba(frame))),
                Ok(None) => None,
                Err(err) => {
                    self.pending_submitted.pop_front();
                    Some(Err(err))
                }
            }
        }

        fn supports_yuv420(&self) -> bool {
            false
        }

        fn submit_returns_yuv420(&self) -> bool {
            true
        }

        fn reset(&mut self) {
            self.pending_submitted.clear();
            if !self.codec.is_null() {
                // SAFETY: `self.codec` 有效。
                let status = unsafe { AMediaCodec_flush(self.codec) };
                if status != 0 {
                    crate::android::log_info(&format!(
                        "AMediaCodec_flush 失败 ({status})，将在下次解码时重建"
                    ));
                    self.close_codec();
                }
            }
        }
    }

    fn open_codec() -> DecoderResult<*mut AMediaCodec> {
        let candidates = [
            Some(COLOR_FORMAT_YUV420_SEMIPLANAR),
            Some(COLOR_FORMAT_YUV420_FLEXIBLE),
            Some(COLOR_FORMAT_YUV420_PLANAR),
            None,
        ];

        for color_format in candidates {
            // SAFETY: NDK `video/avc` MIME 字符串。
            let codec = unsafe { AMediaCodec_createDecoderByType(c"video/avc".as_ptr()) };
            if codec.is_null() {
                return Err(DecoderError::msg(
                    "AMediaCodec_createDecoderByType(video/avc) returned null",
                ));
            }
            // SAFETY: 创建并配置 `AMediaFormat`。
            let format = unsafe { AMediaFormat_new() };
            if format.is_null() {
                unsafe { AMediaCodec_delete(codec) };
                return Err(DecoderError::msg("AMediaFormat_new returned null"));
            }
            unsafe {
                AMediaFormat_setString(format, c"mime".as_ptr(), c"video/avc".as_ptr());
                AMediaFormat_setInt32(format, c"width".as_ptr(), 1920);
                AMediaFormat_setInt32(format, c"height".as_ptr(), 1080);
                AMediaFormat_setInt32(format, c"max-width".as_ptr(), 3840);
                AMediaFormat_setInt32(format, c"max-height".as_ptr(), 2160);
                AMediaFormat_setInt32(format, c"low-latency".as_ptr(), 1);
                AMediaFormat_setInt32(format, c"priority".as_ptr(), 0);
                AMediaFormat_setInt32(format, c"frame-rate".as_ptr(), 60);
                if color_format.is_some() {
                    AMediaFormat_setInt32(format, c"operating-rate".as_ptr(), 60);
                }
                AMediaFormat_setInt32(
                    format,
                    c"vendor.qti-ext-dec-low-latency.enable".as_ptr(),
                    1,
                );
                AMediaFormat_setInt32(
                    format,
                    c"vendor.rtc-ext-dec-low-latency.enable".as_ptr(),
                    1,
                );
                if let Some(cf) = color_format {
                    AMediaFormat_setInt32(format, c"color-format".as_ptr(), cf);
                }
            }

            // SAFETY: 配置无 Surface 的 ByteBuffer 解码器。
            let cfg_status = unsafe {
                AMediaCodec_configure(codec, format, ptr::null_mut(), ptr::null_mut(), 0)
            };
            unsafe { AMediaFormat_delete(format) };

            if cfg_status != 0 {
                crate::android::log_info(&format!(
                    "AMediaCodec_configure 尝试 color-format={color_format:?} 失败: {cfg_status}"
                ));
                unsafe { AMediaCodec_delete(codec) };
                continue;
            }

            // SAFETY: 已配置成功的 codec。
            let start_status = unsafe { AMediaCodec_start(codec) };
            if start_status != 0 {
                crate::android::log_info(&format!(
                    "AMediaCodec_start 失败 ({start_status})，color-format={color_format:?}"
                ));
                unsafe { AMediaCodec_delete(codec) };
                continue;
            }

            crate::android::log_info(&format!(
                "AMediaCodec H.264 解码器已启动 (请求 color-format={color_format:?}, 含 QCOM={COLOR_FORMAT_QCOM_YUV420_SEMIPLANAR_32M:#x})"
            ));
            return Ok(codec);
        }

        Err(DecoderError::msg(
            "failed to configure AMediaCodec video/avc with any YUV420 format",
        ))
    }

    fn open_surface_codec(
        window_ptr: *mut c_void,
        init_w: u16,
        init_h: u16,
    ) -> DecoderResult<*mut AMediaCodec> {
        let w = i32::from(init_w.max(16));
        let h = i32::from(init_h.max(16));
        let mut last_err = String::new();
        for round in 0..2 {
            if round > 0 {
                std::thread::sleep(Duration::from_millis(80));
            }
            for low_latency_full in [true, false] {
                // SAFETY: NDK `video/avc` MIME 字符串。
                let codec = unsafe { AMediaCodec_createDecoderByType(c"video/avc".as_ptr()) };
                if codec.is_null() {
                    return Err(DecoderError::msg(
                        "AMediaCodec_createDecoderByType(video/avc) returned null",
                    ));
                }
                let format = unsafe { AMediaFormat_new() };
                if format.is_null() {
                    unsafe { AMediaCodec_delete(codec) };
                    return Err(DecoderError::msg("AMediaFormat_new returned null"));
                }
                unsafe {
                    AMediaFormat_setString(format, c"mime".as_ptr(), c"video/avc".as_ptr());
                    AMediaFormat_setInt32(format, c"width".as_ptr(), w);
                    AMediaFormat_setInt32(format, c"height".as_ptr(), h);
                    AMediaFormat_setInt32(format, c"max-width".as_ptr(), 3840);
                    AMediaFormat_setInt32(format, c"max-height".as_ptr(), 2160);
                    AMediaFormat_setInt32(format, c"low-latency".as_ptr(), 1);
                    if low_latency_full {
                        AMediaFormat_setInt32(format, c"priority".as_ptr(), 0);
                        AMediaFormat_setInt32(format, c"frame-rate".as_ptr(), 60);
                        AMediaFormat_setInt32(format, c"operating-rate".as_ptr(), 60);
                        AMediaFormat_setInt32(
                            format,
                            c"vendor.qti-ext-dec-low-latency.enable".as_ptr(),
                            1,
                        );
                        AMediaFormat_setInt32(
                            format,
                            c"vendor.rtc-ext-dec-low-latency.enable".as_ptr(),
                            1,
                        );
                    }
                }
                let cfg_status = unsafe {
                    AMediaCodec_configure(codec, format, window_ptr, ptr::null_mut(), 0)
                };
                unsafe { AMediaFormat_delete(format) };
                if cfg_status != 0 {
                    last_err = format!("AMediaCodec_configure(surface) 失败: {cfg_status}");
                    crate::android::log_info(&last_err);
                    unsafe { AMediaCodec_delete(codec) };
                    continue;
                }
                let start_status = unsafe { AMediaCodec_start(codec) };
                if start_status != 0 {
                    last_err = format!("AMediaCodec_start(surface) 失败: {start_status}");
                    crate::android::log_info(&last_err);
                    unsafe { AMediaCodec_delete(codec) };
                    continue;
                }
                crate::android::log_info(&format!(
                    "AMediaCodec Surface 零拷贝 H.264 解码器已启动 ({w}x{h}, full_ll={low_latency_full}, round={round})"
                ));
                return Ok(codec);
            }
        }
        Err(DecoderError::msg(if last_err.is_empty() {
            "failed to configure AMediaCodec Surface video/avc".to_string()
        } else {
            last_err
        }))
    }

    pub struct AndroidSurfaceH264Decoder {
        codec: *mut AMediaCodec,
        window: crate::android::surface::AcquiredNativeWindow,
        output_format: YuvOutputFormat,
        fallback_w: u16,
        fallback_h: u16,
        pts_us: u64,
        frames_decoded: u64,
        pending_submitted: VecDeque<Instant>,
        annex_b: Vec<u8>,
    }

    // SAFETY: `AMediaCodec` 与 `AcquiredNativeWindow` 均仅在当前解码线程独占使用，且释放顺序由 Drop 保证。
    unsafe impl Send for AndroidSurfaceH264Decoder {}

    impl AndroidSurfaceH264Decoder {
        pub fn new(
            window: crate::android::surface::AcquiredNativeWindow,
            init_w: u16,
            init_h: u16,
        ) -> DecoderResult<Self> {
            let codec = open_surface_codec(window.as_ptr(), init_w, init_h)?;
            Ok(Self {
                codec,
                window,
                output_format: YuvOutputFormat::default(),
                fallback_w: init_w,
                fallback_h: init_h,
                pts_us: 0,
                frames_decoded: 0,
                pending_submitted: VecDeque::new(),
                annex_b: Vec::new(),
            })
        }

        pub fn window_id(&self) -> usize {
            self.window.id()
        }

        pub fn has_pending(&self) -> bool {
            !self.pending_submitted.is_empty()
        }

        fn close_codec(&mut self) {
            self.pending_submitted.clear();
            if !self.codec.is_null() {
                // SAFETY: 必须先停止并销毁绑定了 Surface 的 MediaCodec，再释放 `self.window`。
                unsafe {
                    AMediaCodec_stop(self.codec);
                    AMediaCodec_delete(self.codec);
                }
                self.codec = ptr::null_mut();
            }
        }

        fn drain_surface_outputs(
            codec: *mut AMediaCodec,
            output_format: &mut YuvOutputFormat,
            pending_submitted: &mut VecDeque<Instant>,
            frames_decoded: &mut u64,
        ) {
            if codec.is_null() {
                return;
            }
            let mut latest: Option<usize> = None;
            loop {
                let mut info = AMediaCodecBufferInfo {
                    offset: 0,
                    size: 0,
                    presentation_time_us: 0,
                    flags: 0,
                };
                let out_idx = unsafe { AMediaCodec_dequeueOutputBuffer(codec, &mut info, 0) };
                if out_idx >= 0 {
                    pending_submitted.pop_front();
                    let is_frame = (info.flags & (2 | 4)) == 0;
                    if is_frame {
                        if let Some(prev) = latest.replace(out_idx as usize) {
                            unsafe { AMediaCodec_releaseOutputBuffer(codec, prev, false) };
                        }
                    } else {
                        unsafe { AMediaCodec_releaseOutputBuffer(codec, out_idx as usize, false) };
                    }
                } else if out_idx == INFO_OUTPUT_FORMAT_CHANGED {
                    update_output_format_for(codec, output_format);
                } else if out_idx == INFO_OUTPUT_BUFFERS_CHANGED {
                    continue;
                } else {
                    break;
                }
            }
            if let Some(idx) = latest {
                unsafe { AMediaCodec_releaseOutputBuffer(codec, idx, true) };
                *frames_decoded += 1;
            }
        }

        pub fn submit(&mut self, data: &[u8]) -> DecoderResult<()> {
            if self.codec.is_null() {
                return Err(DecoderError::msg("Surface AMediaCodec is closed"));
            }
            let input = if is_avc_format(data) {
                avc_to_annex_b_into(data, &mut self.annex_b);
                self.annex_b.as_slice()
            } else {
                data
            };
            if input.is_empty() {
                return Err(DecoderError::msg("empty H.264 access unit"));
            }

            let mut input_idx = -1isize;
            for _ in 0..24 {
                input_idx = unsafe { AMediaCodec_dequeueInputBuffer(self.codec, INPUT_TIMEOUT_US) };
                if input_idx >= 0 || input_idx < INFO_TRY_AGAIN_LATER {
                    break;
                }
                Self::drain_surface_outputs(
                    self.codec,
                    &mut self.output_format,
                    &mut self.pending_submitted,
                    &mut self.frames_decoded,
                );
            }
            if input_idx < 0 {
                return Err(DecoderError::msg(format!(
                    "AMediaCodec(surface) dequeueInputBuffer timeout/error: {input_idx}"
                )));
            }

            let mut cap = 0usize;
            let ptr = unsafe { AMediaCodec_getInputBuffer(self.codec, input_idx as usize, &mut cap) };
            if ptr.is_null() || cap < input.len() {
                return Err(DecoderError::msg(format!(
                    "AMediaCodec(surface) input buffer too small: cap={cap}, need={}",
                    input.len()
                )));
            }
            unsafe {
                ptr::copy_nonoverlapping(input.as_ptr(), ptr, input.len());
            }

            let sent_pts = self.pts_us;
            self.pts_us = self.pts_us.saturating_add(PTS_STEP_US);
            let q_status = unsafe {
                AMediaCodec_queueInputBuffer(
                    self.codec,
                    input_idx as usize,
                    0,
                    input.len(),
                    sent_pts,
                    0,
                )
            };
            if q_status != 0 {
                self.close_codec();
                return Err(DecoderError::msg(format!(
                    "AMediaCodec(surface) queueInputBuffer failed: {q_status}"
                )));
            }
            if self.pending_submitted.len() >= 32 {
                self.pending_submitted.pop_front();
            }
            self.pending_submitted.push_back(Instant::now());
            Ok(())
        }

        pub fn poll_render(&mut self, render_enabled: bool) -> DecoderResult<Option<(u16, u16)>> {
            let codec = self.codec;
            if codec.is_null() {
                return Ok(None);
            }
            let mut latest: Option<(usize, u32)> = None;
            loop {
                let mut info = AMediaCodecBufferInfo {
                    offset: 0,
                    size: 0,
                    presentation_time_us: 0,
                    flags: 0,
                };
                let out_idx = unsafe { AMediaCodec_dequeueOutputBuffer(codec, &mut info, 0) };
                if out_idx >= 0 {
                    let dec_ms = self
                        .pending_submitted
                        .pop_front()
                        .map_or(0, |t| t.elapsed().as_millis().min(u128::from(u32::MAX)) as u32);
                    let is_frame = (info.flags & (2 | 4)) == 0;
                    if is_frame {
                        if let Some((prev_idx, _)) = latest.replace((out_idx as usize, dec_ms)) {
                            unsafe { AMediaCodec_releaseOutputBuffer(codec, prev_idx, false) };
                        }
                    } else {
                        unsafe { AMediaCodec_releaseOutputBuffer(codec, out_idx as usize, false) };
                    }
                } else if out_idx == INFO_OUTPUT_FORMAT_CHANGED {
                    update_output_format_for(codec, &mut self.output_format);
                } else if out_idx == INFO_OUTPUT_BUFFERS_CHANGED {
                    continue;
                } else if out_idx == INFO_TRY_AGAIN_LATER {
                    break;
                } else {
                    if let Some((prev_idx, _)) = latest.take() {
                        unsafe { AMediaCodec_releaseOutputBuffer(codec, prev_idx, false) };
                    }
                    self.close_codec();
                    return Err(DecoderError::msg(format!(
                        "AMediaCodec(surface) dequeueOutputBuffer error: {out_idx}"
                    )));
                }
            }

            let Some((idx, dec_ms)) = latest else {
                return Ok(None);
            };
            let rel_rc = unsafe { AMediaCodec_releaseOutputBuffer(codec, idx, render_enabled) };
            if rel_rc != 0 {
                return Err(DecoderError::msg(format!(
                    "AMediaCodec(surface) releaseOutputBuffer failed: {rel_rc}"
                )));
            }
            if !render_enabled {
                return Ok(None);
            }
            super::LAST_DECODE_MS.store(dec_ms, std::sync::atomic::Ordering::Relaxed);
            let w = if self.output_format.crop_width > 0 {
                u16::try_from(self.output_format.crop_width).unwrap_or(self.fallback_w)
            } else {
                self.fallback_w
            };
            let h = if self.output_format.crop_height > 0 {
                u16::try_from(self.output_format.crop_height).unwrap_or(self.fallback_h)
            } else {
                self.fallback_h
            };
            if self.frames_decoded == 0 || self.frames_decoded % 300 == 0 {
                crate::android::log_info(&format!(
                    "AMediaCodec Surface 直出 #{}: {}x{}, 耗时={}ms",
                    self.frames_decoded + 1,
                    w,
                    h,
                    dec_ms
                ));
            }
            self.frames_decoded += 1;
            Ok(Some((w, h)))
        }
    }

    impl Drop for AndroidSurfaceH264Decoder {
        fn drop(&mut self) {
            self.close_codec();
        }
    }
}

#[cfg(target_os = "android")]
pub use ndk_impl::{AndroidMediaCodecH264Decoder, AndroidSurfaceH264Decoder};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_nv12_with_stride_slice_height_and_crop() {
        // 6x4 buffer with stride=8, slice_height=6, cropped to (left=2, top=2, 4x2)
        let mut buf = vec![0u8; 8 * 6 + 8 * 3];
        // Row 2 (y=2), cols 2..6 -> 10, 20, 30, 40
        buf[2 * 8 + 2..2 * 8 + 6].copy_from_slice(&[10, 20, 30, 40]);
        // Row 3 (y=3), cols 2..6 -> 50, 60, 70, 80
        buf[3 * 8 + 2..3 * 8 + 6].copy_from_slice(&[50, 60, 70, 80]);
        // UV plane at 8*6=48; chroma row 1 (=top/2) starts at 48 + 8 = 56, chroma x=2..6 -> (U1,V1,U2,V2)
        buf[48 + 8 + 2..48 + 8 + 6].copy_from_slice(&[101, 201, 102, 202]);

        let fmt = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: 6,
            height: 4,
            stride: 8,
            slice_height: 6,
            crop_left: 2,
            crop_top: 2,
            crop_width: 4,
            crop_height: 2,
        };
        let (mut sy, mut su, mut sv) = (Vec::new(), Vec::new(), Vec::new());
        let mut out = Yuv420Frame::default();
        unpack_yuv_into(&buf, &fmt, &mut sy, &mut su, &mut sv, &mut out).unwrap();

        assert_eq!(out.width(), 4);
        assert_eq!(out.height(), 2);
        assert_eq!(out.luma_row(0).unwrap(), &[10, 20, 30, 40]);
        assert_eq!(out.luma_row(1).unwrap(), &[50, 60, 70, 80]);
        assert_eq!(out.u_row(0).unwrap(), &[101, 102]);
        assert_eq!(out.v_row(0).unwrap(), &[201, 202]);
    }

    #[test]
    fn unpacks_i420_with_stride_slice_height_and_crop() {
        // stride=8, slice_height=4, U at 32 (c_stride=4, c_slice=2 -> 8 bytes), V at 40
        let mut buf = vec![0u8; 32 + 8 + 8];
        buf[2..6].copy_from_slice(&[11, 22, 33, 44]);
        buf[8 + 2..8 + 6].copy_from_slice(&[55, 66, 77, 88]);
        // crop_left=2 -> chroma_x=1, width=4 -> chroma_w=2
        buf[32 + 1..32 + 3].copy_from_slice(&[120, 121]);
        buf[40 + 1..40 + 3].copy_from_slice(&[220, 221]);

        let fmt = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_PLANAR,
            width: 6,
            height: 4,
            stride: 8,
            slice_height: 4,
            crop_left: 2,
            crop_top: 0,
            crop_width: 4,
            crop_height: 2,
        };
        let (mut sy, mut su, mut sv) = (Vec::new(), Vec::new(), Vec::new());
        let mut out = Yuv420Frame::default();
        unpack_yuv_into(&buf, &fmt, &mut sy, &mut su, &mut sv, &mut out).unwrap();

        assert_eq!(out.luma_row(0).unwrap(), &[11, 22, 33, 44]);
        assert_eq!(out.luma_row(1).unwrap(), &[55, 66, 77, 88]);
        assert_eq!(out.u_row(0).unwrap(), &[120, 121]);
        assert_eq!(out.v_row(0).unwrap(), &[220, 221]);
    }

    #[test]
    fn unpack_rejects_short_buffer_without_panic() {
        let fmt = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: 4,
            height: 4,
            stride: 4,
            slice_height: 4,
            crop_left: 0,
            crop_top: 0,
            crop_width: 4,
            crop_height: 4,
        };
        let (mut sy, mut su, mut sv) = (Vec::new(), Vec::new(), Vec::new());
        let mut out = Yuv420Frame::default();
        assert!(unpack_yuv_into(&[0u8; 10], &fmt, &mut sy, &mut su, &mut sv, &mut out).is_err());
    }

    #[test]
    fn unpack_reuses_frame_for_odd_dimensions() {
        let fmt = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: 4,
            height: 4,
            stride: 4,
            slice_height: 4,
            crop_left: 0,
            crop_top: 0,
            crop_width: 3,
            crop_height: 3,
        };
        let mut buf = vec![42u8; 16 + 8];
        buf[16..24].fill(128);
        let (mut sy, mut su, mut sv) = (Vec::new(), Vec::new(), Vec::new());
        let mut out = Yuv420Frame::default();
        unpack_yuv_into(&buf, &fmt, &mut sy, &mut su, &mut sv, &mut out).unwrap();
        assert_eq!(out.width(), 3);
        assert_eq!(out.height(), 3);
        assert_eq!(out.u_row(1).unwrap().len(), 2);
        // Re-run into same `out` with even dims
        let fmt_even = YuvOutputFormat {
            crop_width: 4,
            crop_height: 4,
            ..fmt
        };
        unpack_yuv_into(&buf, &fmt_even, &mut sy, &mut su, &mut sv, &mut out).unwrap();
        assert_eq!(out.width(), 4);
        assert_eq!(out.height(), 4);
    }

    #[test]
    fn unpacks_contiguous_nv12_zero_copy_y_and_vectorized_uv() {
        // 34x4 (chroma_w=17: tests 16-byte NEON chunk + 1-byte remainder)
        let w = 34usize;
        let h = 4usize;
        let mut buf = vec![0u8; w * h + w * (h / 2)];
        for row in 0..h {
            for col in 0..w {
                buf[row * w + col] = ((row * 31 + col) & 0xff) as u8;
            }
        }
        let uv_base = w * h;
        for crow in 0..(h / 2) {
            for ccol in 0..(w / 2) {
                let idx = uv_base + crow * w + ccol * 2;
                buf[idx] = (100 + crow * 10 + ccol) as u8;
                buf[idx + 1] = (200 + crow * 10 + ccol) as u8;
            }
        }

        let fmt = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: w,
            height: h,
            stride: w,
            slice_height: h,
            crop_left: 0,
            crop_top: 0,
            crop_width: w,
            crop_height: h,
        };
        let (mut sy, mut su, mut sv) = (Vec::new(), Vec::new(), Vec::new());
        let mut out = Yuv420Frame::default();
        unpack_yuv_into(&buf, &fmt, &mut sy, &mut su, &mut sv, &mut out).unwrap();

        assert!(sy.is_empty());
        assert_eq!(out.luma_row(3).unwrap()[33], ((3 * 31 + 33) & 0xff) as u8);
        assert_eq!(out.u_row(1).unwrap()[0], 110);
        assert_eq!(out.u_row(1).unwrap()[16], 126);
        assert_eq!(out.v_row(1).unwrap()[16], 226);
    }

    #[test]
    fn converts_nv12_and_i420_to_rgba_matching_bt709_formula() {
        let mut nv12 = vec![0u8; 6 * 4 + 6 * 2];
        // Odd crop (1, 1) -> (3x3)
        for row in 0..4 {
            for col in 0..6 {
                nv12[row * 6 + col] = ((row * 40 + col * 20) & 0xff) as u8;
            }
        }
        let uv = 24;
        for crow in 0..2 {
            for ccol in 0..3 {
                nv12[uv + crow * 6 + ccol * 2] = (110 + crow * 15 + ccol * 7) as u8;
                nv12[uv + crow * 6 + ccol * 2 + 1] = (140 - crow * 10 + ccol * 5) as u8;
            }
        }
        let fmt_nv12 = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: 6,
            height: 4,
            stride: 6,
            slice_height: 4,
            crop_left: 1,
            crop_top: 1,
            crop_width: 3,
            crop_height: 3,
        };
        let rgba_nv12 = convert_yuv_to_rgba(&nv12, &fmt_nv12).unwrap();
        assert_eq!(rgba_nv12.len(), 3 * 3 * 4);

        // Equivalent I420 (even crop 0,0 -> 4x4)
        let mut i420 = vec![0u8; 4 * 4 + 4 + 4];
        for i in 0..16 {
            i420[i] = (i * 15) as u8;
        }
        i420[16..20].copy_from_slice(&[100, 140, 115, 155]);
        i420[20..24].copy_from_slice(&[150, 110, 135, 95]);
        let fmt_i420 = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_PLANAR,
            width: 4,
            height: 4,
            stride: 4,
            slice_height: 4,
            crop_left: 0,
            crop_top: 0,
            crop_width: 4,
            crop_height: 4,
        };
        let rgba_i420 = convert_yuv_to_rgba(&i420, &fmt_i420).unwrap();
        // Check pixel (3, 2) against direct BT.709 integer math
        let y = i32::from(i420[2 * 4 + 3]) << 8;
        let u = i32::from(i420[16 + 3]) - 128;
        let v = i32::from(i420[20 + 3]) - 128;
        let off = (2 * 4 + 3) * 4;
        assert_eq!(rgba_i420[off], ((y + 403 * v) >> 8).clamp(0, 255) as u8);
        assert_eq!(
            rgba_i420[off + 1],
            ((y - 48 * u - 120 * v) >> 8).clamp(0, 255) as u8
        );
        assert_eq!(rgba_i420[off + 2], ((y + 475 * u) >> 8).clamp(0, 255) as u8);
        assert_eq!(rgba_i420[off + 3], 0xFF);
    }

    #[test]
    fn parallel_nv12_conversion_matches_single_row_reference() {
        let w = 66usize;
        let h = 300usize;
        let mut buf = vec![0u8; w * h + w * (h / 2)];
        for row in 0..h {
            for col in 0..w {
                buf[row * w + col] = ((row * 17 + col * 3) & 0xff) as u8;
            }
        }
        let uv_base = w * h;
        for crow in 0..(h / 2) {
            for ccol in 0..(w / 2) {
                let idx = uv_base + crow * w + ccol * 2;
                buf[idx] = ((80 + crow + ccol * 5) & 0xff) as u8;
                buf[idx + 1] = ((160 + crow * 3 - ccol) & 0xff) as u8;
            }
        }
        let fmt = YuvOutputFormat {
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
            width: w,
            height: h,
            stride: w,
            slice_height: h,
            crop_left: 0,
            crop_top: 0,
            crop_width: w,
            crop_height: h,
        };
        let parallel = convert_yuv_to_rgba(&buf, &fmt).unwrap();
        let chroma = ChromaPlanes::Nv12 { uv_base };
        let mut reference = vec![0u8; w * h * 4];
        for row in 0..h {
            convert_single_row(
                &buf,
                &fmt,
                &chroma,
                row,
                &mut reference[row * w * 4..(row + 1) * w * 4],
            );
        }
        assert_eq!(parallel, reference);

        // Repeat with odd band height (non-multiple of 8) to confirm 100% row coverage & pool reset
        let mut fmt2 = fmt;
        fmt2.crop_height = 258;
        let parallel2 = convert_yuv_to_rgba(&buf, &fmt2).unwrap();
        assert_eq!(parallel2, reference[..w * 258 * 4]);
    }
}
