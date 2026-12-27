//! RDP 连接建立：连接配置、TCP/TLS 传输、以及完整的连接握手序列（协议协商 + NLA/CredSSP + 能力交换）。

use core::time::Duration;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::sync::Arc;

use anyhow::Context as _;
use ironrdp::connector::{
    self, AudioPlaybackMode, ClientConnector, ConnectionOutcome, ConnectionResult, Credentials,
    State as _,
};
use ironrdp::pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp::pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp::pdu::rdp::client_info::{CompressionType, PerformanceFlags, TimezoneInfo};
use ironrdp_blocking::Framed;
use ironrdp_tls::CertificateValidation;
use sspi::network_client::reqwest_network_client::ReqwestNetworkClient;
use tokio_rustls::rustls;
use tracing::{debug, info, warn};

use crate::cli::Args;
use crate::screens::{ScreenLayout, ScreenSpec};

mod failure;
pub use failure::NetworkFailure;

#[cfg(windows)]
mod socket;
#[cfg(windows)]
pub use socket::SessionSocket;
#[cfg(not(windows))]
pub type SessionSocket = TcpStream;

/// TCP 建连超时时间。
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 连接序列阶段单次读取的超时时间（握手、NLA 认证、能力交换）。
const CONNECT_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// 建立 RDP 连接所需的参数。
#[derive(Debug, Clone)]
pub struct ConnectionOptions {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub domain: Option<String>,
    pub desktop_width: u16,
    pub desktop_height: u16,
    pub strict_cert: bool,
    /// 虚拟屏列表（来自 `--screen`）；为空时按 `desktop_width x desktop_height` 单屏处理。
    pub screens: Vec<ScreenSpec>,
    /// 是否请求 EGFX 图形管线（H.264/AVC444 硬件解码）。
    pub enable_egfx: bool,
    /// 是否启用远程音频播放（RDPSND 静态通道与 AUDIO_PLAYBACK_DVC 动态通道）。
    pub enable_audio: bool,
    pub keep_animations: bool,
}

impl ConnectionOptions {
    pub fn from_args(args: &Args) -> anyhow::Result<Self> {
        let local = crate::display::local_primary_spec();
        let (desktop_width, desktop_height, screens) =
            crate::screens::resolve_cli_screens(&args.screen, args.width, args.height, local)?;
        if screens.len() == 1 && args.screen.is_empty() {
            let spec = screens[0];
            info!(
                width = spec.width,
                height = spec.height,
                scale = spec.scale,
                "自动匹配本机主显示器分辨率与缩放比例"
            );
        } else if !screens.is_empty() {
            let labels = screens
                .iter()
                .map(ScreenSpec::label)
                .collect::<Vec<_>>()
                .join(", ");
            info!(screens = %labels, "使用虚拟屏配置");
        }
        Ok(Self {
            host: args.host.clone(),
            port: args.port,
            username: args.username.clone(),
            password: args.password.clone(),
            domain: args.domain.clone(),
            desktop_width,
            desktop_height,
            strict_cert: args.strict_cert,
            screens,
            enable_egfx: !args.no_egfx,
            enable_audio: !args.no_audio,
            keep_animations: args.keep_animations,
        })
    }
}

/// RDP 传输流：标准 RDP 安全层（明文 TCP）或 TLS 升级后的流。
pub enum RdpStream {
    Plain(SessionSocket),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, SessionSocket>>),
}

impl RdpStream {
    /// 设置会话每轮最多等待数据的时间。
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.set_read_timeout(timeout),
            Self::Tls(stream) => stream.get_ref().set_read_timeout(timeout),
        }
    }
}

impl Read for RdpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for RdpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

/// 带 PDU 帧解析的 RDP 传输流。
pub type RdpFramed = Framed<RdpStream>;

