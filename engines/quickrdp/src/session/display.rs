//! MS-RDPEDISP 全布局请求。每次只允许一个请求，等待远端重新激活或重置画面。
use anyhow::{Context as _, Result, ensure};
use ironrdp::displaycontrol::pdu::{
    DeviceScaleFactor, DisplayControlCapabilities, DisplayControlMonitorLayout, MonitorLayoutEntry,
    MonitorOrientation,
};
use ironrdp::pdu::gcc::Monitor;
use std::time::{Duration, Instant};

use super::Session;
use crate::connection::NetworkFailure;
use crate::screens::{ScreenLayout, ScreenSpec, physical_size_mm};

#[cfg(target_os = "android")]
const TIMEOUT: Duration = Duration::from_millis(1200);
#[cfg(not(target_os = "android"))]
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(super) struct DisplayControl {
    pending: Option<Pending>,
}

struct Pending {
    layout: ScreenLayout,
    sent_at: Instant,
    complete: bool,
}

fn encode_layout(
    layout: &ScreenLayout,
    caps: &DisplayControlCapabilities,
) -> Result<DisplayControlMonitorLayout> {
    let mut entries = Vec::with_capacity(layout.len());
    for (i, &screen) in layout.screens().iter().enumerate() {
        let (w, h) = (u32::from(screen.width), u32::from(screen.height));
        ensure!(
            (100..=500).contains(&screen.scale),
            "屏幕缩放需在 100% 到 500% 之间"
        );
        ensure!(w.is_multiple_of(2), "RDP 要求屏幕宽度为偶数");
        let entry = if i == 0 {
            MonitorLayoutEntry::new_primary(w, h)?
        } else {
            MonitorLayoutEntry::new_secondary(w, h)?
                .with_position(i32::try_from(layout.bounds(i).x)?, 0)?
        };
        let (pw, ph) = physical_size_mm(screen);
        entries.push(
            entry
                .with_orientation(if w < h {
                    MonitorOrientation::Portrait
                } else {
                    MonitorOrientation::Landscape
                })
                .with_physical_dimensions(pw.max(10), ph.max(10))?
                .with_desktop_scale_factor(screen.scale)?
                .with_device_scale_factor(DeviceScaleFactor::from_desktop_scale_factor(
                    screen.scale,
                )),
        );
    }
    let request = DisplayControlMonitorLayout::new(&entries)?;
    // IronRDP 可能静默减少屏数或缩小单屏，渲染子窗口此时将与坐标系不一致。
    ensure!(
        request.fit_to_capabilities(caps)? == request,
        "超出服务端屏幕数量或面积限制"
    );
    Ok(request)
}

impl Session {
    pub fn request_layout(&mut self, screens: &[ScreenSpec]) -> Result<()> {
        ensure!(
            self.display.pending.is_none() && !self.activation.pending(),
            "正在调整显示，请稍后重试"
        );
        ensure!((1..=4).contains(&screens.len()), "请选择 1 到 4 块屏幕");
        let layout = ScreenLayout::from_specs(screens).context("屏幕总尺寸超过限制")?;
        let caps = self
            .stage
            .display_control_capabilities()
            .context("远端显示控制通道尚未就绪或不受支持")?;
        let request =
            encode_layout(&layout, &caps).context("分辨率、缩放或屏幕数量不符合远端限制")?;
        let data = self
            .stage
            .encode_monitor_layout(&request)
            .context("显示控制通道不可用")?
            .context("无法编码显示布局")?;
        self.framed
            .write_all(&data)
            .inspect_err(|e| crate::health::fault("write", Some(e)))
            .map_err(NetworkFailure::session)
            .context("显示布局发送失败")?;
        eprintln!(
            "QDLAYOUT send count={} size={:?} caps={}/{}",
            screens.len(),
            layout.desktop_size(),
            caps.max_num_monitors(),
            caps.max_monitor_area()
        );
        self.display.pending = Some(Pending {
            layout,
            sent_at: Instant::now(),
            complete: false,
        });
        Ok(())
    }

    /// RDP 的重置和布局消息只有几何信息。返回的缩放是请求值，远端实际 DPI 由系统决定。
    pub fn take_layout_result(&mut self) -> Option<Result<Vec<ScreenSpec>>> {
        self.display.take()
    }
}

impl DisplayControl {
    #[cfg(target_os = "android")]
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn reset(&mut self, size: (u16, u16)) {
        if let Some(pending) = self.pending.as_mut() {
            eprintln!("QDLAYOUT reset size={size:?}");
            pending.complete = pending.layout.desktop_size() == size;
        }
    }

    pub(super) fn monitors(&mut self, monitors: &[Monitor], size: (u16, u16)) {
        if let Some(pending) = self.pending.as_mut() {
            let layout = &pending.layout;
            let matches = monitors.len() == layout.len()
                && (0..layout.len()).all(|i| {
                    let b = layout.bounds(i);
                    let x = b.x as i32;
                    monitors.iter().any(|m| {
                        m.left == x
                            && m.top == 0
                            && m.right == x + i32::from(b.width) - 1
                            && m.bottom == i32::from(b.height) - 1
                    })
                });
            eprintln!(
                "QDLAYOUT monitors count={} matches={matches} current={size:?}",
                monitors.len()
            );
            pending.complete = matches && layout.desktop_size() == size;
        }
    }

    fn take(&mut self) -> Option<Result<Vec<ScreenSpec>>> {
        let pending = self.pending.as_ref()?;
        if pending.complete {
            let screens = pending.layout.screens().to_vec();
            self.pending = None;
            return Some(Ok(screens));
        }
        if pending.sent_at.elapsed() >= TIMEOUT {
            self.pending = None;
            eprintln!("QDLAYOUT timeout");
            return Some(Err(anyhow::anyhow!(
                "远端未确认显示布局，缩放是否生效请在远端核对"
            )));
        }
        None
    }
}

#[cfg(test)]
mod tests;
