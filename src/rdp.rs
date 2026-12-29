//! RDP 客户端选择、参数和一次性凭据。隧道配对口令不用于 Windows 登录。
#[cfg(windows)]
pub(crate) mod credentials;
mod live;
mod process;
mod recovery;
mod session;
mod telemetry;
#[cfg(test)]
mod tests;

use crate::config::{AppConfig, DeviceConfig};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

pub use session::Session;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    #[default]
    Mstsc,
    QuickRdp,
}

// Never put an invocation into shared application state or a serialized config.
#[derive(Deserialize)]
pub struct Login {
    client: Client,
    #[serde(default)]
    clipboard: bool,
    #[serde(default)]
    username: String,
    #[serde(default)]
    domain: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    remember_password: bool,
    #[serde(default)]
    use_saved_password: bool,
}

impl Drop for Login {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.password.zeroize();
    }
}

pub fn normalize(device: &mut DeviceConfig) -> Result<()> {
    device.rdp_username = device.rdp_username.trim().to_owned();
    device.rdp_domain = device.rdp_domain.trim().to_owned();
    let quickview = device.mode == "quickview";
    if quickview {
        let lan_mac = device.auth_mode == "lan" && device.os == "macos" && device.remote_port == 22;
        let relay_qv = device.auth_mode == "trusted_key"
            && (device.os == "macos" || device.os == "windows" || device.os == "linux");
        ensure!(
            crate::edition::QUICKVIEW && (lan_mac || relay_qv),
            "QuickView 需要支持该组件的 Windows 版本和 macOS/Windows/Linux 目标"
        );
        if device.auth_mode == "lan" {
            device.rdp_username.clear();
            device.rdp_domain.clear();
        }
    } else if device.mode == "rdp"
        && device.auth_mode != "lan"
        && device.remote_host == crate::protocol::host::MAC_HOST
    {
        device.remote_host = "127.0.0.1".to_string();
        if device.remote_port == 0 {
            device.remote_port = 3389;
        }
    }
    if device.auth_mode != "lan" {
        return Ok(());
    }
    ensure!(device.mode == "rdp" || quickview, "不支持该局域网连接类型");
    let address: Ipv4Addr = device
        .peer_id
        .trim()
        .parse()
        .context("请填写局域网 IPv4 地址")?;
    ensure!(address.is_private(), "仅支持局域网私有 IPv4 地址");
    ensure!((1..=65535).contains(&device.remote_port), "无效的 RDP 端口");
    device.peer_id = address.to_string();
    device.local_port = 0;
    device.remote_host.clear();
    device.password.clear();
    device.peer_pk_b64.clear();
    device.custom_cmd.clear();
    device.force_relay = false;
    Ok(())
}

impl Login {
    #[cfg(windows)]
    pub(crate) fn matches_desktop(&self, user: &str, domain: &str) -> bool {
        self.client == Client::QuickRdp
            && self.username.eq_ignore_ascii_case(user)
            && self.domain.eq_ignore_ascii_case(domain)
    }

    fn resolve(device: &DeviceConfig, once: Option<Self>) -> Result<Self> {
        let mut login = once.unwrap_or_else(|| Self {
            client: device.rdp_client,
            clipboard: false,
            username: device.rdp_username.clone(),
            domain: device.rdp_domain.clone(),
            password: String::new(),
            remember_password: false,
            use_saved_password: false,
        });
        if login.client == Client::Mstsc {
            login.password.clear();
            return Ok(login);
        }
        login.username = login.username.trim().to_owned();
        login.domain = login.domain.trim().to_owned();
        if login.use_saved_password {
            #[cfg(windows)]
            {
                let saved = credentials::read(device)
                    .ok()
                    .flatten()
                    .filter(|saved| {
                        saved.username == login.username && saved.domain == login.domain
                    })
                    .context("保存的登录信息不可用，请重新输入密码")?;
                use zeroize::Zeroize;
                login.password.zeroize();
                login.password.clone_from(&saved.password);
                login.remember_password = false;
            }
            #[cfg(not(windows))]
            bail!("请手动输入远程登录密码");
        }
        ensure!(!login.username.is_empty(), "请输入远程登录用户名");
        ensure!(
            !login.password.is_empty()
                && login.password.len() <= 4096
                && !login.password.contains(['\0', '\r', '\n']),
            "请输入有效的远程登录密码"
        );
        ensure!(
            !login.username.contains('\0') && !login.domain.contains('\0'),
            "用户名或域包含无效字符"
        );
        ensure!(
            device.rdp_preset != "multimon",
            "使用全部本地显示器时请选择系统远程桌面"
        );
        Ok(login)
    }
}

