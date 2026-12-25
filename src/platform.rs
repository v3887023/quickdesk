pub fn patch_default_rdp_bytes(existing: Option<&[u8]>, hide_bar: bool) -> Vec<u8> {
    let text = match existing {
        Some(bytes) if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE => {
            let units: Vec<u16> = bytes[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        None => String::new(),
    };

    let target_line = if hide_bar {
        "displayconnectionbar:i:0"
    } else {
        "displayconnectionbar:i:1"
    };

    let mut replaced = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("displayconnectionbar:i:") {
                replaced = true;
                target_line.to_string()
            } else {
                line.trim_end_matches('\r').to_string()
            }
        })
        .collect();

    if !replaced {
        lines.push(target_line.to_string());
    }

    let joined = format!("{}\r\n", lines.join("\r\n"));
    let mut out = Vec::with_capacity(2 + joined.len() * 2);
    out.push(0xFF);
    out.push(0xFE);
    for u in joined.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[cfg(windows)]
mod win_impl {
    use anyhow::{anyhow, Context, Result};
    use std::ffi::OsStr;
    use std::fs::OpenOptions;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::ptr::null_mut;
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWCP_ROUND, DWMWA_WINDOW_CORNER_PREFERENCE,
    };
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_VALUE_NAME: &str = "QuickDesk";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn resolve_documents_dir() -> PathBuf {
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders");
        let val_name = to_wide("Personal");
        unsafe {
            let mut hkey: HKEY = null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
                let mut buf = [0u16; 512];
                let mut byte_len = (buf.len() * 2) as u32;
                let rc = RegQueryValueExW(
                    hkey,
                    val_name.as_ptr(),
                    null_mut(),
                    null_mut(),
                    buf.as_mut_ptr() as *mut u8,
                    &mut byte_len,
                );
                let _ = RegCloseKey(hkey);
                if rc == 0 && byte_len >= 2 {
                    let units = (byte_len as usize) / 2;
                    let raw = String::from_utf16_lossy(&buf[..units])
                        .trim_end_matches('\0')
                        .to_string();
                    if !raw.is_empty() {
                        let expanded = if let Ok(up) = std::env::var("USERPROFILE") {
                            raw.replace("%USERPROFILE%", &up)
                        } else {
                            raw
                        };
                        return PathBuf::from(expanded);
                    }
                }
            }
        }
        std::env::var("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Documents"))
            .unwrap_or_else(|_| PathBuf::from("."))
    }

    pub fn apply_mstsc_connection_bar(hide_bar: bool) -> Result<()> {
        let dir = resolve_documents_dir();
        if !dir.exists() {
            std::fs::create_dir_all(&dir)?;
        }
        let path = dir.join("Default.rdp");
        if path.exists() {
            let mut f = OpenOptions::new().read(true).write(true).open(&path)?;
            let mut existing = Vec::new();
            f.read_to_end(&mut existing)?;
            let patched = super::patch_default_rdp_bytes(Some(&existing), hide_bar);
            f.seek(SeekFrom::Start(0))?;
            f.set_len(0)?;
            f.write_all(&patched)?;
            f.flush()?;
        } else {
            let patched = super::patch_default_rdp_bytes(None, hide_bar);
            std::fs::write(&path, patched)?;
        }
        Ok(())
    }

    pub fn is_user_autostart_enabled() -> bool {
        let subkey = to_wide(RUN_SUBKEY);
        let val_name = to_wide(RUN_VALUE_NAME);
        unsafe {
            let mut hkey: HKEY = null_mut();
            let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey);
            if rc != 0 {
                return false;
            }
            let qrc = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            let _ = RegCloseKey(hkey);
            qrc == 0
        }
    }

    pub fn set_user_autostart(enabled: bool) -> Result<()> {
        let subkey = to_wide(RUN_SUBKEY);
        let val_name = to_wide(RUN_VALUE_NAME);
        unsafe {
            let mut hkey: HKEY = null_mut();
            let rc = RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey);
            if rc != 0 {
                return Err(anyhow!("打开启动项注册表失败 (code {})", rc));
            }
            let op_res = if enabled {
                let exe = std::env::current_exe().context("获取程序路径失败")?;
                let cmd = format!("\"{}\" --minimized", exe.display());
                let wide = to_wide(&cmd);
                let byte_len = (wide.len() * 2) as u32;
                let s_rc = RegSetValueExW(
                    hkey,
                    val_name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    byte_len,
                );
                if s_rc != 0 {
                    Err(anyhow!("写入开机自启失败 (code {})", s_rc))
                } else {
                    Ok(())
                }
            } else {
                let d_rc = RegDeleteValueW(hkey, val_name.as_ptr());
                if d_rc != 0 && d_rc != 2 {
                    Err(anyhow!("移除开机自启失败 (code {})", d_rc))
                } else {
                    Ok(())
                }
            };
            let _ = RegCloseKey(hkey);
            op_res
        }
    }

    pub fn read_clipboard_text() -> Result<String> {
        const CF_UNICODETEXT: u32 = 13;
        unsafe {
            if OpenClipboard(null_mut()) == 0 {
                return Err(anyhow!("无法打开剪贴板"));
            }
            let result = (|| {
                if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                    return Ok(String::new());
                }
                let handle = GetClipboardData(CF_UNICODETEXT);
                if handle.is_null() {
                    return Ok(String::new());
                }
                let ptr = GlobalLock(handle as _) as *const u16;
                if ptr.is_null() {
                    return Ok(String::new());
                }
                let mut len = 0usize;
                while len < 65536 && *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let text = String::from_utf16_lossy(slice);
                let _ = GlobalUnlock(handle as _);
                Ok(text)
            })();
            let _ = CloseClipboard();
            result
        }
    }

    pub fn apply_rounded_corners(hwnd: *mut core::ffi::c_void) {
        let pref = DWMWCP_ROUND;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd as _,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &pref as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
}

#[cfg(not(windows))]
mod win_impl {
    use anyhow::Result;

    pub fn apply_mstsc_connection_bar(_hide_bar: bool) -> Result<()> {
        Ok(())
    }

    pub fn is_user_autostart_enabled() -> bool {
        false
    }

    pub fn set_user_autostart(_enabled: bool) -> Result<()> {
        Ok(())
    }

    pub fn read_clipboard_text() -> Result<String> {
        Ok(String::new())
    }

    pub fn apply_rounded_corners(_hwnd: *mut core::ffi::c_void) {}
}

pub use win_impl::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_utf16le_bom(bytes: &[u8]) -> String {
        assert!(bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE);
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    }

    #[test]
    fn test_patch_default_rdp_bytes() {
        let seed = patch_default_rdp_bytes(None, false);
        assert!(decode_utf16le_bom(&seed).contains("displayconnectionbar:i:1"));

        let hidden = patch_default_rdp_bytes(Some(&seed), true);
        let hidden_str = decode_utf16le_bom(&hidden);
        assert!(hidden_str.contains("displayconnectionbar:i:0"));
        assert!(!hidden_str.contains("displayconnectionbar:i:1"));

        let shown = patch_default_rdp_bytes(Some(&hidden), false);
        assert!(decode_utf16le_bom(&shown).contains("displayconnectionbar:i:1"));
    }
}
