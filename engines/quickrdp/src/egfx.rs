//! 图形管线（MS-RDPEGFX）：通过 DRDYNVC 的 `Microsoft::Windows::RDS::Graphics` 动态通道
//! 协商 AVC444/AVC420（H.264）与 ClearCodec 等编解码；Windows 上使用 Media Foundation 硬件解码。

use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::{DecoderFactory, H264Decoder};
use ironrdp_egfx::pdu::CapabilitySet;
use tracing::info;
#[cfg(windows)]
use tracing::warn;

/// 记录 EGFX 能力协商结果的处理器（其余回调使用默认空实现，画面由 `ActiveStage` 合成）。
struct LoggingHandler;

impl GraphicsPipelineHandler for LoggingHandler {
    fn on_capabilities_confirmed(&mut self, capabilities: &CapabilitySet) {
        info!(?capabilities, "EGFX 图形管线能力协商完成");
    }
}

/// 构建已配置 H.264 解码器的 EGFX 客户端（作为 DRDYNVC 的动态通道处理器）。
pub fn build_client() -> GraphicsPipelineClient {
    let (decoder, factory) = create_decoder();
    let mut client = GraphicsPipelineClient::new(Box::new(LoggingHandler), decoder);
    if let Some(factory) = factory {
        client = client.with_h264_decoder_factory(factory);
    }
    client
}

/// 为 EGFX 主表面与其它表面创建 H.264 解码器：Windows 上为 Media Foundation（同步硬件解码）。
#[cfg(windows)]
fn create_decoder() -> (Option<Box<dyn H264Decoder>>, Option<DecoderFactory>) {
    use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};

    fn open() -> Option<Box<dyn H264Decoder>> {
        match MediaFoundationH264Decoder::new(YuvMatrix::Bt601Limited) {
            Ok(decoder) => Some(Box::new(decoder)),
            Err(error) => {
                warn!(%error, "创建 Media Foundation H.264 解码器失败，EGFX 将不启用 AVC");
                None
            }
        }
    }

    let decoder = open();
    let factory: DecoderFactory = Box::new(open);
    (decoder, Some(factory))
}

/// 非 Windows 平台暂不提供 H.264 解码器：EGFX 仍可协商非 AVC 的编码（如 ClearCodec）。
#[cfg(not(windows))]
fn create_decoder() -> (Option<Box<dyn H264Decoder>>, Option<DecoderFactory>) {
    (None, None)
}
