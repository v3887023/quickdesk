use super::tabs::Strip;
use super::{native, post, Signal};
use anyhow::Result;
use std::time::Instant;
use tauri::{AppHandle, WebviewWindow, WindowEvent};

pub(super) struct Frame {
    pub web: WebviewWindow,
    pub hwnd: isize,
    pub tabs: Strip,
    pub scroll: f64,
    pub drop_slot: Option<usize>,
    pub recent: u64,
    pub fullscreen: bool,
    pub bar: bool,
    bar_progress: f64,
    bar_tick: Instant,
    pub overlay: &'static str,
    pub hole: Option<[f64; 4]>,
    pub dragging: Option<usize>,
    pub loaded: bool,
    pub shown: bool,
    pub focus_on_show: bool,
}

impl Frame {
    // 在异步工作线程构建 WebView，不能阻塞 WebView2 所在的 Windows 消息线程。
    pub fn create(
        app: &AppHandle,
        tabs: Vec<usize>,
        fullscreen: bool,
        at: Option<(i32, i32)>,
    ) -> Result<Self> {
        let label = format!("lab-{}", uuid::Uuid::new_v4());
        let mut builder = crate::edition::webview(app, &label, "index.html?view=tauri-workspace")
            .title(crate::edition::NAME)
            .visible(false)
            .decorations(false)
            .resizable(true)
            .shadow(false)
            .min_inner_size(580., 340.)
            .initialization_script(format!("window.__QUICKDESK_DEV__={};", crate::edition::DEV));
        let (mut width, mut height) = (1280., 766.);
        if let Some(m) = app.primary_monitor()? {
            let screen = m.size();
            let scale = m.scale_factor();
            width = (screen.width as f64 * 0.78).floor() / scale;
            height = ((width - 8.) * 9. / 16. + 50.).min(screen.height as f64 * 0.85 / scale);
        }
        builder = builder.inner_size(width, height).center();
        let web = builder.build()?;
        let hwnd = web.hwnd()?.0 as isize;
        let browser_label = label.clone();
        crate::webview_recovery::watch(&web, move || {
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(crate::webview_recovery::RETRY_DELAYS[0]).await;
                post(Signal::BrowserExited(browser_label));
            });
        });
        if let Some((x, y)) = at {
            if let Some(screen) = app.monitor_from_point(x.into(), y.into())? {
                let area = screen.work_area();
                let size = web.outer_size()?;
                let left = clamp_axis(
                    x.saturating_sub(96),
                    area.position.x,
                    area.size.width,
                    size.width,
                );
                let top = clamp_axis(
                    y.saturating_sub(24),
                    area.position.y,
                    area.size.height,
                    size.height,
                );
                let _ = web.set_position(tauri::PhysicalPosition::new(left, top));
            }
        }
        web.on_window_event(move |event| {
            let name = match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    "close"
                }
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => "resize",
                WindowEvent::Focused(true) => "focus",
                _ => return,
            };
            post(Signal::Window(label.clone(), name));
        });
        Ok(Self {
            web,
            hwnd,
            tabs: Strip::new(tabs),
            scroll: 0.,
            drop_slot: None,
            recent: 0,
            fullscreen,
            bar: !fullscreen,
            bar_progress: if fullscreen { 0. } else { 1. },
            bar_tick: Instant::now(),
            overlay: "none",
            hole: None,
            dragging: None,
            loaded: false,
            shown: false,
            focus_on_show: true,
        })
    }

    pub fn overlay(&mut self, kind: &'static str) {
        if self.overlay != kind {
            self.overlay = kind;
            self.hole = None;
        }
    }

    pub fn reveal(&mut self) -> Result<()> {
        if self.loaded && !self.shown {
            self.shown = true;
            if self.fullscreen {
                self.web.set_fullscreen(true)?;
            }
            self.web.show()?;
            if self.focus_on_show {
                self.web.set_focus()?;
            }
        }
        Ok(())
    }

    pub fn toggle(&mut self) -> Result<()> {
        self.web.set_fullscreen(!self.fullscreen)?;
        self.fullscreen = !self.fullscreen;
        self.bar = !self.fullscreen;
        self.bar_progress = if self.fullscreen { 0. } else { 1. };
        self.bar_tick = Instant::now();
        self.overlay("none");
        Ok(())
    }

    pub fn auto_bar(&mut self) -> bool {
        if !self.fullscreen {
            return false;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.bar_tick);
        self.bar_tick = now;
        if self.dragging.is_none() && self.overlay == "none" {
            self.bar = native::client_point(self.hwnd, None).is_some_and(|(x, y, w)| {
                x >= 0. && x < w && (0.0..if self.bar { 59. } else { 4. }).contains(&y)
            });
        }
        let step = elapsed.as_secs_f64().min(0.032) / 0.16;
        let next = (self.bar_progress + if self.bar { step } else { -step }).clamp(0., 1.);
        let changed = self.bar_progress != next;
        self.bar_progress = next;
        changed
    }

    pub fn bar_fraction(&self) -> f64 {
        let p = self.bar_progress;
        p * p * (3. - 2. * p)
    }

    pub fn hit(&self, point: (i32, i32)) -> Option<usize> {
        let (x, y, width) = native::client_point(self.hwnd, Some(point))?;
        if !self.bar || self.overlay != "none" {
            return None;
        }
        hit_slot(self.tabs.order.len(), x, y, width, self.scroll)
    }
}

fn clamp_axis(start: i32, origin: i32, available: u32, extent: u32) -> i32 {
    start.clamp(
        origin,
        origin.saturating_add_unsigned(available.saturating_sub(extent)),
    )
}

fn hit_slot(count: usize, x: f64, y: f64, width: f64, scroll: f64) -> Option<usize> {
    if count == 0 || !(-5.0..52.0).contains(&y) || x < 0. || x >= width - 270. {
        return None;
    }
    let step = ((width - 322.) / count as f64).clamp(128., 268.);
    Some((((x - 10. + scroll) / step).round() as usize).min(count))
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.web.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tab_slots_exclude_window_controls() {
        assert_eq!(hit_slot(2, 40., 23., 1400., 0.), Some(0));
        assert_eq!(hit_slot(2, 280., 23., 1400., 0.), Some(1));
        assert_eq!(hit_slot(2, 800., 23., 1400., 0.), Some(2));
        assert_eq!(hit_slot(2, 1300., 23., 1400., 0.), None);
        assert_eq!(hit_slot(2, 200., 160., 1400., 0.), None);
        assert_eq!(hit_slot(4, 168., 23., 600., 0.), Some(1));
        assert_eq!(hit_slot(4, 168., 23., 600., 128.), Some(2));
    }
    #[test]
    fn detached_window_stays_in_work_area() {
        assert_eq!(clamp_axis(1750, 0, 1920, 1200), 720);
        assert_eq!(clamp_axis(-1500, -1920, 1920, 1200), -1500);
        assert_eq!(clamp_axis(-50, 0, 960, 1200), 0);
    }
}
