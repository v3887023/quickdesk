use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/v3887023/quickdesk/releases/latest";
pub const RELEASES_LATEST_URL: &str =
    "https://github.com/v3887023/quickdesk/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/v3887023/quickdesk/releases";

pub const BUILTIN_MIRRORS: &[(&str, &str)] = &[
    ("ghproxy.net", "https://ghproxy.net/"),
    ("gh-proxy.com", "https://gh-proxy.com/"),
    ("hk.gh-proxy.com", "https://hk.gh-proxy.com/"),
];

pub fn current_version() -> &'static str {
    option_env!("QUICKDESK_VERSION_OVERRIDE").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub fn apply_mirror_prefix(prefix: &str, url: &str) -> String {
    let trimmed = prefix.trim();
    if trimmed.is_empty() {
        return url.to_string();
    }
    let normalized = if trimmed.ends_with('/') {
        trimmed.to_string()
    } else {
        format!("{}/", trimmed)
    };
    format!("{}{}", normalized, url)
}

pub fn validate_pe_bytes(data: &[u8]) -> Result<()> {
    if data.len() < 100 * 1024 {
        bail!("安装包文件异常过小");
    }
    if &data[0..2] != b"MZ" {
        bail!("非有效的 Windows 可执行文件");
    }
    let e_lfanew = u32::from_le_bytes([data[0x3C], data[0x3D], data[0x3E], data[0x3F]]) as usize;
    if e_lfanew.saturating_add(24) > data.len() || &data[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        bail!("PE 文件头损坏");
    }
    let num_sections = u16::from_le_bytes([data[e_lfanew + 6], data[e_lfanew + 7]]) as usize;
    let opt_hdr_size = u16::from_le_bytes([data[e_lfanew + 20], data[e_lfanew + 21]]) as usize;
    if num_sections == 0 {
        bail!("PE 节表为空");
    }
    let sec_table_start = e_lfanew + 24 + opt_hdr_size;
    let sec_table_end = sec_table_start.saturating_add(num_sections.saturating_mul(40));
    if sec_table_end > data.len() {
        bail!("PE 节表不完整");
    }
    let mut max_raw_end: u64 = 0;
    for i in 0..num_sections {
        let off = sec_table_start + i * 40;
        let raw_size =
            u32::from_le_bytes([data[off + 16], data[off + 17], data[off + 18], data[off + 19]])
                as u64;
        let raw_ptr =
            u32::from_le_bytes([data[off + 20], data[off + 21], data[off + 22], data[off + 23]])
                as u64;
        if raw_size > 0 && raw_ptr > 0 {
            max_raw_end = max_raw_end.max(raw_ptr.saturating_add(raw_size));
        }
    }
    if (data.len() as u64) < max_raw_end {
        bail!(
            "安装包文件被截断（期望至少 {} 字节，实际 {} 字节）",
            max_raw_end,
            data.len()
        );
    }
    Ok(())
}

