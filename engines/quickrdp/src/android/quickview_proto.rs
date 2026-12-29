//! Pure-Rust QuickView wire protocol helpers (base64, Set-1 scancode->VK, QVC1 cursor, audio/wheel).

const B64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn encode_base64(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len().div_ceil(3) * 4);
    let mut chunks = raw.chunks_exact(3);
    for c in &mut chunks {
        let v = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        out.push(B64_TABLE[((v >> 18) & 63) as usize] as char);
        out.push(B64_TABLE[((v >> 12) & 63) as usize] as char);
        out.push(B64_TABLE[((v >> 6) & 63) as usize] as char);
        out.push(B64_TABLE[(v & 63) as usize] as char);
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let mut v = u32::from(rem[0]) << 16;
        out.push(B64_TABLE[((v >> 18) & 63) as usize] as char);
        if rem.len() == 2 {
            v |= u32::from(rem[1]) << 8;
            out.push(B64_TABLE[((v >> 12) & 63) as usize] as char);
            out.push(B64_TABLE[((v >> 6) & 63) as usize] as char);
        } else {
            out.push(B64_TABLE[((v >> 12) & 63) as usize] as char);
            out.push('=');
        }
        out.push('=');
    }
    out
}

/// Maps RDP Set-1 scancode (normal 0x01..0x58, extended 0xE0xx) to Windows Virtual Key (`VK_*`).
pub(crate) fn scancode_to_vk(scancode: u16) -> Option<u16> {
    let vk = match scancode {
        0x01 => 0x1B, // VK_ESCAPE
        0x02 => b'1' as u16,
        0x03 => b'2' as u16,
        0x04 => b'3' as u16,
        0x05 => b'4' as u16,
        0x06 => b'5' as u16,
        0x07 => b'6' as u16,
        0x08 => b'7' as u16,
        0x09 => b'8' as u16,
        0x0A => b'9' as u16,
        0x0B => b'0' as u16,
        0x0C => 0xBD, // VK_OEM_MINUS
        0x0D => 0xBB, // VK_OEM_PLUS
        0x0E => 0x08, // VK_BACK
        0x0F => 0x09, // VK_TAB
        0x10 => b'Q' as u16,
        0x11 => b'W' as u16,
        0x12 => b'E' as u16,
        0x13 => b'R' as u16,
        0x14 => b'T' as u16,
        0x15 => b'Y' as u16,
        0x16 => b'U' as u16,
        0x17 => b'I' as u16,
        0x18 => b'O' as u16,
        0x19 => b'P' as u16,
        0x1A => 0xDB, // VK_OEM_4 '['
        0x1B => 0xDD, // VK_OEM_6 ']'
        0x1C => 0x0D, // VK_RETURN
        0x1D => 0xA2, // VK_LCONTROL
        0x1E => b'A' as u16,
        0x1F => b'S' as u16,
        0x20 => b'D' as u16,
        0x21 => b'F' as u16,
        0x22 => b'G' as u16,
        0x23 => b'H' as u16,
        0x24 => b'J' as u16,
        0x25 => b'K' as u16,
        0x26 => b'L' as u16,
        0x27 => 0xBA, // VK_OEM_1 ';'
        0x28 => 0xDE, // VK_OEM_7 '''
        0x29 => 0xC0, // VK_OEM_3 '`'
        0x2A => 0xA0, // VK_LSHIFT
        0x2B => 0xDC, // VK_OEM_5 '\'
        0x2C => b'Z' as u16,
        0x2D => b'X' as u16,
        0x2E => b'C' as u16,
        0x2F => b'V' as u16,
        0x30 => b'B' as u16,
        0x31 => b'N' as u16,
        0x32 => b'M' as u16,
        0x33 => 0xBC, // VK_OEM_COMMA
        0x34 => 0xBE, // VK_OEM_PERIOD
        0x35 => 0xBF, // VK_OEM_2 '/'
        0x36 => 0xA1, // VK_RSHIFT
        0x37 => 0x6A, // VK_MULTIPLY
        0x38 => 0xA4, // VK_LMENU
        0x39 => 0x20, // VK_SPACE
        0x3A => 0x14, // VK_CAPITAL
        0x3B => 0x70, // VK_F1
        0x3C => 0x71, // VK_F2
        0x3D => 0x72, // VK_F3
        0x3E => 0x73, // VK_F4
        0x3F => 0x74, // VK_F5
        0x40 => 0x75, // VK_F6
        0x41 => 0x76, // VK_F7
        0x42 => 0x77, // VK_F8
        0x43 => 0x78, // VK_F9
        0x44 => 0x79, // VK_F10
        0x45 => 0x90, // VK_NUMLOCK
        0x46 => 0x91, // VK_SCROLL
        0x47 => 0x67, // VK_NUMPAD7
        0x48 => 0x68, // VK_NUMPAD8
        0x49 => 0x69, // VK_NUMPAD9
        0x4A => 0x6D, // VK_SUBTRACT
        0x4B => 0x64, // VK_NUMPAD4
        0x4C => 0x65, // VK_NUMPAD5
        0x4D => 0x66, // VK_NUMPAD6
        0x4E => 0x6B, // VK_ADD
        0x4F => 0x61, // VK_NUMPAD1
        0x50 => 0x62, // VK_NUMPAD2
        0x51 => 0x63, // VK_NUMPAD3
        0x52 => 0x60, // VK_NUMPAD0
        0x53 => 0x6E, // VK_DECIMAL
        0x57 => 0x7A, // VK_F11
        0x58 => 0x7B, // VK_F12
        0xE01C => 0x0D, // VK_RETURN (numpad)
        0xE01D => 0xA3, // VK_RCONTROL
        0xE035 => 0x6F, // VK_DIVIDE
        0xE037 => 0x2C, // VK_SNAPSHOT
        0xE038 => 0xA5, // VK_RMENU
        0xE047 => 0x24, // VK_HOME
        0xE048 => 0x26, // VK_UP
        0xE049 => 0x21, // VK_PRIOR
        0xE04B => 0x25, // VK_LEFT
        0xE04D => 0x27, // VK_RIGHT
        0xE04F => 0x23, // VK_END
        0xE050 => 0x28, // VK_DOWN
        0xE051 => 0x22, // VK_NEXT
        0xE052 => 0x2D, // VK_INSERT
        0xE053 => 0x2E, // VK_DELETE
        0xE05B => 0x5B, // VK_LWIN
        0xE05C => 0x5C, // VK_RWIN
        0xE05D => 0x5D, // VK_APPS
        _ => return None,
    };
    Some(vk)
}

