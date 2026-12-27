//! 查询发布源，解析版本、资源名称和校验信息。
use super::{
    apply_mirror_prefix, current_version, http::http_get_text, is_newer_version, UpdateInfo,
    CHECK_LATEST_MIRRORS, RELEASES_API_URL, RELEASES_LATEST_URL, RELEASES_PAGE_URL,
};
use anyhow::{anyhow, bail, Result};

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
