use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::PathBuf;

pub const GITHUB_REPO: &str = "v3887023/quickdesk";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/v3887023/quickdesk/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/v3887023/quickdesk/releases";

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub published_at: String,
    pub html_url: String,
    pub download_url: String,
    pub asset_name: String,
    pub asset_size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: u64,
    pub percent: u8,
    pub stage: String,
}

fn parse_semver_tuple(raw: &str) -> (u64, u64, u64) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let main_part = trimmed.split(['-', '+']).next().unwrap_or("");
    let mut nums = main_part
        .split('.')
        .map(|s| s.trim().parse::<u64>().unwrap_or(0));
    (
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
    )
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    parse_semver_tuple(latest) > parse_semver_tuple(current)
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Networking::WinInet::{
        HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
        HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER, HTTP_QUERY_FLAG_NUMBER64,
        HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_RELOAD, INTERNET_FLAG_SECURE,
        INTERNET_OPEN_TYPE_PRECONFIG,
    };

    const CREATE_NO_WINDOW: u32 = 0x08000000;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    struct InternetHandle(*mut core::ffi::c_void);
    impl Drop for InternetHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = InternetCloseHandle(self.0);
                }
            }
        }
    }

    fn open_https_url(url: &str, extra_headers: Option<&str>) -> Result<(InternetHandle, InternetHandle, u64)> {
        if !url.starts_with("https://") {
            bail!("仅支持 HTTPS 链接");
        }
        let ua = to_wide(&format!("QuickDesk/{}", CURRENT_VERSION));
        let h_session = unsafe {
            InternetOpenW(
                ua.as_ptr(),
                INTERNET_OPEN_TYPE_PRECONFIG,
                null_mut(),
                null_mut(),
                0,
            )
        };
        if h_session.is_null() {
            bail!("初始化网络会话失败");
        }
        let session = InternetHandle(h_session);

        let w_url = to_wide(url);
        let w_headers = extra_headers.map(to_wide);
        let (headers_ptr, headers_len) = match &w_headers {
            Some(h) => (h.as_ptr(), (h.len().saturating_sub(1)) as u32),
            None => (std::ptr::null(), 0),
        };
        let flags = INTERNET_FLAG_RELOAD | INTERNET_FLAG_SECURE;
        let h_req = unsafe { InternetOpenUrlW(session.0, w_url.as_ptr(), headers_ptr, headers_len, flags, 0) };
        if h_req.is_null() {
            bail!("请求远程地址失败，请检查网络连接");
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
            bail!("GitHub 返回 HTTP {}", status_code);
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

    fn http_get_text(url: &str, headers: Option<&str>) -> Result<String> {
        let (_session, req, _) = open_https_url(url, headers)?;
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

    pub fn check_latest_release() -> Result<UpdateInfo> {
        let body = http_get_text(
            RELEASES_API_URL,
            Some("Accept: application/vnd.github+json\r\n"),
        )?;
        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| anyhow!("解析更新信息失败: {}", e))?;

        let tag_name = json["tag_name"].as_str().unwrap_or("").trim().to_string();
        if tag_name.is_empty() {
            bail!("未找到有效 Release 版本号");
        }
        let latest_version = tag_name.trim_start_matches(['v', 'V']).to_string();
        let release_name = json["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&tag_name)
            .to_string();
        let release_notes = json["body"].as_str().unwrap_or("").trim().to_string();
        let published_at = json["published_at"].as_str().unwrap_or("").to_string();
        let html_url = json["html_url"]
            .as_str()
            .unwrap_or(RELEASES_PAGE_URL)
            .to_string();

        let assets = json["assets"].as_array();
        let picked = assets.and_then(|arr| {
            arr.iter()
                .find(|a| {
                    a["name"]
                        .as_str()
                        .map(|n| n.eq_ignore_ascii_case("quickdesk.exe"))
                        .unwrap_or(false)
                })
                .or_else(|| {
                    arr.iter().find(|a| {
                        a["name"]
                            .as_str()
                            .map(|n| n.to_ascii_lowercase().ends_with(".exe"))
                            .unwrap_or(false)
                    })
                })
        });

        let (download_url, asset_name, asset_size) = match picked {
            Some(a) => (
                a["browser_download_url"].as_str().unwrap_or("").to_string(),
                a["name"].as_str().unwrap_or("").to_string(),
                a["size"].as_u64().unwrap_or(0),
            ),
            None => (String::new(), String::new(), 0),
        };

        Ok(UpdateInfo {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: latest_version.clone(),
            has_update: is_newer_version(&latest_version, CURRENT_VERSION),
            release_name,
            release_notes,
            published_at,
            html_url,
            download_url,
            asset_name,
            asset_size,
        })
    }

    pub fn download_and_prepare_update(
        download_url: &str,
        expected_size: u64,
        on_progress: impl Fn(UpdateProgress),
    ) -> Result<PathBuf> {
        let current_exe = std::env::current_exe()?;
        let exe_dir = current_exe
            .parent()
            .ok_or_else(|| anyhow!("无法定位程序目录"))?;
        let new_path = exe_dir.join("quickdesk.exe.new");
        let _ = std::fs::remove_file(&new_path);

        on_progress(UpdateProgress {
            downloaded: 0,
            total: expected_size,
            percent: 0,
            stage: "正在连接下载服务器...".to_string(),
        });

        let (_session, req, header_total) = open_https_url(download_url, None)?;
        let total = if header_total > 0 { header_total } else { expected_size };

        let mut file = std::fs::File::create(&new_path)?;
        let mut chunk = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 255;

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
                let _ = std::fs::remove_file(&new_path);
                bail!("下载更新包中断");
            }
            if read == 0 {
                break;
            }
            file.write_all(&chunk[..read as usize])?;
            downloaded += read as u64;

            let pct = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(100) as u8
            } else {
                0
            };
            if pct != last_pct {
                last_pct = pct;
                on_progress(UpdateProgress {
                    downloaded,
                    total,
                    percent: pct,
                    stage: "正在下载新版本...".to_string(),
                });
            }
        }
        file.flush()?;
        drop(file);

        let meta_len = std::fs::metadata(&new_path)?.len();
        if meta_len < 100 * 1024 {
            let _ = std::fs::remove_file(&new_path);
            bail!("下载的文件异常过小，已取消更新");
        }
        let mut magic = [0u8; 2];
        {
            use std::io::Read;
            let mut f = std::fs::File::open(&new_path)?;
            f.read_exact(&mut magic)?;
        }
        if &magic != b"MZ" {
            let _ = std::fs::remove_file(&new_path);
            bail!("下载的文件不是有效的 Windows 可执行程序");
        }

        on_progress(UpdateProgress {
            downloaded: meta_len,
            total: meta_len,
            percent: 100,
            stage: "正在准备替换并重启...".to_string(),
        });

        let pid = std::process::id();
        let script_path = std::env::temp_dir().join("quickdesk_apply_update.ps1");
        let new_esc = new_path.to_string_lossy().replace('\'', "''");
        let cur_esc = current_exe.to_string_lossy().replace('\'', "''");
        let self_esc = script_path.to_string_lossy().replace('\'', "''");

        let script = format!(
            r#"
$ErrorActionPreference = 'SilentlyContinue'
Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
for ($i = 0; $i -lt 15; $i++) {{
    try {{
        Move-Item -LiteralPath '{new_esc}' -Destination '{cur_esc}' -Force -ErrorAction Stop
        break
    }} catch {{
        Start-Sleep -Milliseconds 300
    }}
}}
if (Test-Path -LiteralPath '{cur_esc}') {{
    Start-Process -FilePath '{cur_esc}'
}}
Remove-Item -LiteralPath '{self_esc}' -Force -ErrorAction SilentlyContinue
"#
        );
        std::fs::write(&script_path, script)?;

        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;

        Ok(new_path)
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::*;

    pub fn check_latest_release() -> Result<UpdateInfo> {
        bail!("当前平台暂不支持自动检查更新")
    }

    pub fn download_and_prepare_update(
        _download_url: &str,
        _expected_size: u64,
        _on_progress: impl Fn(UpdateProgress),
    ) -> Result<PathBuf> {
        bail!("当前平台暂不支持自动更新")
    }
}

pub use win_impl::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_newer_version() {
        assert!(is_newer_version("0.2.1", "0.2.0"));
        assert!(is_newer_version("v0.3.0", "0.2.9"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.1.9", "0.2.0"));
        assert!(!is_newer_version("0.2.0-beta.1", "0.2.0"));
        assert!(is_newer_version("v0.2.1-rc1", "0.2.0"));
    }
}
