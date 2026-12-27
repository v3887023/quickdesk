//! 只读复用上一级 QuickDesk 的 RDP 配对。共享状态只保留展示数据。
//! 父目录中的登录身份和服务器只注入单次连接持有的配置副本。
use crate::config::{decode_key_32, AppConfig, DeviceConfig, ServerConfig};
use crate::rdp::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, sync::OnceLock};

static SOURCE: OnceLock<PathBuf> = OnceLock::new();
const PREFIX: &str = "preview-";
type Result<T> = std::result::Result<T, &'static str>;

pub fn active() -> bool {
    SOURCE.get().is_some()
}

#[derive(Deserialize)]
struct Catalog {
    devices: Vec<Target>,
}

// 不反序列化原配置的被控端、主控端和自定义命令。兼容早期没有 id、mode 的记录。
#[derive(Default, Deserialize)]
#[serde(default)]
struct Target {
    id: String,
    peer_id: String,
    name: String,
    mode: String,
    remote_host: String,
    remote_port: i32,
    auth_mode: String,
    peer_pk_b64: String,
    force_relay: bool,
    rdp_username: String,
    rdp_domain: String,
}

impl Target {
    fn display(&self) -> Option<DeviceConfig> {
        let peer = self.peer_id.trim();
        if peer.is_empty() || !matches!(self.mode.as_str(), "" | "rdp") {
            return None;
        }
        let auth = match self.auth_mode.as_str() {
            "" | "password" => "password",
            "trusted_key" => "trusted_key",
            _ => return None,
        };
        let host = match self.remote_host.trim() {
            "" => "127.0.0.1",
            h => h,
        };
        let port = match self.remote_port {
            0 => 3389,
            n @ 1..=65535 => n,
            _ => return None,
        };
        let signature =
            serde_json::to_vec(&(&self.id, peer, host, port, auth, self.peer_pk_b64.trim()))
                .ok()?;
        let id = format!("{PREFIX}{:x}", Sha256::digest(signature));
        Some(DeviceConfig {
            id,
            name: if self.name.trim().is_empty() {
                peer.to_owned()
            } else {
                self.name.clone()
            },
            mode: "rdp".into(),
            os: "windows".into(),
            peer_id: peer.into(),
            remote_host: host.into(),
            remote_port: port,
            local_port: 0,
            force_relay: self.force_relay,
            auth_mode: auth.into(),
            peer_pk_b64: String::new(),
            password: String::new(),
            rdp_username: self.rdp_username.clone(),
            rdp_domain: self.rdp_domain.clone(),
            rdp_client: Client::QuickRdp,
            rdp_preset: "2k_window".into(),
            rdp_width: 2560,
            rdp_height: 1440,
            rdp_fullscreen: false,
            pinned: false,
            last_connected_ts: 0,
            custom_cmd: String::new(),
            group: String::new(),
        })
    }
}

fn read(path: &std::path::Path) -> Result<String> {
    fs::read_to_string(path).map_err(|_| {
        "请把 QuickDesk-Preview 文件夹放到已有 quickdesk.json 旁边，再双击 Start.cmd。"
    })
}

fn populate(cfg: &mut AppConfig, source: &str) -> Result<()> {
    let catalog: Catalog = serde_json::from_str(source.trim_start_matches('\u{feff}'))
        .map_err(|_| "无法读取上级目录的 quickdesk.json，请核对文件内容。")?;
    let previous = std::mem::take(&mut cfg.devices);
    for mut device in catalog.devices.iter().filter_map(Target::display) {
        if cfg.devices.iter().any(|d| d.id == device.id) {
            return Err("原配置中有重复的 RDP 目标，请先核对设备列表。");
        }
        if let Some(old) = previous.iter().find(|d| d.id == device.id) {
            device.rdp_preset.clone_from(&old.rdp_preset);
            device.rdp_client = old.rdp_client;
            device.rdp_width = old.rdp_width;
            device.rdp_height = old.rdp_height;
            device.rdp_fullscreen = old.rdp_fullscreen;
            device.rdp_username.clone_from(&old.rdp_username);
            device.rdp_domain.clone_from(&old.rdp_domain);
            device.last_connected_ts = old.last_connected_ts;
            device.pinned = old.pinned;
        }
        cfg.devices.push(device);
    }
    if cfg.devices.is_empty() {
        return Err("上级目录的 quickdesk.json 中没有可用的 RDP 配对记录。");
    }
    cfg.devices
        .extend(previous.into_iter().filter(|d| !d.id.starts_with(PREFIX)));
    cfg.auto_refresh_online = false;
    Ok(())
}

