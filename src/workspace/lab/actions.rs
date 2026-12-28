use super::{native, tabs, Id, Lab};
use anyhow::{ensure, Context, Result};
use serde_json::Value;

impl Lab {
    pub fn select(&mut self, i: usize, id: Id) -> Result<()> {
        let f = &mut self.frames[i];
        ensure!(f.tabs.contains(id), "标签不在当前窗口");
        f.tabs.active = id;
        f.overlay("none");
        self.touch(i);
        Ok(())
    }

    fn close_tab(&mut self, id: Id, group: bool) -> Result<()> {
        if let Some(s) = self.session(id) {
            ensure!(group || s.screens.len() == 1, "请在显示设置中更改屏幕数量");
            let key = s.key.clone();
            self.remove(&key, false);
        } else {
            self.remove_tabs(&[id]);
        }
        Ok(())
    }

    pub async fn action(&mut self, i: usize, name: &str, data: &Value) -> Result<()> {
        let active = self.frames[i].tabs.active;
        // 拖动或布局更新后迟到的指令不能作用于新的活动设备。
        let index = data["index"].as_u64().map(|n| n as Id);
        if let Some(id) = index {
            ensure!(self.frames[i].tabs.contains(id), "标签已移动或关闭");
        }
        let tab = || index.context("缺少标签");
        let current = || {
            ensure!(tab()? == active, "标签已切换");
            Ok::<_, anyhow::Error>(())
        };
        let mut focus = None;
        let f = &mut self.frames[i];
        match name {
            "ready" => {
                f.loaded = true;
                focus = Some(i);
            }
            "resize" | "focus" => {
                if name == "focus" {
                    self.touch(i);
                }
                return self.fit((name == "focus").then_some(i)).await;
            }
            "scroll" => {
                f.scroll = data["left"].as_f64().unwrap_or_default().max(0.);
                return Ok(());
            }
            "new" => {
                f.tabs.join(&[tabs::fresh()], None);
                f.overlay("none");
                self.touch(i);
            }
            "devices" => {
                current()?;
                ensure!(self.session(active).is_none(), "请从新标签页连接");
                self.frames[i].overlay("none");
                self.touch(i);
                (self.devices)();
            }
            "settings" | "raise" => {
                if !data.is_null() {
                    current()?;
                }
                let s = self
                    .sessions
                    .values_mut()
                    .find(|s| s.screens.contains(&active))
                    .context("设备已断开")?;
                if f.web.is_minimized()? {
                    f.web.unminimize()?;
                }
                f.web.set_focus()?;
                if name == "settings" {
                    ensure!(!s.quick_view, "Mac 不支持 RDP 显示设置");
                    ensure!(s.retry.is_none(), "正在重连，请稍后调整屏幕");
                    f.overlay("settings");
                    s.error = None;
                    for (j, other) in self.frames.iter_mut().enumerate() {
                        if j != i
                            && other.overlay == "settings"
                            && s.screens.contains(&other.tabs.active)
                        {
                            other.overlay("none");
                        }
                    }
                } else {
                    focus = Some(i);
                }
            }
            "select" | "menu" => {
                self.select(i, tab()?)?;
                if name == "menu" {
                    self.frames[i].overlay("menu");
                } else {
                    focus = Some(i);
                }
            }
            "dismiss" => {
                f.overlay("none");
                focus = Some(i);
            }
            "cutout" => {
                current()?;
                if f.overlay != "none" {
                    let mut hole = [0.; 4];
                    for (v, k) in hole.iter_mut().zip(["x", "y", "width", "height"]) {
                        *v = data[k].as_f64().context("无效弹窗")?.clamp(-32768., 32768.);
                    }
                    f.hole = Some(hole);
                    self.fit(None).await?;
                }
                return Ok(());
            }
            "apply" => {
                current()?;
                ensure!(f.overlay == "settings", "显示设置已关闭");
                let layout = data["layout"].as_str().context("缺少布局")?;
                self.sessions
                    .values_mut()
                    .find(|s| s.screens.contains(&active))
                    .context("设备已断开")?
                    .resize(layout)?;
            }
            "minimize" => {
                f.web.minimize()?;
                return Ok(());
            }
            "maximize" => {
                if f.web.is_maximized()? {
                    f.web.unmaximize()?
                } else {
                    f.web.maximize()?
                }
                return Ok(());
            }
            "drag" => {
                f.web.start_dragging()?;
                return Ok(());
            }
            "shortcut" => {
                let code = data["code"].as_u64().context("缺少快捷键动作")?;
                return self.shortcut(i, code as usize).await;
            }
            "fullscreen" => {
                f.toggle()?;
                focus = Some(i);
            }
            "capture" => {
                let id = tab()?;
                let hwnd = f.hwnd;
                if f.dragging.is_none()
                    && f.overlay == "none"
                    && native::ui(&self.app, move || native::capture(hwnd)).await?
                {
                    f.dragging = Some(id);
                }
                return Ok(());
            }
            "drop" if f.dragging.is_some() => return Ok(()),
            "drop" | "detach" => {
                let point = if name == "drop" {
                    Some((
                        data["x"].as_i64().context("x")? as i32,
                        data["y"].as_i64().context("y")? as i32,
                    ))
                } else {
                    None
                };
                return self.move_tab(i, tab()?, point).await;
            }
            "macCursor" => {
                current()?;
                let style = data["style"]
                    .as_u64()
                    .filter(|v| *v <= 2)
                    .context("无效光标样式")? as u8;
                let session = self
                    .sessions
                    .values_mut()
                    .find(|s| s.quick_view && s.screens.contains(&active))
                    .context("找不到 Mac 会话")?;
                let panel = session.panels.handles[0];
                let engine = session.engine;
                native::ui(&self.app, move || native::mac_cursor(panel, engine, style)).await?;
                session.cursor_style = style;
                f.overlay("none");
                focus = Some(i);
            }
            "sendSas" => {
                current()?;
                let session = self
                    .sessions
                    .values()
                    .find(|s| s.quick_view && !s.is_mac && s.screens.contains(&active))
                    .context("找不到 Windows QuickView 会话")?;
                let panel = session.panels.handles[0];
                let engine = session.engine;
                native::ui(&self.app, move || native::quickview_sas(panel, engine)).await?;
                f.overlay("none");
                focus = Some(i);
            }
            "togglePrivacy" => {
                current()?;
                let session = self
                    .sessions
                    .values_mut()
                    .find(|s| s.quick_view && !s.is_mac && s.screens.contains(&active))
                    .context("找不到 Windows QuickView 会话")?;
                let next = !session.privacy_screen;
                let panel = session.panels.handles[0];
                let engine = session.engine;
                native::ui(&self.app, move || native::quickview_privacy(panel, engine, next))
                    .await?;
                session.privacy_screen = next;
                f.overlay("none");
                focus = Some(i);
            }
            "setBitrate" => {
                current()?;
                let kbps = data["kbps"]
                    .as_u64()
                    .filter(|&v| v == 0 || (1000..=40000).contains(&v))
                    .context("无效码率")? as u32;
                let session = self
                    .sessions
                    .values_mut()
                    .find(|s| s.quick_view && s.screens.contains(&active))
                    .context("找不到 QuickView 会话")?;
                let panel = session.panels.handles[0];
                let engine = session.engine;
                native::ui(&self.app, move || native::quickview_bitrate(panel, engine, kbps))
                    .await?;
                session.bitrate_kbps = kbps;
                f.overlay("none");
                focus = Some(i);
            }
            "cancelTransfer" => {
                current()?;
                let id = data["id"].as_str().context("缺少传输编号")?;
                let session = self
                    .sessions
                    .values_mut()
                    .find(|s| s.screens.contains(&active))
                    .context("设备已断开")?;
                if session.cancel_transfer(id)? {
                    super::progress::publish(&self.frames, session);
                }
                return Ok(());
            }
            "cancelRetry" => {
                current()?;
                if self.session(active).is_some_and(|s| s.retry.is_some()) {
                    self.close_tab(active, true)?;
                    focus = Some(i);
                }
            }
            "disconnect" | "closeTab" => {
                if name == "disconnect" {
                    current()?;
                }
                self.close_tab(tab()?, name == "disconnect")?;
                focus = Some(i);
            }
            "close" => self.close_frame(i),
            _ => anyhow::bail!("无效操作"),
        }
        self.refresh(focus).await
    }
}
