//! 当源程序只放入 HBITMAP，Windows 自动合成的 BI_BITFIELDS 有时会把三枚
//! 掩码当成像素。仅在本机提供原生位图时，直接读原图生成无掩码的 24 位 DIB。
use ironrdp::cliprdr::pdu::ClipboardFormatId as Id;
use windows::Win32::{
    Graphics::Gdi::{
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    },
    System::DataExchange::{CloseClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard},
};

struct Clipboard;

impl Clipboard {
    fn original() -> Option<Self> {
        // SAFETY: 只在原生后端已经释放剪贴板后短暂打开；不改变内容。
        unsafe {
            OpenClipboard(None).ok()?;
            let guard = Self;
            let mut fmt = EnumClipboardFormats(0);
            while fmt != 0 {
                let id = Id::new(fmt);
                if id == Id::CF_BITMAP {
                    return Some(guard);
                }
                if id == Id::CF_DIB || id == Id::CF_DIBV5 {
                    return None;
                }
                fmt = EnumClipboardFormats(fmt);
            }
            None
        }
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: 与当前线程上成功的 OpenClipboard 配对。
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub(super) fn original() -> bool {
    Clipboard::original().is_some()
}

fn buffer_size(width: i32, height: i32) -> Option<usize> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let stride = (width as usize).checked_mul(3)?.checked_add(3)? & !3;
    let size = stride.checked_mul(height as usize)?;
    (size <= 64 * 1024 * 1024).then_some(size)
}

pub(super) fn read_dib() -> Option<Vec<u8>> {
    let _guard = Clipboard::original()?;
    // SAFETY: HBITMAP 由系统剪贴板持有，整个调用在打开期间进行。读取尺寸后按
    // DWORD 对齐分配扫描行，临时 DC 在调用后立即释放。位图句柄绝不跨机器发送。
    unsafe {
        let raw = GetClipboardData(Id::CF_BITMAP.value()).ok()?;
        let mut source = BITMAP::default();
        let n = size_of::<BITMAP>() as i32;
        if GetObjectW(
            HGDIOBJ(raw.0),
            n,
            Some(std::ptr::addr_of_mut!(source).cast()),
        ) != n
        {
            return None;
        }
        let (w, h) = (source.bmWidth, source.bmHeight);
        let size = buffer_size(w, h)?;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 24,
                biSizeImage: size as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bytes = vec![0u8; 40 + size];
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let lines = GetDIBits(
            dc,
            HBITMAP(raw.0),
            0,
            h as u32,
            Some(bytes[40..].as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        if lines != h {
            return None;
        }
        bytes[..4].copy_from_slice(&40u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&w.to_le_bytes());
        bytes[8..12].copy_from_slice(&h.to_le_bytes());
        bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&24u16.to_le_bytes());
        bytes[20..24].copy_from_slice(&(size as u32).to_le_bytes());
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_and_bounded() {
        assert_eq!(buffer_size(1, 2), Some(8));
        assert_eq!(buffer_size(97, 64), Some(292 * 64));
        assert_eq!(buffer_size(-2, 1), None);
        assert_eq!(buffer_size(i32::MAX, i32::MAX), None);
    }
}
