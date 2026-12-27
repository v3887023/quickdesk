//! 虚拟屏布局：命令行 `--screen` 参数解析、多虚拟屏坐标计算，以及写入 RDP 连接配置
//!（Client Core Data 的 DPI 缩放、Client Monitor Data 与 Client Monitor Extended Data）。
//! 支持 `auto` / `@auto`，按本机主显示器物理分辨率与 Windows 缩放比例自动生成规格。

use anyhow::Context as _;
use ironrdp::connector::{self, DesktopSize};
use ironrdp::pdu::gcc::{
    self, ClientMonitorData, ClientMonitorExtendedData, ExtendedMonitorInfo, Monitor, MonitorFlags,
    MonitorOrientation,
};

/// 最多支持的虚拟屏数量（与 MS-RDPBCGR 的显示器数量上限一致）。
pub const MAX_SCREENS: usize = 16;

/// 单个虚拟屏规格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSpec {
    pub width: u16,
    pub height: u16,
    /// DPI 缩放百分比（100 表示 100%）。
    pub scale: u32,
}

impl ScreenSpec {
    pub const DEFAULT_SCALE: u32 = 100;

    /// 人类可读的规格标签，例如 `1920x1080@150%`。
    pub fn label(&self) -> String {
        if self.scale == Self::DEFAULT_SCALE {
            format!("{}x{}", self.width, self.height)
        } else {
            format!("{}x{}@{}%", self.width, self.height, self.scale)
        }
    }
}

/// 解析 `--screen` 参数：`WxH` 或 `WxH@SCALE`（SCALE 可带 `%`，范围 100..=500）。
pub fn parse_screen_spec(input: &str) -> Result<ScreenSpec, String> {
    let trimmed = input.trim();
    let (size_part, scale_part) = split_screen_size(input, trimmed)?;
    let (width, height) = parse_screen_size(input, size_part)?;
    let scale = match scale_part {
        None => ScreenSpec::DEFAULT_SCALE,
        Some(raw) => parse_scale(raw)?,
    };
    Ok(ScreenSpec {
        width,
        height,
        scale,
    })
}

/// 命令行 `--screen` 的原始参数值（`auto`、`WxH`、`WxH@SCALE`、`WxH@auto`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenArg {
    /// `auto`：本机主显示器物理分辨率 + 本机 Windows 缩放比例。
    Auto,
    /// 手动指定分辨率，缩放可固定或取本机缩放（`@auto`）。
    Spec {
        width: u16,
        height: u16,
        scale: ScaleArg,
    },
}

/// `--screen` 的缩放部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleArg {
    Fixed(u32),
    Auto,
}

/// 解析 `--screen` 命令行值（在 `parse_screen_spec` 基础上支持 `auto` 与 `@auto`）。
pub fn parse_screen_arg(input: &str) -> Result<ScreenArg, String> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return Ok(ScreenArg::Auto);
    }
    let (size_part, scale_part) = split_screen_size(input, trimmed)?;
    let (width, height) = parse_screen_size(input, size_part)?;
    let scale = match scale_part {
        None => ScaleArg::Fixed(ScreenSpec::DEFAULT_SCALE),
        Some(raw)
            if raw
                .trim()
                .trim_end_matches('%')
                .eq_ignore_ascii_case("auto") =>
        {
            ScaleArg::Auto
        }
        Some(raw) => ScaleArg::Fixed(parse_scale(raw)?),
    };
    Ok(ScreenArg::Spec {
        width,
        height,
        scale,
    })
}

impl ScreenArg {
    /// 结合探测到的本机主屏规格解析为最终虚拟屏规格。
    pub fn resolve(self, local: Option<ScreenSpec>) -> Result<ScreenSpec, String> {
        match self {
            ScreenArg::Auto => local.ok_or_else(|| {
                "无法获取本机显示器信息，无法使用 auto，请改用 WxH[@SCALE] 指定虚拟屏".to_owned()
            }),
            ScreenArg::Spec {
                width,
                height,
                scale,
            } => {
                let scale = match scale {
                    ScaleArg::Fixed(scale) => scale,
                    ScaleArg::Auto => local.map(|spec| spec.scale).ok_or_else(|| {
                        "无法获取本机显示缩放比例，无法使用 @auto，请显式指定 @SCALE".to_owned()
                    })?,
                };
                Ok(ScreenSpec {
                    width,
                    height,
                    scale,
                })
            }
        }
    }
}

