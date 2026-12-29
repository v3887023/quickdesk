use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::protocol::crypto::generate_ed25519_keypair;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerConfig {
    #[serde(default)]
    pub id_server: String,
    #[serde(default)]
    pub relay_server: String,
    #[serde(default)]
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedClient {
    pub client_id: String,
    pub name: String,
    pub public_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub host_id: String,
    #[serde(default)]
    pub host_uuid: String,
    #[serde(default)]
    pub host_sk_b64: String,
    #[serde(default)]
    pub allowed_ports: Vec<i32>,
    #[serde(default)]
    pub fallback_password: String,
    #[serde(default)]
    pub trusted_clients: Vec<TrustedClient>,
    #[serde(default)]
    pub quickview_privacy_screen: bool,
    #[serde(default)]
    pub quickview_lock_on_disconnect: bool,
    #[serde(default)]
    pub quickview_virtual_display: bool,
    #[serde(default)]
    pub quickview_sync_dpi: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host_id: default_host_id(),
            host_uuid: default_host_uuid(),
            host_sk_b64: default_ed25519_sk_b64(),
            allowed_ports: default_allowed_ports(),
            fallback_password: String::new(),
            trusted_clients: Vec::new(),
            quickview_privacy_screen: false,
            quickview_lock_on_disconnect: false,
            quickview_virtual_display: false,
            quickview_sync_dpi: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub id: String,
    pub name: String,
    #[serde(default = "default_os")]
    pub os: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    pub peer_id: String,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    #[serde(default)]
    pub peer_pk_b64: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_remote_host")]
    pub remote_host: String,
    #[serde(default = "default_remote_port")]
    pub remote_port: i32,
    #[serde(default)]
    pub local_port: u16,
    #[serde(default)]
    pub force_relay: bool,
    #[serde(default)]
    pub rdp_client: crate::rdp::Client,
    #[serde(default)]
    pub rdp_username: String,
    #[serde(default)]
    pub rdp_domain: String,
    #[serde(default = "default_rdp_preset")]
    pub rdp_preset: String,
    #[serde(default)]
    pub rdp_width: u32,
    #[serde(default)]
    pub rdp_height: u32,
    #[serde(default = "default_true")]
    pub rdp_fullscreen: bool,
    #[serde(default)]
    pub custom_cmd: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub last_connected_ts: u64,
}

/// Deterministic per-device loopback IP (`127.0.o3.o4`) so each remote Windows PC
/// has its own isolated Windows Credential Manager slot (`TERMSRV/127.0.o3.o4`).
pub fn device_loopback_ip(peer_id: &str) -> String {
    let mut h: u32 = 2166136261;
    for b in peer_id.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    let o3 = ((h >> 8) % 240) as u8 + 1;
    let o4 = (h % 240) as u8 + 1;
    format!("127.0.{}.{}", o3, o4)
}

fn default_os() -> String {
    "windows".to_string()
}
fn default_mode() -> String {
    "rdp".to_string()
}
fn default_auth_mode() -> String {
    "password".to_string()
}
fn default_remote_host() -> String {
    "127.0.0.1".to_string()
}
fn default_remote_port() -> i32 {
    3389
}
fn default_rdp_preset() -> String {
    "2k_fullscreen".to_string()
}
fn default_allowed_ports() -> Vec<i32> {
    vec![3389, 5900, 22]
}
pub fn default_host_id() -> String {
    let n = 100_000_000u32 + (rand::random::<u32>() % 899_999_999u32);
    n.to_string()
}
fn default_host_uuid() -> String {
    Uuid::new_v4().to_string()
}
fn default_ed25519_sk_b64() -> String {
    let (sk, _) = generate_ed25519_keypair();
    BASE64.encode(sk)
}

pub fn get_computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "QuickDesk-PC".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub my_id: String,
    #[serde(default)]
    pub client_name: String,
    #[serde(default)]
    pub client_sk_b64: String,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub rustdesk_exe_path: String,
    #[serde(default)]
    pub host: HostConfig,
    #[serde(default)]
    pub devices: Vec<DeviceConfig>,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    #[serde(default = "default_true")]
    pub auto_refresh_online: bool,
    #[serde(default = "default_true")]
    pub auto_check_update: bool,
    #[serde(default = "default_update_mirror_mode")]
    pub update_mirror_mode: String,
    #[serde(default)]
    pub update_mirror_url: String,
    #[serde(default)]
    pub hide_rdp_bar: bool,
    #[serde(default)]
    pub rdp_audio_mode: u8,
    #[serde(default = "default_true")]
    pub rdp_redirect_clipboard: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_rdp_client: Option<crate::rdp::Client>,
    /// 保留远端系统动画（仅 QuickRDP 生效；默认沿用原性能标志）。
    #[serde(default = "default_true")]
    pub rdp_keep_animations: bool,
    #[cfg(all(windows, feature = "tauri-workspace"))]
    #[serde(default,skip_serializing_if="serde_json::Value::is_null")]
    pub workspace_shortcuts:serde_json::Value,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub window_width: u32,
    #[serde(default)]
    pub window_height: u32,
    #[serde(default)]
    pub window_maximized: bool,
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_update_mirror_mode() -> String {
    "auto".to_string()
}

pub fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
pub fn format_last_connected(ts: u64) -> String {
    if ts == 0 {
        return "从未连接".to_string();
    }
    let now = unix_now_secs();
    let diff = now.saturating_sub(ts);
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86400 {
        format!("{} 小时前", diff / 3600)
    } else if diff < 86400 * 30 {
        format!("{} 天前", diff / 86400)
    } else {
        format!("{} 个月前", diff / (86400 * 30))
    }
}

fn default_my_id() -> String {
    format!("qd-{:08x}", rand::random::<u32>())
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            my_id: default_my_id(),
            client_name: get_computer_name(),
            client_sk_b64: default_ed25519_sk_b64(),
            server: ServerConfig::default(),
            rustdesk_exe_path: detect_rustdesk_exe().unwrap_or_default(),
            host: HostConfig::default(),
            devices: Vec::new(),
            minimize_to_tray: !crate::edition::DEV,
            auto_refresh_online: true,
            auto_check_update: true,
            update_mirror_mode: default_update_mirror_mode(),
            update_mirror_url: String::new(),
            hide_rdp_bar: false,
            rdp_audio_mode: 0,
            rdp_redirect_clipboard: true,
            default_rdp_client: None,
            rdp_keep_animations: true,
            #[cfg(all(windows, feature = "tauri-workspace"))]
            workspace_shortcuts:serde_json::Value::Null,
            theme: default_theme(),
            groups: Vec::new(),
            window_width: 0,
            window_height: 0,
            window_maximized: false,
        }
    }
}

