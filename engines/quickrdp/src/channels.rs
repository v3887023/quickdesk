//! 可选通道装配：把 EGFX（DRDYNVC 动态通道）、音频（RDPSND 静态通道 + 动态通道）与剪贴板（CLIPRDR 静态通道）
//! 注册到 RDP 连接器上。

use ironrdp::cliprdr::backend::CliprdrBackendFactory;
use ironrdp::connector::ClientConnector;
use ironrdp::displaycontrol::client::DisplayControlClient;
use ironrdp::dvc::DrdynvcClient;
use ironrdp::rdpdr::{NoopRdpdrBackend, Rdpdr};

use crate::audio::{self, AudioPlayback};
use crate::clipboard;
use crate::connection::ConnectionOptions;
use crate::egfx;

/// 本次连接需要装配的可选通道与后端。
pub struct ChannelAttachments {
    /// 剪贴板后端工厂（仅在启用剪贴板时提供）。
    pub clipboard_factory: Option<Box<dyn CliprdrBackendFactory + Send>>,
    /// 音频播放后端（仅在启用音频时提供）。
    pub playback: Option<AudioPlayback>,
}

impl ChannelAttachments {
    /// 只装配默认通道（按 `options` 启用 EGFX），不含剪贴板与音频；用于截图与基础测试。
    pub fn basic() -> Self {
        Self {
            clipboard_factory: None,
            playback: None,
        }
    }
}

/// 按 `options` 与 `attachments` 注册 DRDYNVC、EGFX、RDPSND 与 CLIPRDR 通道。
///
/// 需要在 `ironrdp_blocking::connect_begin` 之前、连接器刚创建后调用。
pub fn attach(
    connector: &mut ClientConnector,
    options: &ConnectionOptions,
    attachments: ChannelAttachments,
) -> anyhow::Result<()> {
    // 显示控制独立于音视频通道，位图路径也允许发起布局请求。
    let mut drdynvc =
        DrdynvcClient::new().with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));

    if options.enable_egfx {
        drdynvc = drdynvc.with_dynamic_channel(egfx::build_client());
    }

    if options.enable_audio
        && let Some(playback) = &attachments.playback
    {
        drdynvc = audio::attach_dvc(drdynvc, playback);
        connector.attach_static_channel(audio::build_static(playback));
        // [MS-RDPEA] 附录 A：Windows 服务端只有在客户端宣告了 RDPDR 静态通道时才会发起
        // RDPSND / AUDIO_PLAYBACK_DVC 音频重定向。这里挂一个不重定向任何设备的占位后端。
        connector.attach_static_channel(Rdpdr::new(
            Box::new(NoopRdpdrBackend),
            "quickrdp".to_owned(),
        ));
    }

    connector.attach_static_channel(drdynvc);

    if let Some(factory) = &attachments.clipboard_factory {
        connector.attach_static_channel(clipboard::build_client(factory.as_ref()));
    }

    Ok(())
}
