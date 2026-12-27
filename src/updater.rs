use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/v3887023/quickdesk/releases/latest";
pub const RELEASES_LATEST_URL: &str =
    "https://github.com/v3887023/quickdesk/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/v3887023/quickdesk/releases";

pub const BUILTIN_MIRRORS: &[(&str, &str)] = &[
    ("hk.gh-proxy.org", "https://hk.gh-proxy.org/"),
    ("gh-proxy.org", "https://gh-proxy.org/"),
    ("cdn.gh-proxy.org", "https://cdn.gh-proxy.org/"),
    ("hk.gh-proxy.com", "https://hk.gh-proxy.com/"),
    ("edgeone.gh-proxy.com", "https://edgeone.gh-proxy.com/"),
    ("ghproxy.net", "https://ghproxy.net/"),
    ("gh-proxy.com", "https://gh-proxy.com/"),
];

pub const CHECK_LATEST_MIRRORS: &[(&str, &str)] = &[
    ("ghproxy.net", "https://ghproxy.net/"),
    ("gh-proxy.com", "https://gh-proxy.com/"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadCandidate {
    pub label: String,
    pub url: String,
    pub use_system_proxy: bool,
}

pub fn build_download_candidates(
    download_url: &str,
    mirror_mode: &str,
    custom_mirror: &str,
) -> Vec<DownloadCandidate> {
    let custom_trimmed = custom_mirror.trim();
    match mirror_mode {
        "direct" => vec![DownloadCandidate {
            label: "GitHub 直连".to_string(),
            url: download_url.to_string(),
            use_system_proxy: true,
        }],
        "custom" if custom_trimmed.starts_with("https://") => vec![
            DownloadCandidate {
                label: "自定义镜像".to_string(),
                url: apply_mirror_prefix(custom_trimmed, download_url),
                use_system_proxy: true,
            },
            DownloadCandidate {
                label: "GitHub 直连".to_string(),
                url: download_url.to_string(),
                use_system_proxy: true,
            },
        ],
        _ => {
            // Wave 1 (first 5 racers): hk.gh-proxy.org, gh-proxy.org, GitHub direct, cdn.gh-proxy.org, hk.gh-proxy.com
            // Wave 2 (backup): edgeone.gh-proxy.com, ghproxy.net, gh-proxy.com
            let mut candidates = Vec::with_capacity(BUILTIN_MIRRORS.len() + 1);
            for &(name, prefix) in BUILTIN_MIRRORS.iter().take(2) {
                candidates.push(DownloadCandidate {
                    label: format!("镜像 {}", name),
                    url: apply_mirror_prefix(prefix, download_url),
                    use_system_proxy: false,
                });
            }
            candidates.push(DownloadCandidate {
                label: "GitHub 直连".to_string(),
                url: download_url.to_string(),
                use_system_proxy: true,
            });
            for &(name, prefix) in BUILTIN_MIRRORS.iter().skip(2) {
                candidates.push(DownloadCandidate {
                    label: format!("镜像 {}", name),
                    url: apply_mirror_prefix(prefix, download_url),
                    use_system_proxy: false,
                });
            }
            candidates
        }
    }
}

pub fn is_valid_asset_prologue(bytes: &[u8], is_zip: bool) -> bool {
    if is_zip {
        bytes.len() >= 4 && &bytes[0..4] == b"PK\x03\x04"
    } else {
        bytes.len() >= 2 && &bytes[0..2] == b"MZ"
    }
}

pub fn compute_window_speed_bps(oldest_bytes: u64, newest_bytes: u64, elapsed_ms: u64) -> u64 {
    newest_bytes
        .saturating_sub(oldest_bytes)
        .saturating_mul(1000)
        / elapsed_ms.max(1)
}

pub fn current_version() -> &'static str {
    option_env!("QUICKDESK_VERSION_OVERRIDE").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub(crate) fn update_error_path() -> PathBuf {
    std::env::temp_dir().join("quickdesk_update_error.log")
}

fn consume_update_error_at(path: &Path) -> Option<String> {
    let message = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    let message = message.trim_start_matches('\u{feff}').trim();
    (!message.is_empty()).then(|| message.to_owned())
}

pub fn consume_last_update_error() -> Option<String> {
    consume_update_error_at(&update_error_path())
}

pub fn cleanup_update_backup(exe: &Path) {
    let _ = std::fs::remove_file(exe.with_file_name("quickdesk.exe.bak"));
}

// ProcessStartInfo.Arguments is one Windows command line, never PowerShell source.
// Double trailing backslashes and escape embedded quotes for CommandLineToArgvW.
#[cfg(windows)]
fn windows_argument_line(args: &[String]) -> String {
    let mut line = String::new();
    for arg in args {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push('"');
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            let count = if c == '"' { slashes * 2 + 1 } else { slashes };
            line.extend(std::iter::repeat_n('\\', count));
            slashes = 0;
            line.push(c);
        }
        line.extend(std::iter::repeat_n('\\', slashes * 2));
        line.push('"');
    }
    line
}

#[cfg(windows)]
pub(crate) fn build_apply_update_script() -> String {
    r#"
$ErrorActionPreference = 'Stop'
$cur = $env:QD_UPDATE_CUR
$new = $env:QD_UPDATE_NEW
$bak = $env:QD_UPDATE_BAK
$backedUp = $false
$stage = '等待程序退出'

function Start-QuickDesk {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $cur
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($cur)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.Arguments = $env:QD_UPDATE_ARGS
    [void][Diagnostics.Process]::Start($info)
}

function Write-UpdateFailure([string]$message) {
    try {
        [IO.File]::WriteAllText($env:QD_UPDATE_LOG, $message, [Text.UTF8Encoding]::new($false))
    } catch {}
}

function Get-UpdateDigest([string]$path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($path)
    try {
        return [Convert]::ToBase64String($sha.ComputeHash($stream))
    } finally {
        $stream.Dispose()
        $sha.Dispose()
    }
}

try {
    if ([int]$env:QD_UPDATE_PID -gt 0) {
        Wait-Process -Id $env:QD_UPDATE_PID -Timeout 15 -ErrorAction SilentlyContinue
    }
    $stage = '检查新文件'
    if (!(Test-Path -LiteralPath $new -PathType Leaf)) { throw "文件不存在: $new" }
    $expected = Get-UpdateDigest $new
    if ($env:QD_UPDATE_BOOTSTRAP -eq '1') {
        $stage = '关闭旧版 QuickDesk'
        $name = [IO.Path]::GetFileNameWithoutExtension($cur)
        $running = Get-Process -Name $name -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -ieq $cur }
        foreach ($process in $running) {
            if ($process.HasExited) { continue }
            [void]$process.CloseMainWindow()
            # Older tray-only instances ignore WM_CLOSE. Only fall back for this exact image.
            if (!$process.WaitForExit(3000) -and $process.Path -ieq $cur) {
                $process.Kill()
                if (!$process.WaitForExit(3000)) { throw "旧进程未退出 (PID $($process.Id))" }
            }
        }
    }
    $stage = '备份原程序'
    if (Test-Path -LiteralPath $cur -PathType Leaf) {
        Copy-Item -LiteralPath $cur -Destination $bak -Force
        $backedUp = $true
    }
    $stage = '替换程序'
    for ($i = 0; $i -lt 30; $i++) {
        try {
            Move-Item -LiteralPath $new -Destination $cur -Force
            break
        } catch {
            Start-Sleep -Milliseconds 300
            if ($i -eq 29) { throw }
        }
    }
    $stage = '校验替换结果'
    if ((Get-UpdateDigest $cur) -cne $expected) {
        throw "文件校验失败: $cur"
    }
    $stage = '启动新版本'
    Start-QuickDesk
    Remove-Item -LiteralPath $bak -Force -ErrorAction SilentlyContinue
} catch {
    $reason = "$stage 失败: $($_.Exception.Message)"
    if ($backedUp -or (!(Test-Path -LiteralPath $cur) -and (Test-Path -LiteralPath $bak))) {
        try {
            Move-Item -LiteralPath $bak -Destination $cur -Force
        } catch {
            $reason += " / 恢复备份失败: $($_.Exception.Message)"
        }
    }
    Write-UpdateFailure $reason
    try {
        Start-QuickDesk
    } catch {
        Write-UpdateFailure "$reason / 重启原程序失败: $($_.Exception.Message)"
    }
    exit 1
} finally {
    Remove-Item -LiteralPath $env:QD_UPDATE_SCRIPT -Force -ErrorAction SilentlyContinue
}
"#
    .to_owned()
}