fn initialize(cfg: &mut AppConfig) -> Result<()> {
    let local = crate::config::config_file_path();
    let dir = local.parent().ok_or("无法确定预览版目录。")?;
    if dir.join("quickdesk.json").exists() {
        return Err("请使用独立的 QuickDesk-Preview 子目录，避免与原版文件混放。");
    }
    let source = dir
        .parent()
        .ok_or("请使用独立子目录。")?
        .join("quickdesk.json");
    populate(cfg, &read(&source)?)?;
    SOURCE.set(source).map_err(|_| "预览模式已经启动。")?;
    // main 在创建运行时和 WebView 前调用。
    Ok(())
}

pub fn start(mut cfg: AppConfig, minimized: bool) -> AppConfig {
    if let Err(message) = initialize(&mut cfg) {
        if !minimized {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};
            let wide = message.encode_utf16().chain([0]).collect::<Vec<_>>();
            // SAFETY: 字符串以 NUL 结尾，调用返回前保持有效。
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    wide.as_ptr(),
                    windows_sys::core::w!("QuickDesk Preview"),
                    MB_OK | MB_ICONWARNING,
                );
            }
        }
        std::process::exit(2);
    }
    cfg
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Credentials {
    my_id: String,
    client_name: String,
    client_sk_b64: String,
    server: ServerConfig,
    devices: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(flatten)]
    target: Target,
    #[serde(default)]
    password: String,
}

fn resolve(
    source: &str,
    mut cfg: AppConfig,
    mut dev: DeviceConfig,
) -> Result<(AppConfig, DeviceConfig)> {
    let original: Credentials = serde_json::from_str(source.trim_start_matches('\u{feff}'))
        .map_err(|_| "原配置无法读取，请核对后重启预览版。")?;
    let changed = "设备或配对信息已变化，请重启预览版并核对目标。";
    let mut matches = original.devices.into_iter().filter(|entry| {
        entry.target.display().is_some_and(|d| {
            d.id == dev.id
                && d.peer_id == dev.peer_id
                && d.remote_host == dev.remote_host
                && d.remote_port == dev.remote_port
                && d.auth_mode == dev.auth_mode
        })
    });
    let selected = matches.next().ok_or(changed)?;
    if matches.next().is_some() || dev.mode != "rdp" || !dev.custom_cmd.is_empty() {
        return Err(changed);
    }
    if original.server.id_server.trim().is_empty() || original.server.key.trim().is_empty() {
        return Err("原配置中缺少中继服务器设置。");
    }
    cfg.server = original.server;
    cfg.my_id = if original.my_id.trim().is_empty() {
        "quickrdp".into()
    } else {
        original.my_id
    };
    dev.force_relay |= selected.target.force_relay;
    if dev.auth_mode == "trusted_key" {
        decode_key_32(&original.client_sk_b64).map_err(|_| "原配置的主控身份无效。")?;
        decode_key_32(&selected.target.peer_pk_b64)
            .map_err(|_| "远端设备的配对公钥缺失或无效，请核对原配对。")?;
        cfg.client_name = if original.client_name.trim().is_empty() {
            "QuickRDP".into()
        } else {
            original.client_name
        };
        cfg.client_sk_b64 = original.client_sk_b64;
        dev.peer_pk_b64 = selected.target.peer_pk_b64;
    } else {
        dev.password = selected.password.trim().to_owned();
        if dev.password.is_empty() {
            return Err("原配置未保存此设备的访问密码，请先在原版中完成配对。");
        }
    }
    Ok((cfg, dev))
}