/// Converts a QuickView `"QVC1"` cursor packet (2x premultiplied BGRA) into Android's
/// `[2, width_be16, height_be16, hot_x_be16, hot_y_be16, rgba...]` pointer format.
pub(crate) fn qvc1_to_pointer_rgba(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() < 8 || &payload[0..4] != b"QVC1" {
        return None;
    }
    let cw = usize::from(payload[4]);
    let ch = usize::from(payload[5]);
    if cw == 0 || ch == 0 || cw > 96 || ch > 96 {
        return None;
    }
    let hx = usize::from(payload[6]).min(cw - 1);
    let hy = usize::from(payload[7]).min(ch - 1);
    let w2 = cw * 2;
    let h2 = ch * 2;
    let expected = 8 + w2 * h2 * 4;
    if payload.len() < expected {
        return None;
    }
    let src = &payload[8..expected];
    let mut out = Vec::with_capacity(9 + cw * ch * 4);
    out.push(2);
    out.extend_from_slice(&(cw as u16).to_be_bytes());
    out.extend_from_slice(&(ch as u16).to_be_bytes());
    out.extend_from_slice(&(hx as u16).to_be_bytes());
    out.extend_from_slice(&(hy as u16).to_be_bytes());

    // Downsample 2x2 BGRA (premultiplied) -> 1x1 straight/unpremultiplied RGBA for Android Bitmap.
    for y in 0..ch {
        for x in 0..cw {
            let mut sb = 0u32;
            let mut sg = 0u32;
            let mut sr = 0u32;
            let mut sa = 0u32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let idx = ((y * 2 + dy) * w2 + (x * 2 + dx)) * 4;
                    sb += u32::from(src[idx]);
                    sg += u32::from(src[idx + 1]);
                    sr += u32::from(src[idx + 2]);
                    sa += u32::from(src[idx + 3]);
                }
            }
            let a = (sa / 4).min(255);
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let r = ((sr / 4) * 255 / a).min(255) as u8;
                let g = ((sg / 4) * 255 / a).min(255) as u8;
                let b = ((sb / 4) * 255 / a).min(255) as u8;
                out.extend_from_slice(&[r, g, b, a as u8]);
            }
        }
    }
    Some(out)
}