/// 根据 `--screen`/`--width`/`--height` 与探测到的本机主屏规格解析最终虚拟屏配置。
///
/// 返回 `(desktop_width, desktop_height, screens)`；`screens` 为空表示沿用旧式单屏
/// （不发送 DPI 缩放与显示器扩展字段）。
pub fn resolve_cli_screens(
    screen_args: &[ScreenArg],
    width: Option<u16>,
    height: Option<u16>,
    local: Option<ScreenSpec>,
) -> anyhow::Result<(u16, u16, Vec<ScreenSpec>)> {
    if screen_args.is_empty() {
        if width.is_none()
            && height.is_none()
            && let Some(spec) = local
        {
            return Ok((spec.width, spec.height, vec![spec]));
        }
        return Ok((width.unwrap_or(1280), height.unwrap_or(800), Vec::new()));
    }
    let screens = screen_args
        .iter()
        .map(|arg| arg.resolve(local).map_err(anyhow::Error::msg))
        .collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(!screens.is_empty(), "至少需要一个虚拟屏");
    let primary = screens[0];
    Ok((primary.width, primary.height, screens))
}

fn split_screen_size<'a>(
    input: &str,
    trimmed: &'a str,
) -> Result<(&'a str, Option<&'a str>), String> {
    match trimmed.split_once('@') {
        Some((size, scale)) => Ok((size, Some(scale))),
        None => {
            if trimmed.is_empty() {
                return Err(format!("无效的屏幕规格 `{input}`"));
            }
            Ok((trimmed, None))
        }
    }
}

fn parse_screen_size(input: &str, size_part: &str) -> Result<(u16, u16), String> {
    let (width_part, height_part) = size_part.split_once(['x', 'X']).ok_or_else(|| {
        format!("无效的屏幕规格 `{input}`：应为 WxH 或 WxH@SCALE，例如 1920x1080@150")
    })?;
    let width: u16 = width_part
        .trim()
        .parse()
        .map_err(|_| format!("无效的屏幕宽度 `{width_part}`"))?;
    let height: u16 = height_part
        .trim()
        .parse()
        .map_err(|_| format!("无效的屏幕高度 `{height_part}`"))?;
    if !(200..=7680).contains(&width) {
        return Err(format!("屏幕宽度 {width} 超出范围 200..=7680"));
    }
    if !(200..=4320).contains(&height) {
        return Err(format!("屏幕高度 {height} 超出范围 200..=4320"));
    }
    Ok((width, height))
}

fn parse_scale(raw: &str) -> Result<u32, String> {
    let raw = raw.trim().trim_end_matches('%');
    let scale: u32 = raw
        .parse()
        .map_err(|_| format!("无效的缩放比例 `{raw}`（应为 100..=500 的整数）"))?;
    if !(100..=500).contains(&scale) {
        return Err(format!("缩放比例 {scale} 超出范围 100..=500"));
    }
    Ok(scale)
}

/// 一个虚拟屏在远程桌面整体画面中的位置与尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenBounds {
    pub x: u32,
    pub y: u32,
    pub width: u16,
    pub height: u16,
}

/// 全部虚拟屏的布局：屏幕按从左到右横向排列，拼接后的整体作为远程桌面（多显示器）。
#[derive(Debug, Clone)]
pub struct ScreenLayout {
    screens: Vec<ScreenSpec>,
    origins: Vec<(u32, u32)>,
    total_width: u16,
    total_height: u16,
    /// 是否由 `--screen` 显式指定（决定是否向服务端发送 DPI 缩放与多屏扩展字段）。
    explicit: bool,
}

