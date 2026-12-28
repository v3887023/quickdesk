//! 统一分配面板，先转移所有存活屏幕，最后才回收空窗口。
use super::{
    native::{self, Placement},
    Frame, Id, Lab,
};
use anyhow::{Context, Result};
use serde_json::{json, Value};

impl Lab {
    pub async fn recover_frame(&mut self, i: usize) -> Result<()> {
        let old = &self.frames[i];
        let position = old.web.outer_position().ok();
        let size = old.web.inner_size().ok();
        let maximize = old.web.is_maximized().unwrap_or(false);
        let minimize = old.web.is_minimized().unwrap_or(false);
        let mut replacement = Frame::create(
            &self.app,
            old.tabs.order.clone(),
            old.fullscreen,
            position.map(|p| (p.x, p.y)),
        )?;
        if let Some(position) = position {
            let _ = replacement.web.set_position(position);
        }
        if !old.fullscreen && !maximize {
            if let Some(size) = size {
                let _ = replacement.web.set_size(size);
            }
        }
        if maximize {
            let _ = replacement.web.maximize();
        }
        replacement.focus_on_show = old.web.is_focused().unwrap_or(false) && !minimize;
        replacement.tabs.active = old.tabs.active;
        replacement.scroll = old.scroll;
        replacement.recent = old.recent;

        // Parent the live native panels to the new frame before destroying their old parent.
        let dead = std::mem::replace(&mut self.frames[i], replacement);
        if let Err(error) = self.fit(None).await {
            let unused = std::mem::replace(&mut self.frames[i], dead);
            if self.fit(None).await.is_ok() {
                let _ = unused.web.destroy();
            }
            return Err(error);
        }
        dead.web.destroy()?;
        if minimize {
            let _ = self.frames[i].web.minimize();
        }
        Ok(())
    }

    pub fn state(&self, i: usize) -> Value {
        let f = &self.frames[i];
        let active = f.tabs.active;
        let s = self.session(active);
        let tabs: Vec<_> = f
            .tabs
            .order
            .iter()
            .map(|&index| {
                if let Some(session) = self.session(index) {
                    json!({
                        "index": index, "title": session.title(index), "device": session.name,
                        "screen": session.screen(index).unwrap() + 1,
                        "quickView": session.quick_view, "isMac": session.is_mac, "cursorStyle": session.cursor_style,
                        "privacyScreen": session.privacy_screen, "bitrateKbps": session.bitrate_kbps,
                        "offline": session.retry.is_some(),"start": false, "closable": session.screens.len() == 1
                    })
                } else {
                    json!({
                        "index": index, "title": "新标签页", "device": "",
                        "screen": 0, "start": true, "closable": true
                    })
                }
            })
            .collect();
        json!({
            "device": s.map_or("", |s| s.name.as_str()), "tabs": tabs, "active": active,
            "bindings": &self.bindings,
            "transfers": s.map(|s| s.transfers.visible()).unwrap_or_default(),
            "stats": s.and_then(|s| s.stats.as_ref()),
            "retry":s.and_then(|s|s.retry),
            "layout": s.map_or("", |s| s.layout.as_str()), "busy": s.is_some_and(|s| s.pending),
            "dragging": f.dragging, "dropSlot": f.drop_slot, "dark": self.dark,
            "error": s.and_then(|s| s.error.as_ref()), "overlay": f.overlay,
            "fullscreen": f.fullscreen, "bar": f.bar, "barFraction": f.bar_fraction()
        })
    }

    pub fn broadcast(&self) -> Result<()> {
        for (i, f) in self.frames.iter().enumerate() {
            if f.loaded {
                let state = self.state(i);
                f.web.eval(format!(
                    "window.dispatchEvent(new CustomEvent('quickdesk-lab',{{detail:{state}}}))"
                ))?;
            }
        }
        Ok(())
    }

    pub async fn fit(&self, focus: Option<usize>) -> Result<()> {
        let mut plans = Vec::new();
        let bindings = self.bindings.encode()?;
        for s in self
            .sessions
            .values()
            .filter(|s| s.engine != 0 || s.retry.is_some())
        {
            let mut places = Vec::new();
            for (slot, &panel) in s.panels.handles.iter().enumerate() {
                let id = s.screens.get(slot).copied();
                let window = id.and_then(|id| self.location(id));
                let frame = window.map(|i| &self.frames[i]);
                places.push(Placement {
                    panel,
                    parent: frame.map_or(s.panels.holder, |f| f.hwnd),
                    visible: s.engine != 0
                        && frame.is_some_and(|f| Some(f.tabs.active) == id && f.shown),
                    bar_fraction: frame.map_or(0., |f| f.bar_fraction()),
                    fullscreen: frame.is_some_and(|f| f.fullscreen),
                    modal: frame.is_some_and(|f| f.overlay != "none"),
                    hole: frame.and_then(|f| f.hole),
                    focus: focus.is_some() && focus == window,
                });
            }
            plans.push((places, s.engine));
        }
        let blanks: Vec<_> = self
            .frames
            .iter()
            .filter(|f| {
                !f.tabs.order.is_empty()
                    && self
                        .session(f.tabs.active)
                        .is_none_or(|s| s.retry.is_some())
            })
            .map(|f| f.hwnd)
            .collect();
        native::ui(&self.app, move || {
            // 一个引擎退出时可能先收到原生销毁事件，不能阻止其他设备完成迁移。
            let mut result = Ok(());
            for (places, engine) in plans {
                if let Err(e) = native::arrange(places, engine, bindings) {
                    result = Err(e)
                }
            }
            for hwnd in blanks {
                native::show_browser(hwnd);
            }
            result
        })
        .await
    }

