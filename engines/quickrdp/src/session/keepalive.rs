//! 静止桌面可能超过中继的双向空闲上限。仅在没有服务端 PDU 时请求刷新一个像素。
//! 不合成用户输入，不改变屏幕布局，也不向透明转发流插入私有字节。
use super::Session;
use crate::connection::NetworkFailure;
use ironrdp::core::WriteBuf;
use ironrdp::pdu::{
    geometry::InclusiveRectangle,
    rdp::{headers::ShareDataPdu, refresh_rectangle::RefreshRectanglePdu},
};
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(15);

pub(super) struct Keepalive {
    supported: bool,
    last_activity: Instant,
}

impl Keepalive {
    pub(super) fn new(supported: bool) -> Self {
        Self {
            supported,
            last_activity: Instant::now(),
        }
    }

    pub(super) fn received(&mut self) {
        self.last_activity = Instant::now();
    }

    fn due(&mut self, now: Instant) -> bool {
        if !self.supported || now.duration_since(self.last_activity) < IDLE {
            return false;
        }
        // Even a server that ignores a refresh must not cause a tight retry loop.
        self.last_activity = now;
        true
    }
}

impl Session {
    pub(super) fn refresh_if_idle(&mut self) -> anyhow::Result<()> {
        if self.activation.pending() || !self.keepalive.due(Instant::now()) {
            return Ok(());
        }
        let mut buf = WriteBuf::new();
        self.stage.encode_static(
            &mut buf,
            ShareDataPdu::RefreshRectangle(RefreshRectanglePdu {
                areas_to_refresh: vec![InclusiveRectangle {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                }],
            }),
        )?;
        self.framed
            .write_all(buf.filled())
            .inspect_err(|e| crate::health::fault("write", Some(e)))
            .map_err(NetworkFailure::session)?;
        tracing::debug!("空闲会话已请求单像素刷新");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_only_after_quiet_period_and_never_catch_up() {
        let mut timer = Keepalive::new(true);
        let start = timer.last_activity;
        assert!(!timer.due(start + IDLE - Duration::from_millis(1)));
        assert!(timer.due(start + IDLE));
        assert!(!timer.due(start + IDLE));
        assert!(timer.due(start + IDLE * 10));
        assert!(!timer.due(start + IDLE * 10));
    }

    #[test]
    fn received_data_defers_refresh_and_capability_is_required() {
        let mut timer = Keepalive::new(true);
        timer.last_activity -= IDLE;
        timer.received();
        assert!(!timer.due(Instant::now()));
        let mut disabled = Keepalive::new(false);
        assert!(!disabled.due(Instant::now() + IDLE * 10));
    }
}