impl ScreenLayout {
    /// 未指定 `--screen` 时的单屏布局：沿用 `--width/--height`，不发送任何缩放扩展字段。
    pub fn single(width: u16, height: u16) -> Self {
        Self {
            screens: vec![ScreenSpec {
                width,
                height,
                scale: ScreenSpec::DEFAULT_SCALE,
            }],
            origins: vec![(0, 0)],
            total_width: width,
            total_height: height,
            explicit: false,
        }
    }

    /// 从 `--screen` 参数列表构建布局。
    pub fn from_specs(specs: &[ScreenSpec]) -> anyhow::Result<Self> {
        anyhow::ensure!(!specs.is_empty(), "至少需要一个虚拟屏");
        anyhow::ensure!(
            specs.len() <= MAX_SCREENS,
            "虚拟屏数量 {} 超过上限 {MAX_SCREENS}",
            specs.len()
        );

        let mut origins = Vec::with_capacity(specs.len());
        let mut total_width: u32 = 0;
        let mut total_height: u32 = 0;
        for spec in specs {
            origins.push((total_width, 0));
            total_width += u32::from(spec.width);
            total_height = total_height.max(u32::from(spec.height));
        }

        let total_width =
            u16::try_from(total_width).context("虚拟屏总宽度超出 RDP 桌面尺寸上限 (65535 像素)")?;
        let total_height =
            u16::try_from(total_height).context("虚拟屏高度超出 RDP 桌面尺寸上限 (65535 像素)")?;
        anyhow::ensure!(
            u64::from(total_width) * u64::from(total_height) <= 64 * 1024 * 1024,
            "虚拟屏拼接后的桌面像素总数过大（{total_width}x{total_height}）"
        );

        Ok(Self {
            screens: specs.to_vec(),
            origins,
            total_width,
            total_height,
            explicit: true,
        })
    }

    /// 根据连接参数构建布局：有 `--screen` 用其列表，否则退回 `--width/--height` 单屏。
    pub fn from_options(options: &crate::connection::ConnectionOptions) -> anyhow::Result<Self> {
        if options.screens.is_empty() {
            Ok(Self::single(options.desktop_width, options.desktop_height))
        } else {
            Self::from_specs(&options.screens)
        }
    }

    pub fn screens(&self) -> &[ScreenSpec] {
        &self.screens
    }

    pub fn len(&self) -> usize {
        self.screens.len()
    }

    pub fn is_empty(&self) -> bool {
        self.screens.is_empty()
    }

    /// 是否由 `--screen` 显式指定。
    pub fn explicit(&self) -> bool {
        self.explicit
    }

    /// 第 `index` 个虚拟屏在远程桌面中的位置与尺寸。
    pub fn bounds(&self, index: usize) -> ScreenBounds {
        let spec = self.screens[index];
        let (x, y) = self.origins[index];
        ScreenBounds {
            x,
            y,
            width: spec.width,
            height: spec.height,
        }
    }

    /// 远程桌面整体尺寸（多屏拼接后的包围盒）。
    pub fn desktop_size(&self) -> (u16, u16) {
        (self.total_width, self.total_height)
    }