pub fn validate_pe_file(path: &Path) -> Result<()> {
    let data = std::fs::read(path)?;
    validate_pe_bytes(&data)
}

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
    pub asset_sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: u64,
    pub percent: u8,
    pub speed_bps: u64,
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
    use sha2::{Digest, Sha256};
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Networking::WinInet::{
        HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
        InternetSetOptionW, HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER,
        HTTP_QUERY_FLAG_NUMBER64, HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_RELOAD,
        INTERNET_FLAG_SECURE, INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
        INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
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

    fn set_timeout_option(handle: *mut core::ffi::c_void, option: u32, ms: u32) {
        unsafe {
            let _ = InternetSetOptionW(
                handle,
                option,
                &ms as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    fn open_https_url(
        url: &str,
        extra_headers: Option<&str>,
        receive_timeout_ms: u32,
    ) -> Result<(InternetHandle, InternetHandle, u64)> {
        if !url.starts_with("https://") {
            bail!("仅支持 HTTPS 链接");
        }
        let ua = to_wide(&format!("QuickDesk/{}", current_version()));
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
        set_timeout_option(session.0, INTERNET_OPTION_CONNECT_TIMEOUT, 6000);
        set_timeout_option(session.0, INTERNET_OPTION_SEND_TIMEOUT, 10000);
        set_timeout_option(session.0, INTERNET_OPTION_RECEIVE_TIMEOUT, receive_timeout_ms);

        let w_url = to_wide(url);
        let w_headers = extra_headers.map(to_wide);
        let (headers_ptr, headers_len) = match &w_headers {
            Some(h) => (h.as_ptr(), (h.len().saturating_sub(1)) as u32),
            None => (std::ptr::null(), 0),
        };
        let flags = INTERNET_FLAG_RELOAD | INTERNET_FLAG_SECURE;
        let h_req = unsafe {
            InternetOpenUrlW(session.0, w_url.as_ptr(), headers_ptr, headers_len, flags, 0)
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

    fn http_get_text(url: &str, headers: Option<&str>) -> Result<String> {
        let (_session, req, _) = open_https_url(url, headers, 12000)?;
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

    fn parse_github_rest_api(body: &str) -> Result<UpdateInfo> {
        let json: serde_json::Value =
            serde_json::from_str(body).map_err(|e| anyhow!("解析更新信息失败: {}", e))?;

        let tag_name = json["tag_name"].as_str().unwrap_or("").trim().to_string();
        if tag_name.is_empty() {
            bail!("未找到有效 Release 版本号");
        }
        let cur = current_version();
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

        let (download_url, asset_name, asset_size, asset_sha256) = match picked {
            Some(a) => {
                let raw_digest = a["digest"].as_str().unwrap_or("").trim();
                let sha = raw_digest
                    .strip_prefix("sha256:")
                    .unwrap_or(raw_digest)
                    .to_ascii_lowercase();
                (
                    a["browser_download_url"].as_str().unwrap_or("").to_string(),
                    a["name"].as_str().unwrap_or("").to_string(),
                    a["size"].as_u64().unwrap_or(0),
                    sha,
                )
            }
            None => (String::new(), String::new(), 0, String::new()),
        };

        Ok(UpdateInfo {
            current_version: cur.to_string(),
            latest_version: latest_version.clone(),
            has_update: is_newer_version(&latest_version, cur),
            release_name,
            release_notes,
            published_at,
            html_url,
            download_url,
            asset_name,
            asset_size,
            asset_sha256,
        })
    }

    fn parse_github_web_latest(body: &str) -> Result<UpdateInfo> {
        let json: serde_json::Value =
            serde_json::from_str(body).map_err(|e| anyhow!("解析镜像更新信息失败: {}", e))?;
        let tag_name = json["tag_name"].as_str().unwrap_or("").trim().to_string();
        if tag_name.is_empty() {
            bail!("镜像响应中未找到 tag_name");
        }
        let cur = current_version();
        let latest_version = tag_name.trim_start_matches(['v', 'V']).to_string();
        let html_url = format!("{}/tag/{}", RELEASES_PAGE_URL, tag_name);
        let download_url = format!(
            "https://github.com/v3887023/quickdesk/releases/download/{}/quickdesk.exe",
            tag_name
        );

        Ok(UpdateInfo {
            current_version: cur.to_string(),
            latest_version: latest_version.clone(),
            has_update: is_newer_version(&latest_version, cur),
            release_name: format!("QuickDesk {}", tag_name),
            release_notes: String::new(),
            published_at: String::new(),
            html_url,
            download_url,
            asset_name: "quickdesk.exe".to_string(),
            asset_size: 0,
            asset_sha256: String::new(),
        })
    }

    pub fn check_latest_release(mirror_mode: &str, custom_mirror: &str) -> Result<UpdateInfo> {
        enum SourceKind {
            RestApi,
            WebJson,
        }
        let mut candidates: Vec<(String, String, SourceKind)> = Vec::new();
        let custom_trimmed = custom_mirror.trim();

        match mirror_mode {
            "direct" => {
                candidates.push((
                    "GitHub API".to_string(),
                    RELEASES_API_URL.to_string(),
                    SourceKind::RestApi,
                ));
                candidates.push((
                    "GitHub Releases".to_string(),
                    RELEASES_LATEST_URL.to_string(),
                    SourceKind::WebJson,
                ));
            }
            "custom" if custom_trimmed.starts_with("https://") => {
                candidates.push((
                    "自定义镜像".to_string(),
                    apply_mirror_prefix(custom_trimmed, RELEASES_LATEST_URL),
                    SourceKind::WebJson,
                ));
                candidates.push((
                    "GitHub API".to_string(),
                    RELEASES_API_URL.to_string(),
                    SourceKind::RestApi,
                ));
            }
            _ => {
                candidates.push((
                    "GitHub API".to_string(),
                    RELEASES_API_URL.to_string(),
                    SourceKind::RestApi,
                ));
                for (name, prefix) in BUILTIN_MIRRORS {
                    candidates.push((
                        format!("镜像 {}", name),
                        apply_mirror_prefix(prefix, RELEASES_LATEST_URL),
                        SourceKind::WebJson,
                    ));
                }
            }
        }

        let mut last_err = anyhow!("无法获取更新信息");
        for (label, url, kind) in candidates {
            let res = match kind {
                SourceKind::RestApi => {
                    http_get_text(&url, Some("Accept: application/vnd.github+json\r\n"))
                        .and_then(|b| parse_github_rest_api(&b))
                }
                SourceKind::WebJson => http_get_text(&url, Some("Accept: application/json\r\n"))
                    .and_then(|b| parse_github_web_latest(&b)),
            };
            match res {
                Ok(info) => return Ok(info),
                Err(e) => {
                    last_err = anyhow!("{} 失败: {}", label, e);
                }
            }
        }
        Err(last_err)
    }

    fn download_single_candidate(
        url: &str,
        label: &str,
        expected_size: u64,
        expected_sha256: &str,
        enforce_min_speed: bool,
        new_path: &Path,
        on_progress: &impl Fn(UpdateProgress),
    ) -> Result<u64> {
        use std::time::{Duration, Instant};

        let _ = std::fs::remove_file(new_path);
        on_progress(UpdateProgress {
            downloaded: 0,
            total: expected_size,
            percent: 0,
            speed_bps: 0,
            stage: format!("正在通过 {} 连接...", label),
        });

        let (_session, req, header_total) = open_https_url(url, None, 30000)?;
        let total = if header_total > 0 {
            header_total
        } else {
            expected_size
        };

        let mut file = std::fs::File::create(new_path)?;
        let mut hasher = Sha256::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 255;
        let start = Instant::now();
        let mut last_emit = Instant::now();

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
                drop(file);
                let _ = std::fs::remove_file(new_path);
                bail!("下载中断");
            }
            if read == 0 {
                break;
            }
            let slice = &chunk[..read as usize];
            file.write_all(slice)?;
            hasher.update(slice);
            downloaded += read as u64;

            let elapsed = start.elapsed();
            let speed_bps = (downloaded as f64 / elapsed.as_secs_f64().max(0.05)) as u64;
            if enforce_min_speed
                && elapsed >= Duration::from_secs(3)
                && speed_bps < 120 * 1024
            {
                drop(file);
                let _ = std::fs::remove_file(new_path);
                bail!("当前线路速度过慢，切换备用线路");
            }

            let pct = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(100) as u8
            } else {
                0
            };
            if pct != last_pct || last_emit.elapsed() >= Duration::from_millis(300) {
                last_pct = pct;
                last_emit = Instant::now();
                on_progress(UpdateProgress {
                    downloaded,
                    total,
                    percent: pct,
                    speed_bps,
                    stage: format!("正在通过 {} 下载...", label),
                });
            }
        }
        file.flush()?;
        drop(file);

        let meta_len = std::fs::metadata(new_path)?.len();
        if header_total > 0 && meta_len != header_total {
            let _ = std::fs::remove_file(new_path);
            bail!(
                "下载不完整（期望 {} 字节，实际 {} 字节）",
                header_total,
                meta_len
            );
        }
        if expected_size > 0 && meta_len != expected_size {
            let _ = std::fs::remove_file(new_path);
            bail!(
                "文件大小与发布清单不一致（期望 {} 字节，实际 {} 字节）",
                expected_size,
                meta_len
            );
        }
        let expected_hex = expected_sha256.trim().to_ascii_lowercase();
        if !expected_hex.is_empty() {
            let actual_hex: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect();
            if actual_hex != expected_hex {
                let _ = std::fs::remove_file(new_path);
                bail!("SHA-256 校验失败");
            }
        }
        if let Err(e) = validate_pe_file(new_path) {
            let _ = std::fs::remove_file(new_path);
            return Err(e);
        }
        Ok(meta_len)
    }

    pub fn download_and_prepare_update(
        download_url: &str,
        expected_size: u64,
        expected_sha256: &str,
        mirror_mode: &str,
        custom_mirror: &str,
        on_progress: impl Fn(UpdateProgress),
    ) -> Result<PathBuf> {
        let current_exe = std::env::current_exe()?;
        let exe_dir = current_exe
            .parent()
            .ok_or_else(|| anyhow!("无法定位程序目录"))?;
        let new_path = exe_dir.join("quickdesk.exe.new");

        let mut candidates: Vec<(String, String)> = Vec::new();
        let custom_trimmed = custom_mirror.trim();
        match mirror_mode {
            "direct" => {
                candidates.push(("GitHub 直连".to_string(), download_url.to_string()));
            }
            "custom" if custom_trimmed.starts_with("https://") => {
                candidates.push((
                    "自定义镜像".to_string(),
                    apply_mirror_prefix(custom_trimmed, download_url),
                ));
                candidates.push(("GitHub 直连".to_string(), download_url.to_string()));
            }
            _ => {
                candidates.push(("GitHub 直连".to_string(), download_url.to_string()));
                for (name, prefix) in BUILTIN_MIRRORS {
                    candidates.push((
                        format!("镜像 {}", name),
                        apply_mirror_prefix(prefix, download_url),
                    ));
                }
            }
        }

        let mut downloaded_len = None;
        let mut last_err = anyhow!("下载更新包失败");
        for (idx, (label, url)) in candidates.iter().enumerate() {
            let enforce_min_speed = idx + 1 < candidates.len();
            match download_single_candidate(
                url,
                label,
                expected_size,
                expected_sha256,
                enforce_min_speed,
                &new_path,
                &on_progress,
            ) {
                Ok(len) => {
                    downloaded_len = Some(len);
                    break;
                }
                Err(e) => {
                    last_err = anyhow!("{} 失败: {}", label, e);
                }
            }
        }

        let meta_len = match downloaded_len {
            Some(l) => l,
            None => return Err(last_err),
        };

        on_progress(UpdateProgress {
            downloaded: meta_len,
            total: meta_len,
            percent: 100,
            speed_bps: 0,
            stage: "校验通过，正在准备替换并重启...".to_string(),
        });

        let pid = std::process::id();
        let script_path = std::env::temp_dir().join("quickdesk_apply_update.ps1");
        let bak_path = exe_dir.join("quickdesk.exe.bak");
        let new_esc = new_path.to_string_lossy().replace('\'', "''");
        let cur_esc = current_exe.to_string_lossy().replace('\'', "''");
        let bak_esc = bak_path.to_string_lossy().replace('\'', "''");
        let self_esc = script_path.to_string_lossy().replace('\'', "''");

        let script = format!(
            r#"
$ErrorActionPreference = 'SilentlyContinue'
Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
if (Test-Path -LiteralPath '{cur_esc}') {{
    Copy-Item -LiteralPath '{cur_esc}' -Destination '{bak_esc}' -Force -ErrorAction SilentlyContinue
}}
$moved = $false
for ($i = 0; $i -lt 15; $i++) {{
    try {{
        Move-Item -LiteralPath '{new_esc}' -Destination '{cur_esc}' -Force -ErrorAction Stop
        $moved = $true
        break
    }} catch {{
        Start-Sleep -Milliseconds 300
    }}
}}
if ($moved -and (Test-Path -LiteralPath '{cur_esc}')) {{
    try {{
        Start-Process -FilePath '{cur_esc}' -ErrorAction Stop
        Remove-Item -LiteralPath '{bak_esc}' -Force -ErrorAction SilentlyContinue
    }} catch {{
        if (Test-Path -LiteralPath '{bak_esc}') {{
            Move-Item -LiteralPath '{bak_esc}' -Destination '{cur_esc}' -Force -ErrorAction SilentlyContinue
            Start-Process -FilePath '{cur_esc}' -ErrorAction SilentlyContinue
        }}
    }}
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

    pub fn check_latest_release(_mirror_mode: &str, _custom_mirror: &str) -> Result<UpdateInfo> {
        bail!("当前平台暂不支持自动检查更新")
    }

    pub fn download_and_prepare_update(
        _download_url: &str,
        _expected_size: u64,
        _expected_sha256: &str,
        _mirror_mode: &str,
        _custom_mirror: &str,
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

    #[test]
    fn test_apply_mirror_prefix() {
        assert_eq!(
            apply_mirror_prefix("https://ghproxy.net", "https://github.com/a/b"),
            "https://ghproxy.net/https://github.com/a/b"
        );
        assert_eq!(
            apply_mirror_prefix("https://ghproxy.net/", "https://github.com/a/b"),
            "https://ghproxy.net/https://github.com/a/b"
        );
        assert_eq!(
            apply_mirror_prefix("  ", "https://github.com/a/b"),
            "https://github.com/a/b"
        );
    }

    #[test]
    fn test_validate_pe_bytes_rejects_truncated_and_non_pe() {
        let html = vec![b'<'; 120 * 1024];
        assert!(validate_pe_bytes(&html).is_err());

        let total_len = 120 * 1024;
        let mut pe = vec![0u8; total_len];
        pe[0..2].copy_from_slice(b"MZ");
        let e_lfanew = 0x80usize;
        pe[0x3C..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
        pe[e_lfanew..e_lfanew + 4].copy_from_slice(b"PE\0\0");
        pe[e_lfanew + 6..e_lfanew + 8].copy_from_slice(&1u16.to_le_bytes());
        pe[e_lfanew + 20..e_lfanew + 22].copy_from_slice(&240u16.to_le_bytes());

        let sec = e_lfanew + 24 + 240;
        let raw_ptr = 0x400u32;
        let raw_size = (total_len as u32) - raw_ptr;
        pe[sec + 16..sec + 20].copy_from_slice(&raw_size.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&raw_ptr.to_le_bytes());

        assert!(validate_pe_bytes(&pe).is_ok());

        let truncated = &pe[..total_len - 1024];
        assert!(validate_pe_bytes(truncated).is_err());
    }
}