pub fn decode_key_32(b64: &str) -> Result<[u8; 32]> {
    let bytes = BASE64.decode(b64.trim()).context("密钥 Base64 解码失败")?;
    if bytes.len() != 32 {
        return Err(anyhow!("密钥长度无效"));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

pub fn config_file_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join(crate::edition::CONFIG_FILE);
        }
    }
    PathBuf::from(crate::edition::CONFIG_FILE)
}

pub fn load_config() -> AppConfig {
    let path = config_file_path();
    let mut dirty = crate::edition::DEV && !path.exists();
    let mut cfg = if let Ok(text) = std::fs::read_to_string(&path) {
        serde_json::from_str::<AppConfig>(&text).unwrap_or_default()
    } else {
        AppConfig::default()
    };
    if cfg.my_id.trim().is_empty() {
        cfg.my_id = default_my_id();
        dirty = true;
    }
    if cfg.client_name.trim().is_empty() {
        cfg.client_name = get_computer_name();
        dirty = true;
    }
    if decode_key_32(&cfg.client_sk_b64).is_err() {
        cfg.client_sk_b64 = default_ed25519_sk_b64();
        dirty = true;
    }
    if cfg.host.host_id.trim().is_empty() {
        cfg.host.host_id = default_host_id();
        dirty = true;
    }
    if cfg.host.host_uuid.trim().is_empty() {
        cfg.host.host_uuid = default_host_uuid();
        dirty = true;
    }
    if decode_key_32(&cfg.host.host_sk_b64).is_err() {
        cfg.host.host_sk_b64 = default_ed25519_sk_b64();
        dirty = true;
    }
    if cfg.host.allowed_ports.is_empty() {
        cfg.host.allowed_ports = default_allowed_ports();
        dirty = true;
    }
    if cfg.rustdesk_exe_path.trim().is_empty() {
        if let Some(detected) = detect_rustdesk_exe() {
            cfg.rustdesk_exe_path = detected;
        }
    }
    if crate::edition::DEV {
        dirty |= cfg.host.enabled || cfg.auto_check_update;
        cfg.host.enabled = false;
        cfg.auto_check_update = false;
    }
    if dirty {
        let _ = save_config(&cfg);
    }
    cfg
}