/// 连接到 RDP 服务器并完成整个连接序列，返回协商结果和已建立会话的传输流。
///
/// `configure` 在连接器创建后、X.224 协商开始前调用，用于附加可选通道（EGFX、音频、剪贴板等）。
pub fn connect(
    options: &ConnectionOptions,
    configure: impl FnOnce(&mut ClientConnector) -> anyhow::Result<()>,
) -> anyhow::Result<(ConnectionResult, RdpFramed)> {
    let layout = ScreenLayout::from_options(options).context("计算虚拟屏布局失败")?;

    let server_addr = (options.host.as_str(), options.port)
        .to_socket_addrs()
        .with_context(|| format!("解析服务器地址 {}:{} 失败", options.host, options.port))?
        .next()
        .with_context(|| format!("找不到地址 {}:{}", options.host, options.port))?;

    info!(%server_addr, "解析到服务器地址");

    let tcp_stream = TcpStream::connect_timeout(&server_addr, TCP_CONNECT_TIMEOUT)
        .inspect_err(|e| crate::health::fault("dial", Some(e)))
        .map_err(NetworkFailure::dial)
        .with_context(|| format!("TCP 连接 {server_addr} 失败"))?;
    tcp_stream
        .set_nodelay(true)
        .context("设置 TCP_NODELAY 失败")?;
    tcp_stream
        .set_read_timeout(Some(CONNECT_READ_TIMEOUT))
        .context("设置连接阶段读取超时失败")?;
    let client_addr = tcp_stream.local_addr().context("获取本地套接字地址失败")?;

    let mut framed = Framed::new(tcp_stream);
    let mut connector = ClientConnector::new(build_connector_config(options, &layout), client_addr);
    configure(&mut connector).context("装配 RDP 通道失败")?;

    let should_upgrade = ironrdp_blocking::connect_begin(&mut framed, &mut connector)
        .map_err(NetworkFailure::dial)
        .inspect_err(|e| crate::health::fault("x224", e.root_cause().downcast_ref()))
        .context("RDP 连接初始化（X.224 协商）失败")?;
    let initial_stream = framed.into_inner_no_leftover();

    let connector::ClientConnectorState::EnhancedSecurityUpgrade { selected_protocol } =
        &connector.state
    else {
        anyhow::bail!(
            "协议协商后预期进入安全升级阶段，实际状态为 {}",
            connector.state.name()
        );
    };

    let (stream, server_public_key) = if selected_protocol.is_standard_rdp_security() {
        anyhow::ensure!(!crate::sidecar::enabled(), "QuickDesk 需要加密连接");
        debug!("协商结果为标准 RDP 安全层，跳过 TLS");
        (
            RdpStream::Plain(SessionSocket::from(initial_stream)),
            Vec::new(),
        )
    } else {
        debug!(?selected_protocol, "开始 TLS 升级");
        let (tls_stream, server_public_key) =
            tls_upgrade(initial_stream, &options.host, options.strict_cert)
                .inspect_err(|e| crate::health::fault("tls", e.root_cause().downcast_ref()))
                .context("TLS 握手失败")?;
        (RdpStream::Tls(Box::new(tls_stream)), server_public_key)
    };

    let upgraded = ironrdp_blocking::mark_as_upgraded(should_upgrade, &mut connector);
    let mut framed = Framed::new(stream);
    let mut network_client = ReqwestNetworkClient;

    let connection_result = ironrdp_blocking::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut network_client,
        options.host.clone().into(),
        server_public_key,
        None,
    )
    .and_then(ConnectionOutcome::into_connected)
    .map_err(anyhow::Error::from)
    .inspect_err(|e| crate::health::fault("handshake", e.root_cause().downcast_ref()))
    .context("完成 RDP 连接序列失败")?;

    Ok((connection_result, framed))
}

