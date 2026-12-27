use super::{
    apply_mirror_prefix, build_download_candidates, compute_window_speed_bps, is_newer_version,
    is_valid_asset_prologue, validate_pe_bytes, DownloadCandidate, BUILTIN_MIRRORS,
};
#[cfg(windows)]
use super::{extract_exe_from_zip, parse_github_rest_api};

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
    let info_zip = parse_github_rest_api(with_zip).unwrap();
    assert_eq!(info_zip.asset_name, "quickdesk-windows-x64.zip");
    assert_eq!(info_zip.asset_size, 2400000);
    assert_eq!(info_zip.asset_sha256, "bbbb");

    let legacy_exe = r#"{
            "tag_name": "v9.9.8",
            "assets": [
                {"name": "quickdesk.exe", "size": 6000000, "digest": "sha256:aaaa", "browser_download_url": "https://github.com/v3887023/quickdesk/releases/download/v9.9.8/quickdesk.exe"}
            ]
        }"#;
    let info_exe = parse_github_rest_api(legacy_exe).unwrap();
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

    extract_exe_from_zip(&zip_path, &out_exe).unwrap();
    let extracted = std::fs::read(&out_exe).unwrap();
    assert_eq!(extracted, pe);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_compute_window_speed_bps() {
    assert_eq!(
        compute_window_speed_bps(1024, 1024 + 500_000, 2000),
        250_000
    );
    assert_eq!(compute_window_speed_bps(500, 100, 1000), 0);
    assert_eq!(compute_window_speed_bps(0, 1024, 0), 1_024_000);
}