struct Display {
    size: Option<(u32, u32)>,
    screens: u8,
    fullscreen: bool,
}
impl Display {
    fn resolve(d: &DeviceConfig) -> Self {
        let dual = match d.rdp_preset.as_str() {
            "dual_1080p_window" => Some((1920, 1080)),
            "dual_2k_window" => Some((2560, 1440)),
            _ => None,
        };
        if dual.is_some() {
            return Self {
                size: dual,
                screens: 2,
                fullscreen: false,
            };
        }
        let (size, fullscreen) = match d.rdp_preset.as_str() {
            "4k_fullscreen" => (Some((3840, 2160)), true),
            "2k_fullscreen" | "2k_window" => {
                (Some((2560, 1440)), d.rdp_preset.ends_with("_fullscreen"))
            }
            "1080p_fullscreen" | "1080p_window" => {
                (Some((1920, 1080)), d.rdp_preset.ends_with("_fullscreen"))
            }
            "custom" => (
                (d.rdp_width >= 640 && d.rdp_height >= 480).then_some((d.rdp_width, d.rdp_height)),
                d.rdp_fullscreen,
            ),
            _ => (None, true),
        };
        Self {
            size,
            screens: 1,
            fullscreen,
        }
    }
}

fn mstsc_args(host: &str, port: u16, device: &DeviceConfig) -> Vec<String> {
    let mut args = vec![format!("/v:{host}:{port}")];
    let display = Display::resolve(device);
    if device.rdp_preset == "multimon" || display.screens > 1 {
        args.push("/multimon".into());
        return args;
    }
    if let Some((w, h)) = display.size {
        args.extend([format!("/w:{w}"), format!("/h:{h}")]);
    }
    if display.fullscreen {
        args.push("/f".into());
    }
    args
}

fn quickrdp_args(
    host: &str,
    port: u16,
    device: &DeviceConfig,
    login: &Login,
    cfg: &AppConfig,
) -> Result<Vec<String>> {
    let mut args = vec![
        host.into(),
        format!("--port={port}"),
        format!("--username={}", login.username),
        "--log=warn".into(),
    ];
    if !login.domain.is_empty() {
        args.push(format!("--domain={}", login.domain));
    }
    let display = Display::resolve(device);
    if let Some((w, h)) = display.size {
        ensure!(
            w <= 7680 && h <= 4320,
            "QuickRDP 分辨率不能超过 7680 × 4320"
        );
        for _ in 0..display.screens {
            args.push(format!("--screen={w}x{h}@auto"));
        }
    } else if device.rdp_preset == "custom" {
        bail!("QuickRDP 自定义分辨率至少为 640 × 480");
    }
    if display.fullscreen {
        args.push("--fullscreen".into());
    }
    let share = if crate::edition::DEV {
        login.clipboard
    } else {
        cfg.rdp_redirect_clipboard
    };
    if !share {
        args.push("--no-clipboard".into());
    }
    if cfg.rdp_audio_mode != 0 {
        args.push("--no-audio".into());
    }
    if cfg.rdp_keep_animations {
        args.push("--keep-animations".into());
    }
    Ok(args)
}
