//! Android `ANativeWindow` 直接上屏：零 JNI 像素数组分配、零通道重排（`RgbX32` == `WINDOW_FORMAT_RGBX_8888`）。

use std::ffi::c_void;
use std::ptr::{NonNull, copy_nonoverlapping, null_mut};

use ironrdp::session::image::DecodedImage;
use jni::JNIEnv;
use jni::objects::JObject;

const WINDOW_FORMAT_RGBX_8888: i32 = 2;

#[repr(C)]
struct ANativeWindow {
    _private: [u8; 0],
}

#[repr(C)]
struct ANativeWindowBuffer {
    width: i32,
    height: i32,
    stride: i32,
    format: i32,
    bits: *mut c_void,
    reserved: [u32; 6],
}

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut c_void, surface: jni::sys::jobject) -> *mut ANativeWindow;
    fn ANativeWindow_acquire(window: *mut ANativeWindow);
    fn ANativeWindow_release(window: *mut ANativeWindow);
    fn ANativeWindow_setBuffersGeometry(
        window: *mut ANativeWindow,
        width: i32,
        height: i32,
        format: i32,
    ) -> i32;
    fn ANativeWindow_lock(
        window: *mut ANativeWindow,
        out_buffer: *mut ANativeWindowBuffer,
        in_out_dirty_bounds: *mut c_void,
    ) -> i32;
    fn ANativeWindow_unlockAndPost(window: *mut ANativeWindow) -> i32;
}

pub struct AcquiredNativeWindow {
    window: NonNull<ANativeWindow>,
}

// SAFETY: ANativeWindow 引用计数由 NDK 内部线程安全管理，且仅在单一解码器线程持有使用。
unsafe impl Send for AcquiredNativeWindow {}

impl AcquiredNativeWindow {
    pub fn as_ptr(&self) -> *mut c_void {
        self.window.as_ptr().cast()
    }

    pub fn id(&self) -> usize {
        self.window.as_ptr() as usize
    }
}

impl Drop for AcquiredNativeWindow {
    fn drop(&mut self) {
        // SAFETY: 与 `ANativeWindow_acquire` 配对释放引用计数。
        unsafe { ANativeWindow_release(self.window.as_ptr()) };
    }
}

pub struct NativeSurface {
    window: NonNull<ANativeWindow>,
    configured: (u16, u16),
}

// SAFETY: ANativeWindow 引用计数由 NDK 内部线程安全管理，且本对象仅在全局 Mutex 保护下使用。
unsafe impl Send for NativeSurface {}

impl NativeSurface {
    pub fn acquire_handle(&self) -> AcquiredNativeWindow {
        // SAFETY: `self.window` 在 `&self` 生命周期内有效。
        unsafe { ANativeWindow_acquire(self.window.as_ptr()) };
        AcquiredNativeWindow {
            window: self.window,
        }
    }

    pub fn from_surface(env: &JNIEnv, surface: &JObject) -> Option<Self> {
        if surface.is_null() {
            return None;
        }
        // SAFETY: env 与 surface 均来自当前有效 JNI 调用。
        let raw = unsafe { ANativeWindow_fromSurface(env.get_raw().cast(), surface.as_raw()) };
        NonNull::new(raw).map(|window| Self {
            window,
            configured: (0, 0),
        })
    }

    pub fn present(&mut self, image: &DecodedImage) -> bool {
        self.present_rgba(image.width(), image.height(), image.data())
    }

    pub fn present_rgba(&mut self, w: u16, h: u16, src: &[u8]) -> bool {
        if w == 0 || h == 0 {
            return false;
        }
        let ptr = self.window.as_ptr();
        if self.configured != (w, h) {
            // SAFETY: ptr 有效且几何尺寸由远端桌面尺寸给定。
            let rc = unsafe {
                ANativeWindow_setBuffersGeometry(
                    ptr,
                    i32::from(w),
                    i32::from(h),
                    WINDOW_FORMAT_RGBX_8888,
                )
            };
            if rc != 0 {
                return false;
            }
            self.configured = (w, h);
        }

        let mut buf = ANativeWindowBuffer {
            width: 0,
            height: 0,
            stride: 0,
            format: 0,
            bits: null_mut(),
            reserved: [0; 6],
        };
        // SAFETY: ptr 有效；out_buffer 指向栈上合法结构体。
        if unsafe { ANativeWindow_lock(ptr, &raw mut buf, null_mut()) } != 0 {
            return false;
        }
        if !buf.bits.is_null() && buf.width > 0 && buf.height > 0 && buf.stride > 0 {
            let src_stride = usize::from(w) * 4;
            let dst_stride = (buf.stride as usize) * 4;
            let copy_w = usize::from(w).min(buf.width as usize);
            let copy_h = usize::from(h).min(buf.height as usize);
            let row_bytes = copy_w * 4;
            if src.len() >= copy_h * src_stride {
                let dst_base = buf.bits.cast::<u8>();
                if dst_stride == src_stride && row_bytes == src_stride {
                    // SAFETY: 源切片与目标缓冲均至少包含 copy_h * src_stride 字节且互不重叠。
                    unsafe {
                        copy_nonoverlapping(src.as_ptr(), dst_base, copy_h * src_stride);
                    }
                } else {
                    for row in 0..copy_h {
                        // SAFETY: 每行偏移均在 copy_h * stride 范围内。
                        unsafe {
                            copy_nonoverlapping(
                                src.as_ptr().add(row * src_stride),
                                dst_base.add(row * dst_stride),
                                row_bytes,
                            );
                        }
                    }
                }
            }
        }
        // SAFETY: 与上方成功的 ANativeWindow_lock 配对调用。
        unsafe { ANativeWindow_unlockAndPost(ptr) == 0 }
    }

    pub fn clear(&mut self) {
        let ptr = self.window.as_ptr();
        if self.configured == (0, 0) {
            // SAFETY: ptr 有效，先设置最小几何尺寸以便填充深色背景。
            let rc = unsafe { ANativeWindow_setBuffersGeometry(ptr, 2, 2, WINDOW_FORMAT_RGBX_8888) };
            if rc != 0 {
                return;
            }
            self.configured = (2, 2);
        }
        let mut buf = ANativeWindowBuffer {
            width: 0,
            height: 0,
            stride: 0,
            format: 0,
            bits: null_mut(),
            reserved: [0; 6],
        };
        // SAFETY: ptr 有效，out_buffer 指向栈上合法结构体。
        if unsafe { ANativeWindow_lock(ptr, &raw mut buf, null_mut()) } != 0 {
            return;
        }
        if !buf.bits.is_null() && buf.width > 0 && buf.height > 0 && buf.stride > 0 {
            let rows = buf.height as usize;
            let cols = buf.width as usize;
            let stride = buf.stride as usize;
            let pixel: u32 = u32::from_le_bytes([0x0b, 0x0d, 0x10, 0xff]);
            let dst = buf.bits.cast::<u32>();
            for r in 0..rows {
                for c in 0..cols {
                    // SAFETY: 坐标位于已锁定的 ANativeWindowBuffer 范围内。
                    unsafe {
                        dst.add(r * stride + c).write(pixel);
                    }
                }
            }
        }
        // SAFETY: 与上方成功的 ANativeWindow_lock 配对调用。
        unsafe {
            let _ = ANativeWindow_unlockAndPost(ptr);
        }
    }
}

impl Drop for NativeSurface {
    fn drop(&mut self) {
        // SAFETY: self.window 持有一个从 ANativeWindow_fromSurface 获得的引用。
        unsafe {
            ANativeWindow_release(self.window.as_ptr());
        }
    }
}