    pub async fn refresh(&mut self, focus: Option<usize>) -> Result<()> {
        for f in &mut self.frames {
            if !f.tabs.order.is_empty() {
                f.reveal()?;
            }
        }
        self.fit(focus).await?;
        self.frames.retain(|f| !f.tabs.order.is_empty());
        for f in &self.frames {
            let name = self
                .session(f.tabs.active)
                .map(|s| s.title(f.tabs.active))
                .unwrap_or_else(|| "新标签页".into());
            f.web
                .set_title(&format!("{name} · QuickDesk Dev · Tauri"))?;
        }
        self.broadcast()
    }

    pub async fn connect(&mut self, key: &str, pid: u32, layout: String) -> Result<()> {
        let s = self.sessions.get_mut(key).context("连接已取消")?;
        s.attach(pid, layout)?;
        if s.retry.take().is_some() {
            // 重连只替换渲染进程。保留原有标签位置和当前设备，不主动激活窗口。
            let focus = self
                .frames
                .iter()
                .enumerate()
                .filter(|(_, f)| s.screens.contains(&f.tabs.active))
                .max_by_key(|(_, f)| f.recent)
                .map(|(i, _)| i);
            self.refresh(focus).await?;
            return self.sessions[key].shown();
        }
        let (ids, full, target) = (s.screens.clone(), s.fullscreen, s.target.take());
        let dest = target
            .and_then(|id| self.location(id))
            .or_else(|| self.recent());
        let i = if let Some(i) = dest {
            let replace = target.filter(|&id| self.session(id).is_none());
            let f = &mut self.frames[i];
            f.tabs.join(&ids, replace);
            f.overlay("none");
            if full && !f.fullscreen {
                f.toggle()?;
            }
            if f.web.is_minimized()? {
                f.web.unminimize()?;
            }
            f.web.set_focus()?;
            i
        } else {
            self.frames.push(Frame::create(&self.app, ids, full, None)?);
            self.frames.len() - 1
        };
        self.touch(i);
        self.refresh(Some(i)).await?;
        self.sessions[key].shown()
    }

    pub fn remove_tabs(&mut self, ids: &[Id]) {
        if self
            .frames
            .iter()
            .any(|f| f.dragging.is_some_and(|id| ids.contains(&id)))
        {
            for f in &mut self.frames {
                f.drop_slot = None;
            }
        }
        for f in &mut self.frames {
            if ids.contains(&f.tabs.active) {
                f.overlay("none");
            }
            if f.dragging.is_some_and(|id| ids.contains(&id)) {
                f.dragging = None;
            }
            for &id in ids {
                f.tabs.remove(id);
            }
        }
    }

    pub fn remove(&mut self, key: &str, failed: bool) {
        if let Some(s) = self.sessions.remove(key) {
            self.remove_tabs(&s.screens);
            s.stop(failed);
        }
    }

    pub async fn complete(
        &mut self,
        key: &str,
        layout: Option<String>,
        error: Option<String>,
    ) -> Result<()> {
        let Some(s) = self.sessions.get_mut(key) else {
            return Ok(());
        };
        let (added, removed) = s.complete(layout, error)?;
        let first = s.screens[0];
        let last = s.screens[s.screens.len() - added.len() - 1];
        let editing = self
            .frames
            .iter()
            .any(|f| f.overlay == "settings" && removed.contains(&f.tabs.active));
        self.remove_tabs(&removed);
        let i = self.location(first).context("主屏不可用")?;
        // 新屏紧随同窗口内该设备的最后一个屏幕，不挪动其他设备。
        let f = &mut self.frames[i];
        f.tabs
            .append_screens(if f.tabs.contains(last) { last } else { first }, &added);
        if editing {
            f.tabs.active = first;
            f.overlay("settings");
            f.web.set_focus()?;
        }
        self.refresh(None).await
    }
}