pub fn save_config(cfg: &AppConfig) -> Result<()> {
    let path = config_file_path();
    let json = serde_json::to_string_pretty(cfg)?;
    std::fs::write(&path, json).with_context(|| format!("写入配置文件失败: {}", path.display()))?;
    Ok(())
}

pub fn detect_rustdesk_exe() -> Option<String> {
    let mut candidates = vec![
        PathBuf::from(r"D:\RustDesk\RustDesk.exe"),
        PathBuf::from(r"C:\Program Files\RustDesk\rustdesk.exe"),
        PathBuf::from(r"C:\Program Files (x86)\RustDesk\rustdesk.exe"),
    ];
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local_app).join(r"Programs\RustDesk\RustDesk.exe"));
    }
    for p in candidates {
        if p.exists() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

/// Parse a QuickDesk pairing token such as `QD-729481503-482916`, `QD-qd-mac-957d1cff-820104`,
/// or `729481503 482916`.
pub fn parse_pair_token(input: &str) -> Result<(String, String)> {
    let trimmed = input.trim();
    let sep_idx = trimmed
        .rfind(|c: char| c == '-' || c == ':' || c.is_whitespace())
        .ok_or_else(|| {
            anyhow!("配对口令格式应为 QD-<设备ID>-<6位配对码>（或直接填设备 ID 与 6 位配对码）")
        })?;
    let sep_len = trimmed[sep_idx..]
        .chars()
        .next()
        .map_or(1, char::len_utf8);
    let left_raw = trimmed[..sep_idx]
        .trim_end_matches(|c: char| c == '-' || c == ':' || c.is_whitespace())
        .trim();
    let code = trimmed[sep_idx + sep_len..].trim().to_string();

    let peer_id = if let Some(rest) = left_raw.strip_prefix("QD-") {
        rest
    } else if left_raw.len() >= 3
        && left_raw[..3].eq_ignore_ascii_case("qd-")
        && !left_raw.to_ascii_lowercase().starts_with("qd-mac-")
        && !left_raw.to_ascii_lowercase().starts_with("qd-linux-")
    {
        &left_raw[3..]
    } else {
        left_raw
    }
    .trim()
    .to_string();

    if peer_id.len() < 5
        || peer_id.chars().any(char::is_whitespace)
        || code.len() != 6
        || !code.chars().all(|c| c.is_ascii_digit())
    {
        return Err(anyhow!("设备 ID 或 6 位数字配对码格式不正确"));
    }
    Ok((peer_id, code))
}

#[derive(Deserialize)]
struct RustDeskExportJson {
    #[serde(default)]
    host: String,
    #[serde(default)]
    relay: String,
    #[serde(default)]
    key: String,
}

/// Parse RustDesk's reversed-Base64 JSON config string without logging its contents.
pub fn parse_rustdesk_config_str(encoded: &str) -> Result<ServerConfig> {
    let trimmed = encoded.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("配置串不能为空"));
    }
    let mut reversed: String = trimmed.chars().rev().collect();
    let rem = reversed.len() % 4;
    if rem != 0 {
        for _ in 0..(4 - rem) {
            reversed.push('=');
        }
    }
    let bytes = BASE64
        .decode(reversed.as_bytes())
        .context("配置串 Base64 解码失败，请确认完整复制")?;
    let json_str = String::from_utf8(bytes).context("配置串解码后不是有效的 UTF-8 文本")?;
    let parsed: RustDeskExportJson =
        serde_json::from_str(&json_str).context("配置串 JSON 格式无效")?;
    if parsed.host.trim().is_empty() {
        return Err(anyhow!("配置串中缺少服务器地址 (host)"));
    }
    Ok(ServerConfig {
        id_server: parsed.host.trim().to_string(),
        relay_server: if parsed.relay.trim().is_empty() {
            parsed.host.trim().to_string()
        } else {
            parsed.relay.trim().to_string()
        },
        key: parsed.key.trim().to_string(),
    })
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_value(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return s[1..s.len() - 1].to_string();
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    s.to_string()
}

