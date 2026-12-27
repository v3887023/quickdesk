//! 负责 WinINet 句柄生命周期、HTTPS 打开和小型文本响应。
use super::current_version;
use anyhow::{anyhow, bail, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use windows_sys::Win32::Networking::WinInet::{
    HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
    InternetSetOptionW, HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER,
    HTTP_QUERY_FLAG_NUMBER64, HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_NO_CACHE_WRITE,
    INTERNET_FLAG_PRAGMA_NOCACHE, INTERNET_FLAG_RELOAD, INTERNET_FLAG_SECURE,
    INTERNET_OPEN_TYPE_DIRECT, INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
    INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
};

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub(super) struct InternetHandle(pub(super) *mut core::ffi::c_void);
// Each InternetHandle is exclusively owned by a single thread at a time and
// transferred cleanly via mpsc channel from the winning racer thread.
unsafe impl Send for InternetHandle {}
impl Drop for InternetHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = InternetCloseHandle(self.0);
            }
        }
    }
}

pub(super) fn set_timeout_option(handle: *mut core::ffi::c_void, option: u32, ms: u32) {
    unsafe {
        let _ = InternetSetOptionW(
            handle,
            option,
            &ms as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

pub(super) fn open_https_url(
    url: &str,
    extra_headers: Option<&str>,
    use_system_proxy: bool,
    connect_timeout_ms: u32,
    receive_timeout_ms: u32,
) -> Result<(InternetHandle, InternetHandle, u64)> {
    if !url.starts_with("https://") {
        bail!("仅支持 HTTPS 链接");
    }
    let ua = to_wide(&format!("QuickDesk/{}", current_version()));
    let access_type = if use_system_proxy {
        INTERNET_OPEN_TYPE_PRECONFIG
    } else {
        INTERNET_OPEN_TYPE_DIRECT
    };
    let h_session = unsafe { InternetOpenW(ua.as_ptr(), access_type, null_mut(), null_mut(), 0) };
    if h_session.is_null() {
        bail!("初始化网络会话失败");
    }
    let session = InternetHandle(h_session);
    set_timeout_option(
        session.0,
        INTERNET_OPTION_CONNECT_TIMEOUT,
        connect_timeout_ms,
    );
    set_timeout_option(session.0, INTERNET_OPTION_SEND_TIMEOUT, 10000);
    set_timeout_option(
        session.0,
        INTERNET_OPTION_RECEIVE_TIMEOUT,
        receive_timeout_ms,
    );

    let w_url = to_wide(url);
    let w_headers = extra_headers.map(to_wide);
    let (headers_ptr, headers_len) = match &w_headers {
        Some(h) => (h.as_ptr(), (h.len().saturating_sub(1)) as u32),
        None => (std::ptr::null(), 0),
    };
    let flags = INTERNET_FLAG_RELOAD
        | INTERNET_FLAG_SECURE
        | INTERNET_FLAG_NO_CACHE_WRITE
        | INTERNET_FLAG_PRAGMA_NOCACHE;
    let h_req = unsafe {
        InternetOpenUrlW(
            session.0,
            w_url.as_ptr(),
            headers_ptr,
            headers_len,
            flags,
            0,
        )
    };
    if h_req.is_null() {
        bail!("请求远程地址失败");
    }
    let req = InternetHandle(h_req);

    let mut status_code: u32 = 0;
    let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
    let ok_status = unsafe {
        HttpQueryInfoW(
            req.0,
            HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
            &mut status_code as *mut u32 as *mut core::ffi::c_void,
            &mut status_len,
            null_mut(),
        )
    };
    if ok_status == 0 || !(200..300).contains(&status_code) {
        bail!("HTTP {}", status_code);
    }

    let mut content_len: u64 = 0;
    let mut len_size: u32 = std::mem::size_of::<u64>() as u32;
    let ok_len = unsafe {
        HttpQueryInfoW(
            req.0,
            HTTP_QUERY_CONTENT_LENGTH | HTTP_QUERY_FLAG_NUMBER64,
            &mut content_len as *mut u64 as *mut core::ffi::c_void,
            &mut len_size,
            null_mut(),
        )
    };
    let total = if ok_len != 0 { content_len } else { 0 };
    Ok((session, req, total))
}

pub(super) fn http_get_text(
    url: &str,
    headers: Option<&str>,
    use_system_proxy: bool,
) -> Result<String> {
    let (_session, req, _) = open_https_url(url, headers, use_system_proxy, 6000, 12000)?;
    let mut buf = Vec::with_capacity(16 * 1024);
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let mut read: u32 = 0;
        let ok = unsafe {
            InternetReadFile(
                req.0,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                chunk.len() as u32,
                &mut read,
            )
        };
        if ok == 0 {
            bail!("读取响应数据失败");
        }
        if read == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..read as usize]);
        if buf.len() > 4 * 1024 * 1024 {
            bail!("响应体过大");
        }
    }
    String::from_utf8(buf).map_err(|e| anyhow!("响应编码无效: {}", e))
}