    /// 把布局写入连接器配置：桌面尺寸、DPI 缩放、多显示器布局与扩展显示器信息。
    pub fn apply_to_config(&self, config: &mut connector::Config) {
        config.desktop_size = DesktopSize {
            width: self.total_width,
            height: self.total_height,
        };
        if !self.explicit {
            // 单屏默认模式：保持与 mstsc 默认一致的 100% 缩放，不发送扩展字段。
            return;
        }

        let primary = self.screens[0];
        config.desktop_scale_factor = primary.scale;
        // 与 IronRDP 官方 viewer 保持一致：只设置 desktopScaleFactor，deviceScaleFactor 留空
        //（连接器会填 100；该字段按协议只允许 100/140/180，填其它值服务端会忽略整个缩放请求）。
        config.device_scale_factor = None;
        config.desktop_physical_size = Some(physical_size_mm(primary));
        config.desktop_orientation = Some(MonitorOrientation::Landscape);

        if self.screens.len() > 1 {
            let monitors = self
                .screens
                .iter()
                .enumerate()
                .map(|(index, spec)| {
                    let (x, y) = self.origins[index];
                    Monitor {
                        left: x as i32,
                        top: y as i32,
                        // TS_MONITOR_DEF 的右/下边界是包含式（[MS-RDPBCGR] 2.2.1.3.6.1）。
                        right: (x + u32::from(spec.width) - 1) as i32,
                        bottom: (y + u32::from(spec.height) - 1) as i32,
                        flags: if index == 0 {
                            MonitorFlags::PRIMARY
                        } else {
                            MonitorFlags::empty()
                        },
                    }
                })
                .collect();
            config.monitor_layout = Some(ClientMonitorData { monitors });
            config.monitor_extended_layout = Some(ClientMonitorExtendedData {
                extended_monitors_info: self
                    .screens
                    .iter()
                    .map(|spec| {
                        let (physical_width, physical_height) = physical_size_mm(*spec);
                        ExtendedMonitorInfo {
                            physical_width,
                            physical_height,
                            orientation: MonitorOrientation::Landscape,
                            desktop_scale_factor: spec.scale,
                            // 协议只允许 100/140/180（设备缩放），每屏 DPI 由 desktopScaleFactor 表达。
                            device_scale_factor: 100,
                        }
                    })
                    .collect(),
            });
        }
    }
}

/// 按 96 DPI = 100% 把像素尺寸换算成物理毫米（用于上报显示器物理尺寸）。
pub(crate) fn physical_size_mm(spec: ScreenSpec) -> (u32, u32) {
    let to_mm = |px: u16| -> u32 { (u32::from(px) * 2540 / (96 * spec.scale)).max(1) };
    (to_mm(spec.width), to_mm(spec.height))
}

