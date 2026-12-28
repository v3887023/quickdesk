//! 连接持有渲染进程和屏幕面板，窗口只能借用它们，不负责网络生命周期。
use super::{
    native,
    tabs::{fresh, Id},
};
use crate::workspace::{transfer::Transfers, Event, Message};
use anyhow::{ensure, Result};
use tauri::AppHandle;
use tokio::sync::mpsc::UnboundedSender;

pub(super) struct Session {
    pub key: String,
    pub device: String,
    pub name: String,
    pub panels: native::Panels,
    pub engine: u32,
    pub screens: Vec<Id>,
    pub layout: String,
    pub quick_view: bool,
    pub is_mac: bool,
    pub cursor_style: u8,
    pub privacy_screen: bool,
    pub bitrate_kbps: u32,
    pub transfers: Transfers,
    pub stats: Option<crate::workspace::QuickViewStats>,
    pub pending: bool,
    pub retry: Option<(usize, usize)>,
    pub error: Option<String>,
    pub fullscreen: bool,
    pub target: Option<Id>,
    events: UnboundedSender<Event>,
}

impl Session {
    pub async fn open(
        app: &AppHandle,
        device: String,
        message: Message,
        events: UnboundedSender<Event>,
        target: Option<Id>,
    ) -> Result<Self> {
        let Message::Open {
            key,
            title,
            screens,
            fullscreen,
            quick_view,
            is_mac,
        } = message
        else {
            anyhow::bail!("工作区需要打开消息")
        };
        ensure!((1..=4).contains(&screens), "屏幕数无效");
        let owner = app.clone();
        let panels = native::ui(app, move || native::create(owner)).await?;
        events
            .send(Event::Panel {
                handles: panels.handles.clone(),
                owner: std::process::id(),
            })
            .map_err(|_| anyhow::anyhow!("连接已取消"))?;
        Ok(Self {
            key,
            device,
            name: title,
            panels,
            engine: 0,
            screens: (0..screens).map(|_| fresh()).collect(),
            layout: String::new(),
            quick_view,
            is_mac,
            cursor_style: 0,
            privacy_screen: false,
            bitrate_kbps: 0,
            transfers: Transfers::default(),
            stats: None,
            pending: false,
            retry: None,
            error: None,
            fullscreen,
            target,
            events,
        })
    }

    pub fn attach(&mut self, pid: u32, layout: String) -> Result<()> {
        ensure!(
            pid != 0 && self.engine == 0 && layout.split(',').count() == self.screens.len(),
            "屏幕数不匹配"
        );
        ensure!(
            !self.quick_view || (self.screens.len() == 1 && layout.is_empty()),
            "Mac 仅支持一个主屏"
        );
        native::check_renderers(&self.panels.handles[..self.screens.len()], pid)?;
        self.engine = pid;
        self.layout = layout;
        Ok(())
    }

    pub fn shown(&self) -> Result<()> {
        self.events
            .send(Event::Shown)
            .map_err(|_| anyhow::anyhow!("会话已结束"))
    }

    pub fn stop(&self, failed: bool) {
        let _ = self.events.send(if failed {
            Event::Failed
        } else {
            Event::Closed
        });
    }

    pub fn title(&self, id: Id) -> String {
        if self.screens.len() == 1 {
            return self.name.clone();
        }
        let n = self.screen(id).expect("屏幕应属于当前设备") + 1;
        format!("{} · 屏幕 {n}", self.name)
    }

    pub fn screen(&self, id: Id) -> Option<usize> {
        self.screens.iter().position(|&v| v == id)
    }

    pub fn cancel_transfer(&mut self, id: &str) -> Result<bool> {
        if self.engine != 0 && self.retry.is_none() {
            if let Some(id) = self.transfers.cancel(id) {
                self.events
                    .send(Event::CancelTransfer { id })
                    .map_err(|_| anyhow::anyhow!("会话已结束"))?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn resize(&mut self, layout: &str) -> Result<()> {
        ensure!(!self.quick_view, "Mac 不支持 RDP 改屏");
        ensure!(
            self.retry.is_none() && !self.pending && layout.len() <= 128,
            "显示设置无效或已有请求"
        );
        self.events
            .send(Event::Resize {
                layout: layout.into(),
            })
            .map_err(|_| anyhow::anyhow!("会话已结束"))?;
        self.pending = true;
        self.error = None;
        Ok(())
    }

    pub fn complete(
        &mut self,
        layout: Option<String>,
        error: Option<String>,
    ) -> Result<(Vec<Id>, Vec<Id>)> {
        self.pending = false;
        self.error = error;
        let Some(layout) = layout else {
            return Ok((vec![], vec![]));
        };
        let n = layout.split(',').count();
        ensure!(!layout.is_empty() && (1..=4).contains(&n), "布局无效");
        let old = self.screens.len();
        let removed = self.screens.split_off(n.min(old));
        let added: Vec<_> = (old..n).map(|_| fresh()).collect();
        self.screens.extend(&added);
        self.layout = layout;
        Ok((added, removed))
    }
}
