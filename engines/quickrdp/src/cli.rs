use std::path::PathBuf;

use clap::Parser;

use crate::screens::{ScreenArg, parse_screen_arg};

/// QuickRDP：用 Rust 编写的极简 RDP 客户端（基于 IronRDP）。
///
/// 默认以窗口模式运行；指定 `--screenshot <PATH>` 时以无窗口模式运行，
/// 连接后保存一帧画面为 PNG 并退出。
#[derive(Debug, Clone, Parser)]
#[command(name = "quickrdp", version, about)]
pub struct Args {
    /// 目标主机名或 IP 地址。
    #[arg(value_name = "HOST", env = "RDP_HOSTNAME")]
    pub host: String,

    /// RDP 端口。
    #[arg(long, default_value_t = 3389, env = "RDP_PORT")]
    pub port: u16,

    /// 用户名。
    #[arg(short, long, env = "RDP_USERNAME")]
    pub username: String,

    /// 密码（也可通过环境变量 RDP_PASSWORD 传入，避免出现在命令行历史中）。
    #[arg(
        short,
        long,
        env = "RDP_PASSWORD",
        hide_env_values = true,
        value_name = "PASSWORD"
    )]
    pub password: String,

    /// Windows 域（可选）。
    #[arg(short, long, env = "RDP_DOMAIN")]
    pub domain: Option<String>,

    /// 远程桌面宽度（像素）；显式指定时覆盖自动探测，否则自动使用本机主显示器物理宽度。
    #[arg(long, value_parser = clap::value_parser!(u16).range(200..=7680))]
    pub width: Option<u16>,

    /// 远程桌面高度（像素）；显式指定时覆盖自动探测，否则自动使用本机主显示器物理高度。
    #[arg(long, value_parser = clap::value_parser!(u16).range(200..=4320))]
    pub height: Option<u16>,

    /// 虚拟屏规格，可重复指定或用逗号分隔：`WxH`、`WxH@SCALE`、`WxH@auto` 或 `auto`。
    /// - `auto`：本机主显示器物理分辨率 + 本机 Windows 缩放比例；
    /// - `WxH@auto`：分辨率手动指定，缩放比例取本机 Windows 缩放；
    /// - 不指定 `--screen`（且未指定 `--width/--height`）时自动按本机主显示器生成单虚拟屏。
    ///
    /// 多个虚拟屏按从左到右横向排列，作为远程多显示器上报；窗口内通过顶部标签栏或
    /// Ctrl+Alt+1..9 / Ctrl+Alt+←→ / Ctrl+Alt+PageUp/PageDown 切换显示。
    #[arg(
        long = "screen",
        value_name = "WxH[@SCALE|@auto]|auto",
        value_parser = parse_screen_arg,
        value_delimiter = ',',
        action = clap::ArgAction::Append
    )]
    pub screen: Vec<ScreenArg>,

    /// 启动时直接进入无边框全屏；运行中按 F11 可在全屏/窗口间切换（F11 由本机处理，不发送给远端）。
    #[arg(long)]
    pub fullscreen: bool,

    /// 禁用 EGFX 图形管线（AVC/H.264 硬件解码），回退到传统位图通道。
    #[arg(long)]
    pub no_egfx: bool,

    /// 禁用剪贴板同步（默认启用：文本/图片/文件双向同步）。
    #[arg(long)]
    pub no_clipboard: bool,

    /// 禁用远程音频播放（默认启用）。
    #[arg(long)]
    pub no_audio: bool,

    /// 保留远端菜单动画和整窗拖动。
    #[arg(long)]
    pub keep_animations: bool,

    /// 每秒输出一次界面绘制帧率日志（用于验证高帧率）。
    #[arg(long)]
    pub stats: bool,

    /// 严格校验服务器 TLS 证书（默认接受自签名证书，适合实验/测试环境）。
    #[arg(long)]
    pub strict_cert: bool,

    /// 无窗口模式：连接后把画面保存为 PNG 并退出。
    #[arg(long, value_name = "PATH")]
    pub screenshot: Option<PathBuf>,

    /// 无窗口模式下等待首帧的超时时间（秒）。
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(1..))]
    pub first_frame_timeout_secs: u64,

    /// 无窗口模式下收到首帧后继续等待的时长（秒），用于等桌面绘制稳定。
    #[arg(long, default_value_t = 2)]
    pub grace_secs: u64,

    /// 日志过滤级别（tracing EnvFilter 语法），也可用环境变量 QUICKRDP_LOG 指定。
    #[arg(long, env = "QUICKRDP_LOG", default_value = "info")]
    pub log: String,
}
