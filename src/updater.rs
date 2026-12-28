//! 更新入口、共享类型和可独立测试的版本、镜像、PE 校验规则。
use anyhow::{bail, Result};
use serde::Serialize;
use std::path::Path;

#[cfg(windows)]
mod apply;
#[cfg(windows)]
pub(crate) use apply::{
    cleanup_update_backup, consume_last_update_error, spawn_apply_update,
    spawn_apply_update_elevated, update_error_path,
};
#[cfg(windows)]
mod archive;
#[cfg(windows)]
mod http;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod release;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod transfer;

#[cfg(windows)]
pub(crate) use archive::extract_exe_from_zip;
#[cfg(windows)]
pub use install::download_and_prepare_update;
#[cfg(windows)]
pub use release::*;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/v3887023/quickdesk/releases/latest";
pub const RELEASES_LATEST_URL: &str = "https://github.com/v3887023/quickdesk/releases/latest";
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
        let raw_size = u32::from_le_bytes([
            data[off + 16],
            data[off + 17],
            data[off + 18],
            data[off + 19],
        ]) as u64;
        let raw_ptr = u32::from_le_bytes([
            data[off + 20],
            data[off + 21],
            data[off + 22],
            data[off + 23],
        ]) as u64;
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

#[cfg(not(windows))]
mod unsupported {
    use super::{UpdateInfo, UpdateProgress};
    use anyhow::{bail, Result};
    use std::path::PathBuf;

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

#[cfg(not(windows))]
pub use unsupported::{check_latest_release, download_and_prepare_update};