pub fn for_connection(cfg: AppConfig, dev: DeviceConfig) -> Result<(AppConfig, DeviceConfig)> {
    if !dev.id.starts_with(PREFIX) {
        return Ok((cfg, dev));
    }
    let path = SOURCE.get().ok_or("请从预览目录的 Start.cmd 启动。")?;
    resolve(&read(path)?, cfg, dev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use serde_json::json;

    const LEGACY: &str = r#"{
        "my_id":"old-id","client_sk_b64":"private-identity",
        "server":{"id_server":"server.example","key":"server-key"},
        "devices":[
            {"name":"Office","peer_id":"123456789","password":"pair-secret","custom_cmd":"ignore-me","force_relay":true},
            {"peer_id":"999999999","mode":"ssh"},
            {"peer_id":"192.168.1.1","auth_mode":"lan"}
        ]
    }"#;

    #[test]
    fn old_password_entry_only_uses_secrets_in_connection() {
        let mut cfg = AppConfig::default();
        populate(&mut cfg, LEGACY).unwrap();
        assert_eq!(cfg.devices.len(), 1);
        let dev = cfg.devices[0].clone();
        assert_eq!(dev.remote_port, 3389);
        assert_eq!(dev.remote_host, "127.0.0.1");
        assert_eq!(dev.rdp_client, Client::QuickRdp);
        let (local, remote) = resolve(LEGACY, cfg.clone(), dev).unwrap();
        assert_eq!(local.server.id_server, "server.example");
        assert_eq!(local.my_id, "old-id");
        assert_eq!(remote.password, "pair-secret");
        assert!(remote.force_relay);
        let public = serde_json::to_string(&cfg).unwrap();
        for secret in [
            "private-identity",
            "pair-secret",
            "server-key",
            "server.example",
            "old-id",
            "ignore-me",
        ] {
            assert!(!public.contains(secret));
        }
    }

    #[test]
    fn paired_identity_is_never_exported_or_retargeted() {
        let secret = STANDARD.encode([1u8; 32]);
        let pin = STANDARD.encode([2u8; 32]);
        let data = json!({
            "client_sk_b64":secret, "server":{"id_server":"server.example","key":"key"},
            "devices":[{"id":"one","peer_id":"123456789","auth_mode":"trusted_key","peer_pk_b64":pin}]
        }).to_string();
        let mut cfg = AppConfig::default();
        populate(&mut cfg, &data).unwrap();
        cfg.devices[0].rdp_preset = "dual_2k_window".into();
        populate(&mut cfg, &data).unwrap();
        let mut dev = cfg.devices[0].clone();
        assert_eq!(dev.rdp_preset, "dual_2k_window");
        assert!(!serde_json::to_string(&cfg).unwrap().contains(&secret));
        let (local, remote) = resolve(&data, cfg.clone(), dev.clone()).unwrap();
        assert_eq!(local.client_sk_b64, secret);
        assert_eq!(remote.peer_pk_b64, pin);
        assert!(resolve(
            &data.replace(&pin, &STANDARD.encode([3u8; 32])),
            cfg.clone(),
            dev.clone()
        )
        .is_err());
        dev.remote_port = 22;
        assert!(resolve(&data, cfg, dev).is_err());
    }

    #[test]
    fn missing_or_ambiguous_target_is_refused() {
        let mut cfg = AppConfig::default();
        assert!(populate(&mut cfg, r#"{"devices":[]}"#).is_err());
        assert!(populate(&mut cfg, r#"{"devices":[{"peer_id":"1"},{"peer_id":"1"}]}"#).is_err());
        populate(&mut cfg, LEGACY).unwrap();
        let dev = cfg.devices[0].clone();
        assert!(resolve(r#"{"devices":[]}"#, cfg, dev).is_err());
    }
}
