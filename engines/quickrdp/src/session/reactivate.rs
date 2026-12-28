//! 传统位图会话通过 Deactivate All 和重新激活应用布局。每轮只推进一步，避免网络线程长时间阻塞。
use super::{DecodedImage, PixelFormat, Session};
use crate::connection::NetworkFailure;
use anyhow::{Result, bail, ensure};
use ironrdp::connector::Sequence;
use ironrdp::connector::connection_activation::{
    ConnectionActivationFactory, ConnectionActivationSequence, ConnectionActivationState,
};
use ironrdp::core::WriteBuf;
use std::io;

pub(super) struct Activation {
    factory: ConnectionActivationFactory,
    sequence: Option<ConnectionActivationSequence>,
}

impl Activation {
    pub(super) fn new(factory: ConnectionActivationFactory) -> Self {
        Self {
            factory,
            sequence: None,
        }
    }

    pub(super) fn start(&mut self) {
        self.sequence = Some(self.factory.create());
        eprintln!("QDLAYOUT reactivating");
    }

    pub(super) fn pending(&self) -> bool {
        self.sequence.is_some()
    }
}

impl Session {
    pub(super) fn advance_activation(&mut self) -> Result<()> {
        let Some(seq) = self.activation.sequence.as_mut() else {
            return Ok(());
        };
        let mut out = WriteBuf::new();
        let written = if let Some(hint) = seq.next_pdu_hint() {
            let pdu = match self.framed.read_by_hint(hint) {
                Ok(pdu) => pdu,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(());
                }
                Err(err) => {
                    crate::health::fault("read", Some(&err));
                    return Err(NetworkFailure::session(err));
                }
            };
            seq.step(&pdu, self.framed.last_read_at(), &mut out)?
        } else {
            seq.step_no_input(&mut out)?
        };
        if let Some(len) = written.size() {
            self.framed
                .write_all(&out[..len])
                .inspect_err(|e| crate::health::fault("write", Some(e)))
                .map_err(NetworkFailure::session)?;
        }
        match seq.connection_activation_state() {
            ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                enable_server_pointer,
                pointer_software_rendering,
                static_channel_chunk_size,
                refresh_rect_support,
                suppress_output_support,
                ..
            } => {
                self.suppress_output_support = suppress_output_support;
                let (width, height) = (desktop_size.width, desktop_size.height);
                ensure!(
                    u64::from(width) * u64::from(height) <= 64 * 1024 * 1024,
                    "远端桌面尺寸过大"
                );
                ensure!(
                    self.stage.reactivate(
                        seq.io_channel_id(),
                        seq.user_channel_id(),
                        share_id,
                        enable_server_pointer,
                        pointer_software_rendering,
                        static_channel_chunk_size
                    ),
                    "远程桌面重新激活失败"
                );
                #[cfg(target_os = "android")]
                let pixel_format = PixelFormat::RgbX32;
                #[cfg(not(target_os = "android"))]
                let pixel_format = PixelFormat::BgrX32;
                self.image = DecodedImage::new(pixel_format, width, height);
                self.display.reset((width, height));
                if let Some(layout) = seq.monitor_layout() {
                    self.display.monitors(&layout.monitors, (width, height));
                }
                self.keepalive = super::keepalive::Keepalive::new(refresh_rect_support);
                self.activation.sequence = None;
            }
            ConnectionActivationState::Redirected { .. } => bail!("远端请求重定向，请重新连接"),
            _ => {}
        }
        Ok(())
    }
}