// 确保 gcc 模块路径可用（便于阅读 monitor 结构的来源）。
#[allow(unused_imports)]
use gcc as _;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_screen_specs() {
        assert_eq!(
            parse_screen_spec("1920x1080@150").unwrap(),
            ScreenSpec {
                width: 1920,
                height: 1080,
                scale: 150
            }
        );
        assert_eq!(
            parse_screen_spec("1280X800@125%").unwrap(),
            ScreenSpec {
                width: 1280,
                height: 800,
                scale: 125
            }
        );
        assert_eq!(
            parse_screen_spec("1024x768").unwrap(),
            ScreenSpec {
                width: 1024,
                height: 768,
                scale: 100
            }
        );
        assert_eq!(
            parse_screen_spec("1024x768@125").unwrap().label(),
            "1024x768@125%"
        );
        assert_eq!(parse_screen_spec("1024x768").unwrap().label(), "1024x768");

        assert!(parse_screen_spec("1024").is_err());
        assert!(parse_screen_spec("100x768").is_err());
        assert!(parse_screen_spec("1024x768@50").is_err());
        assert!(parse_screen_spec("1024x768@600").is_err());
        assert!(parse_screen_spec("1024x768@abc").is_err());
        assert!(parse_screen_spec("1024x768@auto").is_err());
    }

    #[test]
    fn parses_auto_screen_args() {
        assert_eq!(parse_screen_arg("auto").unwrap(), ScreenArg::Auto);
        assert_eq!(parse_screen_arg("AUTO").unwrap(), ScreenArg::Auto);
        assert_eq!(
            parse_screen_arg("2560x1440@auto").unwrap(),
            ScreenArg::Spec {
                width: 2560,
                height: 1440,
                scale: ScaleArg::Auto
            }
        );
        assert_eq!(
            parse_screen_arg("2560x1440@AUTO%").unwrap(),
            ScreenArg::Spec {
                width: 2560,
                height: 1440,
                scale: ScaleArg::Auto
            }
        );
        assert_eq!(
            parse_screen_arg("2560x1440").unwrap(),
            ScreenArg::Spec {
                width: 2560,
                height: 1440,
                scale: ScaleArg::Fixed(100)
            }
        );
        assert_eq!(
            parse_screen_arg("2560x1440@150").unwrap(),
            ScreenArg::Spec {
                width: 2560,
                height: 1440,
                scale: ScaleArg::Fixed(150)
            }
        );
        assert!(parse_screen_arg("auto@150").is_err());
        assert!(parse_screen_arg("2560").is_err());
    }

    #[test]
    fn resolves_cli_screens_with_local_display() {
        let local = ScreenSpec {
            width: 2560,
            height: 1600,
            scale: 150,
        };
        // 什么都不传：自动使用本机主屏分辨率与缩放。
        let (w, h, screens) = resolve_cli_screens(&[], None, None, Some(local)).unwrap();
        assert_eq!((w, h), (2560, 1600));
        assert_eq!(screens, vec![local]);

        // 显式 --screen auto / @auto。
        let args = vec![
            parse_screen_arg("auto").unwrap(),
            parse_screen_arg("1920x1080@auto").unwrap(),
            parse_screen_arg("1280x800@100").unwrap(),
        ];
        let (_, _, screens) = resolve_cli_screens(&args, None, None, Some(local)).unwrap();
        assert_eq!(
            screens,
            vec![
                local,
                ScreenSpec {
                    width: 1920,
                    height: 1080,
                    scale: 150
                },
                ScreenSpec {
                    width: 1280,
                    height: 800,
                    scale: 100
                }
            ]
        );

        // 显式 --width/--height 优先于自动探测（兼容旧用法）。
        let (w, h, screens) =
            resolve_cli_screens(&[], Some(1920), Some(1080), Some(local)).unwrap();
        assert_eq!((w, h), (1920, 1080));
        assert!(screens.is_empty());

        // 探测不到本机显示器时回退默认 1280x800；auto 参数则报错。
        let (w, h, screens) = resolve_cli_screens(&[], None, None, None).unwrap();
        assert_eq!((w, h), (1280, 800));
        assert!(screens.is_empty());
        assert!(parse_screen_arg("auto").unwrap().resolve(None).is_err());
        assert!(
            parse_screen_arg("1920x1080@auto")
                .unwrap()
                .resolve(None)
                .is_err()
        );
    }

    #[test]
    fn lays_out_screens_horizontally() {
        let layout = ScreenLayout::from_specs(&[
            parse_screen_spec("1280x800@150").unwrap(),
            parse_screen_spec("1024x768@100").unwrap(),
        ])
        .unwrap();
        assert_eq!(layout.desktop_size(), (2304, 800));
        assert_eq!(
            layout.bounds(0),
            ScreenBounds {
                x: 0,
                y: 0,
                width: 1280,
                height: 800
            }
        );
        assert_eq!(
            layout.bounds(1),
            ScreenBounds {
                x: 1280,
                y: 0,
                width: 1024,
                height: 768
            }
        );
        assert!(layout.explicit());
    }

    #[test]
    fn rejects_empty_and_oversized_layouts() {
        assert!(ScreenLayout::from_specs(&[]).is_err());
        let many = vec![parse_screen_spec("1280x800").unwrap(); MAX_SCREENS + 1];
        assert!(ScreenLayout::from_specs(&many).is_err());
        // 16 × 7680 = 122880 > 65535，总宽度溢出 u16。
        let wide = vec![parse_screen_spec("7680x4320").unwrap(); 10];
        assert!(ScreenLayout::from_specs(&wide).is_err());
    }

    use ironrdp::connector::Credentials;

    #[expect(
        deprecated,
        reason = "connector::Config 字面量必须列出全部字段，包括已弃用字段"
    )]
    fn base_config() -> connector::Config {
        connector::Config {
            credentials: Credentials::UsernamePassword {
                username: String::new(),
                password: String::new(),
            },
            domain: None,
            enable_tls: false,
            enable_credssp: true,
            enable_standard_rdp_security: false,
            keyboard_type: gcc::KeyboardType::IBM_ENHANCED,
            keyboard_subtype: 0,
            keyboard_layout: 0,
            keyboard_functional_keys_count: 12,
            connection_type: gcc::ConnectionType::Lan,
            ime_file_name: String::new(),
            dig_product_id: String::new(),
            desktop_size: DesktopSize {
                width: 1280,
                height: 800,
            },
            monitor_layout: None,
            bitmap: None,
            client_build: 0,
            client_name: "test".to_owned(),
            client_dir: String::new(),
            platform: ironrdp::pdu::rdp::capability_sets::MajorPlatformType::WINDOWS,
            enable_server_pointer: true,
            request_data: None,
            autologon: false,
            enable_audio_playback: false,
            enable_audio_capture: false,
            redirect_multiple_audio_devices: false,
            audio_playback_mode: None,
            compression_type: None,
            pointer_software_rendering: true,
            multitransport_flags: None,
            support_dyn_vc_gfx_protocol: false,
            rdp_version: gcc::RdpVersion::V5_PLUS,
            performance_flags: Default::default(),
            desktop_scale_factor: 0,
            desktop_physical_size: None,
            desktop_orientation: None,
            device_scale_factor: None,
            monitor_extended_layout: None,
            relative_mouse_input: false,
            hardware_id: None,
            license_cache: None,
            timezone_info: Default::default(),
            dynamic_time_zone: None,
            alternate_shell: String::new(),
            work_dir: String::new(),
            remote_application_mode: false,
            rail_support_level: ironrdp::pdu::rdp::capability_sets::RailSupportLevel::empty(),
        }
    }

    #[test]
    fn applies_multi_screen_layout_to_connector_config() {
        let layout = ScreenLayout::from_specs(&[
            parse_screen_spec("1920x1080@150").unwrap(),
            parse_screen_spec("1280x1024@125").unwrap(),
        ])
        .unwrap();
        let mut config = base_config();
        layout.apply_to_config(&mut config);

        assert_eq!(config.desktop_size.width, 3200);
        assert_eq!(config.desktop_size.height, 1080);
        assert_eq!(config.desktop_scale_factor, 150);
        assert_eq!(config.device_scale_factor, None);
        // 1920x1080 @150%：96*1.5=144 DPI → 1920*25.4/144 ≈ 338mm。
        assert_eq!(config.desktop_physical_size, Some((338, 190)));

        let monitors = config.monitor_layout.as_ref().unwrap().monitors.clone();
        assert_eq!(monitors.len(), 2);
        assert_eq!((monitors[0].left, monitors[0].top), (0, 0));
        assert_eq!((monitors[0].right, monitors[0].bottom), (1919, 1079));
        assert_eq!(monitors[0].flags, MonitorFlags::PRIMARY);
        assert_eq!((monitors[1].left, monitors[1].top), (1920, 0));
        assert_eq!((monitors[1].right, monitors[1].bottom), (3199, 1023));
        assert_eq!(monitors[1].flags, MonitorFlags::empty());

        let extended = config
            .monitor_extended_layout
            .as_ref()
            .unwrap()
            .extended_monitors_info
            .clone();
        assert_eq!(extended.len(), 2);
        assert_eq!(extended[0].desktop_scale_factor, 150);
        assert_eq!(extended[0].device_scale_factor, 100);
        assert_eq!(extended[1].desktop_scale_factor, 125);
        assert_eq!(extended[1].device_scale_factor, 100);
        assert_eq!(extended[1].physical_width, 1280 * 2540 / (96 * 125));
    }

    #[test]
    fn single_explicit_screen_sets_scale_without_monitor_layout() {
        let layout =
            ScreenLayout::from_specs(&[parse_screen_spec("1600x900@125").unwrap()]).unwrap();
        let mut config = base_config();
        layout.apply_to_config(&mut config);
        assert_eq!(config.desktop_size.width, 1600);
        assert_eq!(config.desktop_scale_factor, 125);
        assert_eq!(config.device_scale_factor, None);
        assert!(config.monitor_layout.is_none());
        assert!(config.monitor_extended_layout.is_none());
    }

    #[test]
    fn default_single_layout_leaves_extended_fields_untouched() {
        let layout = ScreenLayout::single(1280, 800);
        let mut config = base_config();
        layout.apply_to_config(&mut config);
        assert_eq!(config.desktop_size.width, 1280);
        assert_eq!(config.desktop_scale_factor, 0);
        assert_eq!(config.device_scale_factor, None);
        assert!(config.monitor_layout.is_none());
    }
}