/// Converts macOS QuickView Float32 LE PCM frames to Int16 LE PCM for Android `AAudio`.
pub(crate) fn f32_stereo_to_i16_le(src: &[u8], dst: &mut Vec<u8>) {
    dst.clear();
    dst.reserve((src.len() / 4) * 2);
    for chunk in src.chunks_exact(4) {
        let sample = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let clamped = (sample * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        dst.extend_from_slice(&clamped.to_le_bytes());
    }
}

/// Converts RDP wheel rotation units (typically ±120 per notch) to QuickView wheel steps (±3 per notch).
pub(crate) fn wheel_units_to_qv_steps(units: i16) -> i32 {
    if units == 0 {
        return 0;
    }
    let scaled = (i32::from(units) * 3) / 120;
    if scaled == 0 {
        if units > 0 { 1 } else { -1 }
    } else {
        scaled.clamp(-32, 32)
    }
}

/// Checks whether an Annex-B H.264 access unit contains at least one IDR slice (NAL type 5).
pub(crate) fn is_h264_idr(data: &[u8]) -> bool {
    let mut i = 0usize;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            let start_len = if data[i + 2] == 1 {
                3
            } else if i + 4 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                4
            } else {
                0
            };
            if start_len > 0 {
                let nal_idx = i + start_len;
                if nal_idx < data.len() && (data[nal_idx] & 0x1F) == 5 {
                    return true;
                }
                i = nal_idx + 1;
                continue;
            }
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64("中文".as_bytes()), "5Lit5paH");
    }

    #[test]
    fn scancode_mapping_covers_letters_modifiers_and_extended_keys() {
        assert_eq!(scancode_to_vk(0x1E), Some(b'A' as u16));
        assert_eq!(scancode_to_vk(0x1D), Some(0xA2));
        assert_eq!(scancode_to_vk(0xE05B), Some(0x5B));
        assert_eq!(scancode_to_vk(0xE053), Some(0x2E));
        assert_eq!(scancode_to_vk(0x58), Some(0x7B));
        assert_eq!(scancode_to_vk(0xFFFF), None);
    }

    #[test]
    fn qvc1_cursor_downsamples_2x_bgra_to_rgba() {
        let mut pkt = vec![b'Q', b'V', b'C', b'1', 1, 1, 0, 0];
        // 2x2 pixels in premultiplied BGRA: (B=10, G=20, R=30, A=255)
        for _ in 0..4 {
            pkt.extend_from_slice(&[10, 20, 30, 255]);
        }
        let rgba = qvc1_to_pointer_rgba(&pkt).expect("valid qvc1");
        assert_eq!(rgba.len(), 9 + 4);
        assert_eq!(rgba[0], 2);
        assert_eq!(&rgba[1..5], &[0, 1, 0, 1]);
        assert_eq!(&rgba[9..13], &[30, 20, 10, 255]);
    }

    #[test]
    fn f32_pcm_converts_and_clamps_to_i16() {
        let mut src = Vec::new();
        src.extend_from_slice(&0.5f32.to_le_bytes());
        src.extend_from_slice(&(-1.5f32).to_le_bytes());
        let mut dst = Vec::new();
        f32_stereo_to_i16_le(&src, &mut dst);
        assert_eq!(dst.len(), 4);
        assert_eq!(i16::from_le_bytes([dst[0], dst[1]]), 16384);
        assert_eq!(i16::from_le_bytes([dst[2], dst[3]]), -32768);
    }

    #[test]
    fn wheel_scaling_preserves_nonzero_direction() {
        assert_eq!(wheel_units_to_qv_steps(120), 3);
        assert_eq!(wheel_units_to_qv_steps(-120), -3);
        assert_eq!(wheel_units_to_qv_steps(10), 1);
        assert_eq!(wheel_units_to_qv_steps(-10), -1);
        assert_eq!(wheel_units_to_qv_steps(0), 0);
    }

    #[test]
    fn detects_annex_b_idr_with_3_or_4_byte_start_codes() {
        let idr_4 = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 0x88];
        let idr_3 = [0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 0x88];
        let p_frame = [0, 0, 0, 1, 0x41, 0x9A, 0x22];
        assert!(is_h264_idr(&idr_4));
        assert!(is_h264_idr(&idr_3));
        assert!(!is_h264_idr(&p_frame));
        assert!(!is_h264_idr(&[]));
        assert!(!is_h264_idr(&[0, 0, 1]));
    }
}