#[expect(
    deprecated,
    reason = "connector::Config 字面量必须列出全部字段，包括已弃用字段"
)]
fn build_connector_config(options: &ConnectionOptions, layout: &ScreenLayout) -> connector::Config {
    let audio_playback = options.enable_audio;
    let mut config = connector::Config {
        credentials: Credentials::UsernamePassword {
            username: options.username.clone(),
            password: options.password.clone(),
        },
        domain: options.domain.clone(),
        enable_tls: false,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0,
        keyboard_functional_keys_count: 12,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: connector::DesktopSize {
            width: options.desktop_width,
            height: options.desktop_height,
        },
        monitor_layout: None,
        bitmap: None,
        client_build: 0,
        client_name: "quickrdp".to_owned(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),

        #[cfg(windows)]
        platform: MajorPlatformType::WINDOWS,
        #[cfg(target_os = "macos")]
        platform: MajorPlatformType::MACINTOSH,
        #[cfg(target_os = "ios")]
        platform: MajorPlatformType::IOS,
        #[cfg(target_os = "linux")]
        platform: MajorPlatformType::UNIX,
        #[cfg(target_os = "android")]
        platform: MajorPlatformType::ANDROID,
        #[cfg(any(
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        platform: MajorPlatformType::UNIX,

        // 由服务端下发光标位图（PointerBitmap 等输出），客户端用本地自定义光标渲染。
        enable_server_pointer: true,
        request_data: None,
        autologon: false,
        enable_audio_playback: audio_playback,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: audio_playback.then_some(AudioPlaybackMode::Client),
        compression_type: Some(CompressionType::Rdp61),
        // 由服务端下发光标位图/形状（PointerBitmap/PointerDefault/PointerHidden 输出），
        // 客户端用本地操作系统光标渲染，移动零延迟且不占用画面带宽。
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: options.enable_egfx,
        rdp_version: ironrdp::pdu::gcc::RdpVersion::V5_PLUS,
        performance_flags: performance_flags(options.keep_animations),
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp::pdu::rdp::capability_sets::RailSupportLevel::empty(),
    };

    // 虚拟屏布局：桌面尺寸、DPI 缩放与多显示器数据。
    layout.apply_to_config(&mut config);
    config
}

fn performance_flags(keep_animations: bool) -> PerformanceFlags {
    let defaults = PerformanceFlags::default();
    if keep_animations {
        defaults.difference(
            PerformanceFlags::DISABLE_FULLWINDOWDRAG | PerformanceFlags::DISABLE_MENUANIMATIONS,
        )
    } else {
        defaults
    }
}

#[test]
fn keeping_animations_removes_only_the_menu_and_drag_restrictions() {
    let disabled =
        PerformanceFlags::DISABLE_FULLWINDOWDRAG | PerformanceFlags::DISABLE_MENUANIMATIONS;
    assert!(performance_flags(false).contains(disabled));
    assert!(!performance_flags(true).intersects(disabled));
    assert_eq!(performance_flags(true) | disabled, performance_flags(false));
}

/// 在已协商好的 TCP 流上完成 TLS 握手，并提取服务器证书公钥（CredSSP 绑定用）。
fn tls_upgrade(
    stream: TcpStream,
    server_name: &str,
    strict_cert: bool,
) -> anyhow::Result<(
    rustls::StreamOwned<rustls::ClientConnection, SessionSocket>,
    Vec<u8>,
)> {
    let bundled_trust = std::env::var_os("QUICKDESK_RDP_ENDPOINT").is_some()
        && std::env::var_os("QUICKDESK_RDP_TRUST_DIR").is_some();
    let config = Arc::new(if crate::sidecar::enabled() || bundled_trust {
        crate::trust::tls::config()?
    } else {
        let validation = if strict_cert {
            CertificateValidation::Strict
        } else {
            warn!("独立实验模式未启用证书校验");
            CertificateValidation::DangerouslyAcceptInvalidCertificate
        };
        ironrdp_tls::rustls_client_config(validation, server_name, None)
            .context("构建 TLS 配置失败")?
    });
    let server_name = server_name
        .to_owned()
        .try_into()
        .context("无效的服务器名称")?;
    let client =
        rustls::ClientConnection::new(config, server_name).context("创建 TLS 客户端失败")?;
    let mut tls_stream = rustls::StreamOwned::new(client, SessionSocket::from(stream));

    // 驱动 TLS 握手直至完成，这样对端证书才可读取。
    tls_stream.flush().context("TLS 握手失败")?;

    let cert = tls_stream
        .conn
        .peer_certificates()
        .and_then(|certificates| certificates.first())
        .context("服务器未提供 TLS 证书")?;
    let server_public_key = extract_server_public_key(cert).context("解析服务器证书公钥失败")?;

    Ok((tls_stream, server_public_key))
}

fn extract_server_public_key(cert_der: &[u8]) -> anyhow::Result<Vec<u8>> {
    use x509_cert::der::Decode as _;

    let cert = x509_cert::Certificate::from_der(cert_der).context("解析 X.509 证书失败")?;
    let public_key = cert
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key
        .as_bytes()
        .context("证书公钥 BIT STRING 未对齐")?;
    Ok(public_key.to_owned())
}