/// Lightweight parser for simple `key = 'value'` / `key = "value"` entries in RustDesk TOML files.
pub fn parse_simple_toml_string(
    raw: &str,
    section: Option<&str>,
    target_key: &str,
) -> Option<String> {
    let mut current_section: Option<String> = None;
    for line in raw.lines() {
        let cleaned = strip_toml_comment(line).trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.starts_with('[') && cleaned.ends_with(']') && !cleaned.starts_with("[[") {
            let name = cleaned[1..cleaned.len() - 1].trim();
            current_section = if name.is_empty() {
                None
            } else {
                Some(name.to_string())
            };
            continue;
        }
        if current_section.as_deref() != section {
            continue;
        }
        if let Some((k, v)) = cleaned.split_once('=') {
            let key = k.trim().trim_matches(|c| c == '"' || c == '\'');
            if key == target_key {
                return Some(unquote_toml_value(v));
            }
        }
    }
    None
}

/// Read server config & local peer ID from %APPDATA%\RustDesk\config\RustDesk2.toml & RustDesk.toml.
pub fn import_from_local_rustdesk() -> Result<(ServerConfig, Option<String>)> {
    let appdata = std::env::var("APPDATA").context("无法读取 APPDATA 环境变量")?;
    let dir = PathBuf::from(appdata).join("RustDesk").join("config");
    let toml2_path = dir.join("RustDesk2.toml");
    let toml1_path = dir.join("RustDesk.toml");

    let mut srv = ServerConfig::default();
    if toml2_path.exists() {
        let raw = std::fs::read_to_string(&toml2_path)?;
        if let Some(s) = parse_simple_toml_string(&raw, Some("options"), "custom-rendezvous-server")
        {
            srv.id_server = s.trim().to_string();
        }
        if let Some(s) = parse_simple_toml_string(&raw, Some("options"), "relay-server") {
            srv.relay_server = s.trim().to_string();
        }
        if let Some(s) = parse_simple_toml_string(&raw, Some("options"), "key") {
            srv.key = s.trim().to_string();
        }
    }

    if srv.id_server.is_empty() {
        return Err(anyhow!("本机 RustDesk 配置中未找到自定义服务器地址"));
    }
    if srv.relay_server.is_empty() {
        srv.relay_server = srv.id_server.clone();
    }

    let mut local_id = None;
    if toml1_path.exists() {
        if let Ok(raw) = std::fs::read_to_string(&toml1_path) {
            if let Some(id) = parse_simple_toml_string(&raw, None, "id") {
                if !id.trim().is_empty() {
                    local_id = Some(id.trim().to_string());
                }
            }
        }
    }

    Ok((srv, local_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_rustdesk_config_str() {
        let sample = r#"{"host":"rd.example.com","relay":"relay.example.com","key":"testkey=="}"#;
        let b64 = BASE64.encode(sample.as_bytes());
        let rev: String = b64.chars().rev().collect();
        let parsed = parse_rustdesk_config_str(&rev).unwrap();
        assert_eq!(parsed.id_server, "rd.example.com");
        assert_eq!(parsed.relay_server, "relay.example.com");
        assert_eq!(parsed.key, "testkey==");
    }

    #[test]
    fn test_parse_pair_token() {
        let (id, code) = parse_pair_token("QD-729481503-482916").unwrap();
        assert_eq!(id, "729481503");
        assert_eq!(code, "482916");

        let (id2, code2) = parse_pair_token("729481503 001234").unwrap();
        assert_eq!(id2, "729481503");
        assert_eq!(code2, "001234");

        let (id3, code3) = parse_pair_token("QD-qd-mac-957d1cff-820104").unwrap();
        assert_eq!(id3, "qd-mac-957d1cff");
        assert_eq!(code3, "820104");

        let (id4, code4) = parse_pair_token("qd-mac-957d1cff-820104").unwrap();
        assert_eq!(id4, "qd-mac-957d1cff");
        assert_eq!(code4, "820104");

        let (id5, code5) = parse_pair_token("qd-mac-957d1cff 820104").unwrap();
        assert_eq!(id5, "qd-mac-957d1cff");
        assert_eq!(code5, "820104");

        let (id6, code6) = parse_pair_token("qd-qd-mac-957d1cff-820104").unwrap();
        assert_eq!(id6, "qd-mac-957d1cff");
        assert_eq!(code6, "820104");

        assert!(parse_pair_token("bad-token").is_err());
    }

    #[test]
    fn test_parse_simple_toml_string() {
        let sample = r#"
id = '123456789' # top-level peer id

[options]
custom-rendezvous-server = 'rd.example.com'
relay-server = "relay.example.com" # inline comment
key = "abc\"def\\ghi"
"#;
        assert_eq!(
            parse_simple_toml_string(sample, None, "id").as_deref(),
            Some("123456789")
        );
        assert_eq!(
            parse_simple_toml_string(sample, Some("options"), "custom-rendezvous-server")
                .as_deref(),
            Some("rd.example.com")
        );
        assert_eq!(
            parse_simple_toml_string(sample, Some("options"), "relay-server").as_deref(),
            Some("relay.example.com")
        );
        assert_eq!(
            parse_simple_toml_string(sample, Some("options"), "key").as_deref(),
            Some("abc\"def\\ghi")
        );
        assert_eq!(
            parse_simple_toml_string(sample, Some("options"), "id"),
            None
        );
    }

    #[test]
    fn test_legacy_config_defaults() {
        let legacy = r#"{
            "my_id": "qd-1234",
            "devices": [{
                "id": "dev_1",
                "name": "Office",
                "peer_id": "123456789"
            }]
        }"#;
        let cfg: AppConfig = serde_json::from_str(legacy).unwrap();
        assert!(cfg.minimize_to_tray);
        assert!(cfg.auto_refresh_online);
        assert!(!cfg.hide_rdp_bar);
        assert_eq!(cfg.theme, "system");
        assert!(cfg.groups.is_empty());
        assert_eq!(cfg.devices.len(), 1);
        assert!(!cfg.devices[0].pinned);
        assert_eq!(cfg.devices[0].group, "");
        assert_eq!(cfg.devices[0].last_connected_ts, 0);
        assert_eq!(cfg.devices[0].rdp_width, 0);
        assert_eq!(cfg.devices[0].rdp_height, 0);
        assert!(cfg.devices[0].rdp_fullscreen);
        assert_eq!(cfg.devices[0].rdp_client, crate::rdp::Client::Mstsc);
        assert!(cfg.devices[0].rdp_username.is_empty());
        assert!(cfg.devices[0].rdp_domain.is_empty());
    }

    #[test]
    fn test_format_last_connected() {
        assert_eq!(format_last_connected(0), "从未连接");
        let now = unix_now_secs();
        assert_eq!(format_last_connected(now.saturating_sub(15)), "刚刚");
        assert_eq!(format_last_connected(now.saturating_sub(300)), "5 分钟前");
        assert_eq!(format_last_connected(now.saturating_sub(7200)), "2 小时前");
        assert_eq!(format_last_connected(now.saturating_sub(86400 * 3)), "3 天前");
    }
}
