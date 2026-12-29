//! 图形管线（MS-RDPEGFX）：通过 DRDYNVC 的 `Microsoft::Windows::RDS::Graphics` 动态通道
//! 协商 AVC444/AVC420（H.264）与 ClearCodec 等编解码；
//! Windows 上使用 Media Foundation，Android 上使用 NDK `AMediaCodec` 硬件解码。

#[cfg(any(target_os = "android", test))]
mod android_codec;

use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::{DecoderFactory, H264Decoder};
#[cfg(any(target_os = "android", test))]
use ironrdp_egfx::pdu::{
    CapabilitiesV8Flags, CapabilitiesV10Flags, CapabilitiesV81Flags, CapabilitiesV103Flags,
    CapabilitiesV104Flags, CapabilitiesV107Flags,
};
use ironrdp_egfx::pdu::CapabilitySet;
use tracing::info;
#[cfg(windows)]
use tracing::warn;

#[cfg(any(target_os = "android", test))]
fn android_capabilities() -> Vec<CapabilitySet> {
    vec![
        CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::SMALL_CACHE | CapabilitiesV107Flags::AVC_THIN_CLIENT,
        },
        CapabilitySet::V10_6 {
            flags: CapabilitiesV104Flags::SMALL_CACHE | CapabilitiesV104Flags::AVC_THIN_CLIENT,
        },
        CapabilitySet::V10_5 {
            flags: CapabilitiesV104Flags::SMALL_CACHE | CapabilitiesV104Flags::AVC_THIN_CLIENT,
        },
        CapabilitySet::V10_4 {
            flags: CapabilitiesV104Flags::SMALL_CACHE | CapabilitiesV104Flags::AVC_THIN_CLIENT,
        },
        CapabilitySet::V10_3 {
            flags: CapabilitiesV103Flags::AVC_THIN_CLIENT,
        },
        CapabilitySet::V10_2 {
            flags: CapabilitiesV10Flags::SMALL_CACHE,
        },
        CapabilitySet::V10_1,
        CapabilitySet::V10 {
            flags: CapabilitiesV10Flags::SMALL_CACHE,
        },
        CapabilitySet::V8_1 {
            flags: CapabilitiesV81Flags::AVC420_ENABLED | CapabilitiesV81Flags::SMALL_CACHE,
        },
        CapabilitySet::V8 {
            flags: CapabilitiesV8Flags::SMALL_CACHE,
        },
    ]
}

/// 记录 EGFX 能力协商结果的处理器（其余回调使用默认空实现，画面由 `ActiveStage` 合成）。
struct LoggingHandler;

impl GraphicsPipelineHandler for LoggingHandler {
    #[cfg(target_os = "android")]
    fn capabilities(&self) -> Vec<CapabilitySet> {
        android_capabilities()
    }

    fn on_capabilities_confirmed(&mut self, capabilities: &CapabilitySet) {
        info!(?capabilities, "EGFX 图形管线能力协商完成");
        #[cfg(target_os = "android")]
        crate::android::log_info(&format!("EGFX 能力协商完成: {capabilities:?}"));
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

/// Android 上使用 NDK `AMediaCodec` 硬件 H.264 解码器（输出 YUV420 供 AVC420/AVC444 使用）。
#[cfg(target_os = "android")]
fn create_decoder() -> (Option<Box<dyn H264Decoder>>, Option<DecoderFactory>) {
    fn open() -> Option<Box<dyn H264Decoder>> {
        match android_codec::AndroidMediaCodecH264Decoder::new() {
            Ok(decoder) => Some(Box::new(decoder)),
            Err(error) => {
                crate::android::log_info(&format!(
                    "创建 Android AMediaCodec H.264 解码器失败，将回退非 AVC: {error}"
                ));
                None
            }
        }
    }

    let decoder = open();
    let factory: DecoderFactory = Box::new(open);
    (decoder, Some(factory))
}

#[cfg(target_os = "android")]
pub(crate) use android_codec::AndroidSurfaceH264Decoder;

#[cfg(target_os = "android")]
pub(crate) fn create_android_h264_decoder() -> anyhow::Result<Box<dyn H264Decoder>> {
    android_codec::AndroidMediaCodecH264Decoder::new()
        .map(|d| Box::new(d) as Box<dyn H264Decoder>)
        .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(target_os = "android")]
pub(crate) fn create_android_surface_h264_decoder(
    window: crate::android::surface::AcquiredNativeWindow,
    init_w: u16,
    init_h: u16,
) -> anyhow::Result<AndroidSurfaceH264Decoder> {
    android_codec::AndroidSurfaceH264Decoder::new(window, init_w, init_h)
        .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(target_os = "android")]
pub(crate) fn last_decode_ms() -> u32 {
    android_codec::last_decode_ms()
}

/// 非 Windows/Android 平台暂不提供 H.264 解码器：EGFX 仍可协商非 AVC 的编码（如 ClearCodec）。
#[cfg(not(any(windows, target_os = "android")))]
fn create_decoder() -> (Option<Box<dyn H264Decoder>>, Option<DecoderFactory>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egfx_capabilities_advertise_v10_thin_client_and_avc420_fallback() {
        let caps = android_capabilities();
        assert!(matches!(
            caps.first(),
            Some(CapabilitySet::V10_7 { flags })
                if flags.contains(CapabilitiesV107Flags::SMALL_CACHE | CapabilitiesV107Flags::AVC_THIN_CLIENT)
        ));
        assert!(caps.iter().any(|c| matches!(
            c,
            CapabilitySet::V10_6 { flags } if flags.contains(CapabilitiesV104Flags::AVC_THIN_CLIENT)
        )));
        assert!(caps.iter().any(|c| matches!(
            c,
            CapabilitySet::V8_1 { flags } if flags.contains(CapabilitiesV81Flags::AVC420_ENABLED)
        )));
    }
}