#[cfg(windows)]
pub(crate) fn spawn_apply_update(
    current: &Path,
    new: &Path,
    bootstrap_args: Option<&[String]>,
) -> Result<()> {
    let script = std::env::temp_dir().join(if bootstrap_args.is_some() {
        format!("quickdesk_install_{}.ps1", uuid::Uuid::new_v4())
    } else {
        "quickdesk_apply_update.ps1".to_owned()
    });
    let restart_args: Vec<_> = std::env::args()
        .filter(|a| matches!(a.as_str(), "--portable" | "--no-redirect"))
        .collect();
    crate::install::write_utf8_bom_file(&script, &build_apply_update_script())?;
    let result = crate::install::hidden_powershell(&script)
        .env("QD_UPDATE_PID", std::process::id().to_string())
        .env("QD_UPDATE_NEW", new)
        .env("QD_UPDATE_CUR", current)
        .env("QD_UPDATE_BAK", current.with_file_name("quickdesk.exe.bak"))
        .env("QD_UPDATE_LOG", update_error_path())
        .env("QD_UPDATE_SCRIPT", &script)
        .env(
            "QD_UPDATE_BOOTSTRAP",
            if bootstrap_args.is_some() { "1" } else { "0" },
        )
        .env(
            "QD_UPDATE_ARGS",
            windows_argument_line(bootstrap_args.unwrap_or(&restart_args)),
        )
        .spawn();
    if let Err(err) = result {
        let _ = std::fs::remove_file(&script);
        return Err(err.into());
    }
    Ok(())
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
    use std::collections::{HashSet, VecDeque};
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Networking::WinInet::{
        HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
        InternetSetOptionW, HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER,
        HTTP_QUERY_FLAG_NUMBER64, HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_RELOAD,
        INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_PRAGMA_NOCACHE,
        INTERNET_FLAG_SECURE, INTERNET_OPEN_TYPE_DIRECT, INTERNET_OPEN_TYPE_PRECONFIG,
        INTERNET_OPTION_CONNECT_TIMEOUT, INTERNET_OPTION_RECEIVE_TIMEOUT,
        INTERNET_OPTION_SEND_TIMEOUT,
    };

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const RACE_WAVE_SIZE: usize = 5;
    const RACE_PROLOGUE_BYTES: usize = 128 * 1024;
    const RACE_TIMEOUT_SECS: u64 = 10;
    const RACE_CONNECT_TIMEOUT_MS: u32 = 4000;
    const RACE_RECEIVE_TIMEOUT_MS: u32 = 8000;
    const MIN_ACCEPTABLE_SPEED_BPS: u64 = 150 * 1024;
    const LOW_SPEED_GRACE_SECS: u64 = 4;
    const LOW_SPEED_WINDOW_MS: u64 = 4000;
    const LOW_SPEED_MIN_REMAINING_BYTES: u64 = 512 * 1024;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    struct InternetHandle(*mut core::ffi::c_void);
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
        let h_session = unsafe {
            InternetOpenW(
                ua.as_ptr(),
                access_type,
                null_mut(),
                null_mut(),
                0,
            )
        };
        if h_session.is_null() {
            bail!("初始化网络会话失败");
        }
        let session = InternetHandle(h_session);
        set_timeout_option(session.0, INTERNET_OPTION_CONNECT_TIMEOUT, connect_timeout_ms);
        set_timeout_option(session.0, INTERNET_OPTION_SEND_TIMEOUT, 10000);
        set_timeout_option(session.0, INTERNET_OPTION_RECEIVE_TIMEOUT, receive_timeout_ms);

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

    fn http_get_text(url: &str, headers: Option<&str>, use_system_proxy: bool) -> Result<String> {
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

    pub(crate) fn parse_github_rest_api(body: &str) -> Result<UpdateInfo> {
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
                        .map(|n| n.eq_ignore_ascii_case("quickdesk-windows-x64.zip"))
                        .unwrap_or(false)
                })
                .or_else(|| {
                    arr.iter().find(|a| {
                        a["name"]
                            .as_str()
                            .map(|n| {
                                let lower = n.to_ascii_lowercase();
                                lower.contains("quickdesk") && lower.ends_with(".zip")
                            })
                            .unwrap_or(false)
                    })
                })
                .or_else(|| {
                    arr.iter().find(|a| {
                        a["name"]
                            .as_str()
                            .map(|n| n.eq_ignore_ascii_case("quickdesk.exe"))
                            .unwrap_or(false)
                    })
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
        let mut candidates: Vec<(String, String, SourceKind, bool)> = Vec::new();
        let custom_trimmed = custom_mirror.trim();

        match mirror_mode {
            "direct" => {
                candidates.push((
                    "GitHub API".to_string(),
                    RELEASES_API_URL.to_string(),
                    SourceKind::RestApi,
                    true,
                ));
                candidates.push((
                    "GitHub Releases".to_string(),
                    RELEASES_LATEST_URL.to_string(),
                    SourceKind::WebJson,
                    true,
                ));
            }
            "custom" if custom_trimmed.starts_with("https://") => {
                candidates.push((
                    "自定义镜像".to_string(),
                    apply_mirror_prefix(custom_trimmed, RELEASES_LATEST_URL),
                    SourceKind::WebJson,
                    true,
                ));
                candidates.push((
                    "GitHub API".to_string(),
                    RELEASES_API_URL.to_string(),
                    SourceKind::RestApi,
                    true,
                ));
            }
            _ => {
                candidates.push((
                    "GitHub API".to_string(),
                    RELEASES_API_URL.to_string(),
                    SourceKind::RestApi,
                    true,
                ));
                for &(name, prefix) in CHECK_LATEST_MIRRORS {
                    candidates.push((
                        format!("镜像 {}", name),
                        apply_mirror_prefix(prefix, RELEASES_LATEST_URL),
                        SourceKind::WebJson,
                        false,
                    ));
                }
            }
        }

        let mut last_err = anyhow!("无法获取更新信息");
        for (label, url, kind, use_system_proxy) in candidates {
            let res = match kind {
                SourceKind::RestApi => http_get_text(
                    &url,
                    Some("Accept: application/vnd.github+json\r\n"),
                    use_system_proxy,
                )
                .and_then(|b| parse_github_rest_api(&b)),
                SourceKind::WebJson => {
                    http_get_text(&url, Some("Accept: application/json\r\n"), use_system_proxy)
                        .and_then(|b| parse_github_web_latest(&b))
                }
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

    struct RacedStream {
        idx: usize,
        label: String,
        session: InternetHandle,
        req: InternetHandle,
        header_total: u64,
        prologue: Vec<u8>,
        prologue_elapsed_ms: u64,
    }

    fn open_and_read_prologue(
        idx: usize,
        cand: &DownloadCandidate,
        expected_size: u64,
        is_zip: bool,
        race_won: Option<&AtomicBool>,
    ) -> Result<RacedStream> {
        let start = Instant::now();
        let (session, req, header_total) = open_https_url(
            &cand.url,
            None,
            cand.use_system_proxy,
            RACE_CONNECT_TIMEOUT_MS,
            RACE_RECEIVE_TIMEOUT_MS,
        )?;
        if expected_size > 0 && header_total > 0 && header_total != expected_size {
            bail!(
                "文件大小不匹配（期望 {} 字节，响应 {} 字节）",
                expected_size,
                header_total
            );
        }

        let min_magic_len = if is_zip { 4 } else { 2 };
        let mut prologue = Vec::with_capacity(RACE_PROLOGUE_BYTES);
        let mut chunk = [0u8; 16 * 1024];
        while prologue.len() < RACE_PROLOGUE_BYTES {
            if let Some(won) = race_won {
                if won.load(Ordering::Acquire) {
                    bail!("竞速已结束");
                }
            }
            let remaining = RACE_PROLOGUE_BYTES - prologue.len();
            let to_read = remaining.min(chunk.len()) as u32;
            let mut read: u32 = 0;
            let ok = unsafe {
                InternetReadFile(
                    req.0,
                    chunk.as_mut_ptr() as *mut core::ffi::c_void,
                    to_read,
                    &mut read,
                )
            };
            if ok == 0 {
                bail!("读取探测数据失败");
            }
            if read == 0 {
                break;
            }
            prologue.extend_from_slice(&chunk[..read as usize]);
            if prologue.len() >= min_magic_len && !is_valid_asset_prologue(&prologue, is_zip) {
                bail!(if is_zip {
                    "非有效 ZIP 更新包文件头"
                } else {
                    "非有效 Windows 可执行文件头"
                });
            }
        }
        if !is_valid_asset_prologue(&prologue, is_zip) {
            bail!("安装包头部数据不完整");
        }

        Ok(RacedStream {
            idx,
            label: cand.label.clone(),
            session,
            req,
            header_total,
            prologue,
            prologue_elapsed_ms: start.elapsed().as_millis().max(1) as u64,
        })
    }

    fn race_for_fastest_stream(
        wave: &[(usize, DownloadCandidate)],
        expected_size: u64,
        is_zip: bool,
    ) -> Result<RacedStream> {
        if wave.is_empty() {
            bail!("无可用下载通道");
        }
        if wave.len() == 1 {
            let (idx, ref cand) = wave[0];
            return open_and_read_prologue(idx, cand, expected_size, is_zip, None)
                .map_err(|e| anyhow!("{} 失败: {}", cand.label, e));
        }

        let race_won = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Result<RacedStream, (String, String)>>();

        for (idx, cand) in wave.iter().cloned() {
            let won = Arc::clone(&race_won);
            let tx_c = tx.clone();
            std::thread::spawn(move || {
                if won.load(Ordering::Acquire) {
                    return;
                }
                match open_and_read_prologue(idx, &cand, expected_size, is_zip, Some(&won)) {
                    Ok(stream) => {
                        if won
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        {
                            let _ = tx_c.send(Ok(stream));
                        }
                    }
                    Err(e) => {
                        if !won.load(Ordering::Acquire) {
                            let _ = tx_c.send(Err((cand.label, e.to_string())));
                        }
                    }
                }
            });
        }
        drop(tx);

        let deadline = Instant::now() + Duration::from_secs(RACE_TIMEOUT_SECS);
        let mut errors = Vec::new();
        while errors.len() < wave.len() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match rx.recv_timeout(deadline - now) {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err((label, msg))) => errors.push(format!("{}: {}", label, msg)),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        race_won.store(true, Ordering::SeqCst);
        if errors.is_empty() {
            bail!("所有候选通道连接超时");
        }
        bail!("候选通道均失败（{}）", errors.join("; "))
    }

    fn find_extracted_exe(dir: &Path, depth: u8) -> Option<PathBuf> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut fallback = None;
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.eq_ignore_ascii_case("quickdesk.exe") {
                        return Some(p);
                    }
                    if fallback.is_none() && name.to_ascii_lowercase().ends_with(".exe") {
                        fallback = Some(p);
                    }
                }
            } else if depth == 0 && p.is_dir() {
                subdirs.push(p);
            }
        }
        if fallback.is_some() {
            return fallback;
        }
        if depth == 0 {
            for sub in subdirs {
                if let Some(found) = find_extracted_exe(&sub, 1) {
                    return Some(found);
                }
            }
        }
        None
    }

    pub(crate) fn extract_exe_from_zip(zip_path: &Path, dest_exe_path: &Path) -> Result<()> {
        let extract_dir = dest_exe_path.with_extension("extract_tmp");
        let _ = std::fs::remove_dir_all(&extract_dir);
        std::fs::create_dir_all(&extract_dir)?;

        let run_extract = || -> Result<PathBuf> {
            let tar_ok = std::process::Command::new("tar.exe")
                .args([
                    "-xf",
                    &zip_path.to_string_lossy(),
                    "-C",
                    &extract_dir.to_string_lossy(),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if tar_ok {
                if let Some(found) = find_extracted_exe(&extract_dir, 0) {
                    return Ok(found);
                }
            }

            let zip_esc = zip_path.to_string_lossy().replace('\'', "''");
            let dir_esc = extract_dir.to_string_lossy().replace('\'', "''");
            let ps_cmd = format!(
                "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                zip_esc, dir_esc
            );
            let ps_ok = std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &ps_cmd,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if ps_ok {
                if let Some(found) = find_extracted_exe(&extract_dir, 0) {
                    return Ok(found);
                }
            }

            bail!("解压更新包失败或压缩包中未找到 quickdesk.exe")
        };

        let res = run_extract();
        let copy_res = match res {
            Ok(extracted_exe) => {
                let _ = std::fs::remove_file(dest_exe_path);
                if std::fs::rename(&extracted_exe, dest_exe_path).is_err() {
                    std::fs::copy(&extracted_exe, dest_exe_path)?;
                }
                validate_pe_file(dest_exe_path)
            }
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_dir_all(&extract_dir);
        if copy_res.is_err() {
            let _ = std::fs::remove_file(dest_exe_path);
        }
        copy_res
    }

    fn stream_from_raced(
        raced: RacedStream,
        expected_size: u64,
        expected_sha256: &str,
        is_zip: bool,
        has_backup_candidates: bool,
        download_path: &Path,
        on_progress: &impl Fn(UpdateProgress),
    ) -> Result<u64> {
        let _ = std::fs::remove_file(download_path);
        let stream_recv_timeout = if has_backup_candidates { 12000 } else { 25000 };
        set_timeout_option(
            raced.session.0,
            INTERNET_OPTION_RECEIVE_TIMEOUT,
            stream_recv_timeout,
        );

        let total = if raced.header_total > 0 {
            raced.header_total
        } else {
            expected_size
        };

        let mut file = std::fs::File::create(download_path)?;
        let mut hasher = Sha256::new();
        file.write_all(&raced.prologue)?;
        hasher.update(&raced.prologue);

        let mut downloaded = raced.prologue.len() as u64;
        let initial_speed = compute_window_speed_bps(0, downloaded, raced.prologue_elapsed_ms);
        let mut smoothed_speed = initial_speed;

        let start = Instant::now();
        let mut speed_win_start = Instant::now();
        let mut speed_win_bytes = downloaded;
        let mut last_emit = Instant::now();
        let mut last_pct = if total > 0 {
            ((downloaded.saturating_mul(100)) / total).min(100) as u8
        } else {
            0
        };

        let mut samples: VecDeque<(Instant, u64)> = VecDeque::with_capacity(16);
        samples.push_back((start, downloaded));

        on_progress(UpdateProgress {
            downloaded,
            total,
            percent: last_pct,
            speed_bps: smoothed_speed,
            stage: format!("正在通过 {} 下载...", raced.label),
        });

        let mut chunk = [0u8; 64 * 1024];
        loop {
            let mut read: u32 = 0;
            let ok = unsafe {
                InternetReadFile(
                    raced.req.0,
                    chunk.as_mut_ptr() as *mut core::ffi::c_void,
                    chunk.len() as u32,
                    &mut read,
                )
            };
            if ok == 0 {
                drop(file);
                let _ = std::fs::remove_file(download_path);
                bail!("下载中断");
            }
            if read == 0 {
                break;
            }
            let slice = &chunk[..read as usize];
            file.write_all(slice)?;
            hasher.update(slice);
            downloaded += read as u64;

            let now = Instant::now();
            let win_elapsed = now.duration_since(speed_win_start);
            if win_elapsed >= Duration::from_secs(1) {
                let instant_speed = compute_window_speed_bps(
                    speed_win_bytes,
                    downloaded,
                    win_elapsed.as_millis() as u64,
                );
                smoothed_speed = if smoothed_speed == 0 {
                    instant_speed
                } else {
                    (smoothed_speed * 4 + instant_speed * 6) / 10
                };
                speed_win_start = now;
                speed_win_bytes = downloaded;
                samples.push_back((now, downloaded));
                while samples.len() > 8 {
                    samples.pop_front();
                }
            }

            if has_backup_candidates && start.elapsed() >= Duration::from_secs(LOW_SPEED_GRACE_SECS)
            {
                if let Some(&(oldest_at, oldest_bytes)) = samples.front() {
                    let window_ms = now.duration_since(oldest_at).as_millis() as u64;
                    if window_ms >= LOW_SPEED_WINDOW_MS {
                        let window_speed =
                            compute_window_speed_bps(oldest_bytes, downloaded, window_ms);
                        let remaining = if total > downloaded {
                            total - downloaded
                        } else {
                            u64::MAX
                        };
                        if window_speed < MIN_ACCEPTABLE_SPEED_BPS
                            && remaining > LOW_SPEED_MIN_REMAINING_BYTES
                        {
                            drop(file);
                            let _ = std::fs::remove_file(download_path);
                            bail!("当前通道速度过慢，切换备用高速通道");
                        }
                    }
                }
            }

            let pct = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(100) as u8
            } else {
                0
            };
            if pct != last_pct || last_emit.elapsed() >= Duration::from_millis(250) {
                last_pct = pct;
                last_emit = now;
                on_progress(UpdateProgress {
                    downloaded,
                    total,
                    percent: pct,
                    speed_bps: smoothed_speed,
                    stage: format!("正在通过 {} 下载...", raced.label),
                });
            }
        }
        file.flush()?;
        drop(file);

        let meta_len = std::fs::metadata(download_path)?.len();
        if raced.header_total > 0 && meta_len != raced.header_total {
            let _ = std::fs::remove_file(download_path);
            bail!(
                "下载不完整（期望 {} 字节，实际 {} 字节）",
                raced.header_total,
                meta_len
            );
        }
        if expected_size > 0 && meta_len != expected_size {
            let _ = std::fs::remove_file(download_path);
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
                let _ = std::fs::remove_file(download_path);
                bail!("SHA-256 校验失败");
            }
        }
        if !is_zip {
            if let Err(e) = validate_pe_file(download_path) {
                let _ = std::fs::remove_file(download_path);
                return Err(e);
            }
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
        let is_zip = download_url.to_ascii_lowercase().ends_with(".zip");
        let download_path = if is_zip {
            exe_dir.join("quickdesk.update.zip")
        } else {
            new_path.clone()
        };

        let all_candidates = build_download_candidates(download_url, mirror_mode, custom_mirror);
        let mut failed: HashSet<usize> = HashSet::new();
        let mut downloaded_len = None;
        let mut last_err = anyhow!("下载更新包失败");
        let mut wave_attempt = 0usize;

        while failed.len() < all_candidates.len() {
            let wave: Vec<(usize, DownloadCandidate)> = all_candidates
                .iter()
                .enumerate()
                .filter(|(idx, _)| !failed.contains(idx))
                .take(RACE_WAVE_SIZE)
                .map(|(idx, c)| (idx, c.clone()))
                .collect();
            if wave.is_empty() {
                break;
            }

            on_progress(UpdateProgress {
                downloaded: 0,
                total: expected_size,
                percent: 0,
                speed_bps: 0,
                stage: if wave_attempt == 0 {
                    "正在优选最快下载通道...".to_string()
                } else {
                    "正在切换备用高速通道...".to_string()
                },
            });

            let raced = match race_for_fastest_stream(&wave, expected_size, is_zip) {
                Ok(r) => r,
                Err(e) => {
                    for (idx, _) in &wave {
                        failed.insert(*idx);
                    }
                    last_err = e;
                    wave_attempt += 1;
                    continue;
                }
            };

            let raced_idx = raced.idx;
            let raced_label = raced.label.clone();
            let has_backup = all_candidates.len() > failed.len() + 1;
            match stream_from_raced(
                raced,
                expected_size,
                expected_sha256,
                is_zip,
                has_backup,
                &download_path,
                &on_progress,
            ) {
                Ok(len) => {
                    if is_zip {
                        on_progress(UpdateProgress {
                            downloaded: len,
                            total: len,
                            percent: 100,
                            speed_bps: 0,
                            stage: "正在解压更新包...".to_string(),
                        });
                        if let Err(e) = extract_exe_from_zip(&download_path, &new_path) {
                            let _ = std::fs::remove_file(&download_path);
                            let _ = std::fs::remove_file(&new_path);
                            failed.insert(raced_idx);
                            last_err = anyhow!("{} 解压失败: {}", raced_label, e);
                            wave_attempt += 1;
                            continue;
                        }
                        let _ = std::fs::remove_file(&download_path);
                    }
                    downloaded_len = Some(len);
                    break;
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&download_path);
                    let _ = std::fs::remove_file(&new_path);
                    failed.insert(raced_idx);
                    last_err = anyhow!("{} 失败: {}", raced_label, e);
                    wave_attempt += 1;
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

        if crate::install::is_installed_mode(&current_exe) {
            let _ = crate::install::ensure_start_menu_shortcut(&current_exe, true);
        }
        spawn_apply_update(&current_exe, &new_path, None)?;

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

    #[cfg(windows)]
    #[test]
    fn powershell_replaces_and_rolls_back_in_unicode_path() {
        use std::{fs, thread, time::Duration};
        let temp = std::env::temp_dir();
        let mut root = temp.join("qd_中文路径 测试");
        // Never touch an existing directory, including a parallel test's fixture.
        if let Err(e) = fs::create_dir(&root) {
            assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
            root = temp.join(format!("qd_中文路径 测试_{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
        }
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let cmd = fs::read(system.join("cmd.exe")).unwrap();
        for fail in [false, true] {
            let dir = if fail {
                root.join("O'Brien 的目录")
            } else {
                root.clone()
            };
            if fail {
                fs::create_dir(&dir).unwrap();
            }
            let current = dir.join("quickdesk (1).exe");
            let new = dir.join("quickdesk.exe.new");
            let backup = dir.join("quickdesk.exe.bak");
            let log = dir.join("quickdesk_update_error.log");
            let script = dir.join("quickdesk_apply_update.ps1");
            let marker = dir.join("launched.txt");
            if fail {
                fs::write(&current, &cmd).unwrap();
                fs::write(&new, b"invalid executable").unwrap();
            } else {
                fs::copy(system.join("hostname.exe"), &current).unwrap();
                fs::write(&new, &cmd).unwrap();
            }
            crate::install::write_utf8_bom_file(&script, &build_apply_update_script()).unwrap();
            assert!(fs::read(&script).unwrap().starts_with(b"\xef\xbb\xbf"));
            let output = crate::install::hidden_powershell(&script)
                .env("QD_UPDATE_PID", "0")
                .env("QD_UPDATE_CUR", &current)
                .env("QD_UPDATE_NEW", &new)
                .env("QD_UPDATE_BAK", &backup)
                .env("QD_UPDATE_LOG", &log)
                .env("QD_UPDATE_SCRIPT", &script)
                .env("QD_UPDATE_BOOTSTRAP", "0")
                .env("QD_UPDATE_ARGS", "/d /c echo launched>launched.txt")
                .output()
                .unwrap();
            assert_eq!(
                output.status.success(),
                !fail,
                "{output:?} {:?}",
                fs::read_to_string(&log)
            );
            for _ in 0..50 {
                if marker.exists() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert!(
                marker.exists(),
                "restart failed: {:?}",
                fs::read_to_string(&log)
            );
            assert_eq!(fs::read(&current).unwrap(), cmd);
            assert!(!new.exists() && !backup.exists() && !script.exists());
            if fail {
                let reason = consume_update_error_at(&log).unwrap();
                assert!(reason.contains("启动新版本"), "{reason}");
                assert!(!log.exists() && consume_update_error_at(&log).is_none());
            } else {
                assert!(!log.exists());
            }
            fs::write(&backup, b"stale").unwrap();
            cleanup_update_backup(&current);
            assert!(!backup.exists());
            fs::remove_file(marker).unwrap();
            fs::remove_file(current).unwrap();
            if fail {
                fs::remove_dir(dir).unwrap();
            }
        }
        fs::remove_dir(root).unwrap();
    }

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

    #[test]
    fn test_build_download_candidates_auto_direct_custom() {
        let gh = "https://github.com/v3887023/quickdesk/releases/download/v0.2.4/quickdesk.exe";

        let auto_list = build_download_candidates(gh, "auto", "");
        assert_eq!(auto_list.len(), BUILTIN_MIRRORS.len() + 1);
        assert_eq!(auto_list[0].label, "镜像 hk.gh-proxy.org");
        assert!(!auto_list[0].use_system_proxy);
        assert_eq!(auto_list[1].label, "镜像 gh-proxy.org");
        assert!(!auto_list[1].use_system_proxy);
        assert_eq!(auto_list[2].label, "GitHub 直连");
        assert!(auto_list[2].use_system_proxy);
        assert_eq!(auto_list[3].label, "镜像 cdn.gh-proxy.org");
        assert!(!auto_list[3].use_system_proxy);
        assert_eq!(auto_list[4].label, "镜像 hk.gh-proxy.com");
        assert!(!auto_list[4].use_system_proxy);

        let direct_list = build_download_candidates(gh, "direct", "");
        assert_eq!(
            direct_list,
            vec![DownloadCandidate {
                label: "GitHub 直连".to_string(),
                url: gh.to_string(),
                use_system_proxy: true,
            }]
        );

        let custom_list = build_download_candidates(gh, "custom", "https://my.mirror.test");
        assert_eq!(custom_list.len(), 2);
        assert_eq!(
            custom_list[0],
            DownloadCandidate {
                label: "自定义镜像".to_string(),
                url: format!("https://my.mirror.test/{}", gh),
                use_system_proxy: true,
            }
        );
        assert_eq!(custom_list[1].label, "GitHub 直连");
    }

    #[test]
    fn test_is_valid_exe_prologue() {
        assert!(!is_valid_asset_prologue(&[], false));
        assert!(!is_valid_asset_prologue(b"M", false));
        assert!(!is_valid_asset_prologue(b"<!DOCTYPE html>", false));
        assert!(is_valid_asset_prologue(b"MZ\x90\x00", false));

        assert!(!is_valid_asset_prologue(b"PK\x03", true));
        assert!(!is_valid_asset_prologue(b"MZ\x90\x00", true));
        assert!(!is_valid_asset_prologue(b"<!DOCTYPE html>", true));
        assert!(is_valid_asset_prologue(b"PK\x03\x04\x14\x00", true));
    }

    #[cfg(windows)]
    #[test]
    fn test_parse_github_rest_api_prefers_zip_and_falls_back_to_exe() {
        let with_zip = r#"{
            "tag_name": "v9.9.9",
            "name": "QuickDesk v9.9.9",
            "body": "notes",
            "html_url": "https://github.com/v3887023/quickdesk/releases/tag/v9.9.9",
            "assets": [
                {"name": "quickdesk.exe", "size": 6000000, "digest": "sha256:aaaa", "browser_download_url": "https://github.com/v3887023/quickdesk/releases/download/v9.9.9/quickdesk.exe"},
                {"name": "quickdesk-windows-x64.zip", "size": 2400000, "digest": "sha256:bbbb", "browser_download_url": "https://github.com/v3887023/quickdesk/releases/download/v9.9.9/quickdesk-windows-x64.zip"}
            ]
        }"#;
        let info_zip = win_impl::parse_github_rest_api(with_zip).unwrap();
        assert_eq!(info_zip.asset_name, "quickdesk-windows-x64.zip");
        assert_eq!(info_zip.asset_size, 2400000);
        assert_eq!(info_zip.asset_sha256, "bbbb");

        let legacy_exe = r#"{
            "tag_name": "v9.9.8",
            "assets": [
                {"name": "quickdesk.exe", "size": 6000000, "digest": "sha256:aaaa", "browser_download_url": "https://github.com/v3887023/quickdesk/releases/download/v9.9.8/quickdesk.exe"}
            ]
        }"#;
        let info_exe = win_impl::parse_github_rest_api(legacy_exe).unwrap();
        assert_eq!(info_exe.asset_name, "quickdesk.exe");
        assert_eq!(info_exe.asset_size, 6000000);
    }

    #[cfg(windows)]
    #[test]
    fn test_extract_exe_from_zip_round_trip() {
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

        // Minimal stored (method 0) ZIP archive containing quickdesk.exe
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }
        let name = b"quickdesk.exe";
        let crc = crc32(&pe);
        let size = pe.len() as u32;
        let mut zip = Vec::new();
        // Local file header
        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&size.to_le_bytes());
        zip.extend_from_slice(&size.to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(&pe);

        let cd_offset = zip.len() as u32;
        // Central directory header
        zip.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&size.to_le_bytes());
        zip.extend_from_slice(&size.to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(name);
        let cd_size = (zip.len() as u32) - cd_offset;

        // End of central directory
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&cd_size.to_le_bytes());
        zip.extend_from_slice(&cd_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());

        let tmp_dir = std::env::temp_dir().join(format!("qd_zip_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let zip_path = tmp_dir.join("test.zip");
        let out_exe = tmp_dir.join("quickdesk.exe.new");
        std::fs::write(&zip_path, &zip).unwrap();

        win_impl::extract_exe_from_zip(&zip_path, &out_exe).unwrap();
        let extracted = std::fs::read(&out_exe).unwrap();
        assert_eq!(extracted, pe);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_compute_window_speed_bps() {
        assert_eq!(compute_window_speed_bps(1024, 1024 + 500_000, 2000), 250_000);
        assert_eq!(compute_window_speed_bps(500, 100, 1000), 0);
        assert_eq!(compute_window_speed_bps(0, 1024, 0), 1_024_000);
    }
}
