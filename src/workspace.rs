//! Windows 工作区的会话和屏幕路由。
//! 每次连接分配新的会话 ID，窗口变化不会改变屏幕 ID 或重建传输。
#[cfg(all(windows, feature = "tauri-workspace"))]
pub(crate) mod lab;
#[cfg(all(windows, feature = "tauri-workspace"))]
mod transfer;

use anyhow::{anyhow, bail, Context, Result};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

static QUEUE: OnceLock<mpsc::UnboundedSender<Request>> = OnceLock::new();
static VIEWS: AtomicUsize = AtomicUsize::new(0);
static TAURI_ACTIVE: OnceLock<()> = OnceLock::new();

pub fn supports_recovery() -> bool {
    tauri_active()
}

pub fn tauri_active() -> bool {
    TAURI_ACTIVE.get().is_some()
}

#[cfg(all(windows, feature = "tauri-workspace"))]
pub fn update_stats_for_key(key: &str, stats: QuickViewStats) {
    if supports_recovery() {
        let _ = send(Request::Stats {
            key: key.to_string(),
            stats,
        });
    }
}

pub fn has_views() -> bool {
    VIEWS.load(Ordering::Acquire) != 0
}

#[derive(Debug)]
enum Message {
    Recovering {
        key: String,
        attempt: usize,
        limit: usize,
    },
    Open {
        key: String,
        screens: u8,
        title: String,
        fullscreen: bool,
        #[cfg(all(windows, feature = "tauri-workspace"))]
        quick_view: bool,
        #[cfg(all(windows, feature = "tauri-workspace"))]
        is_mac: bool,
    },
    Ready {
        key: String,
        pid: u32,
        layout: String,
    },
    Layout {
        key: String,
        layout: Option<String>,
        error: Option<String>,
    },
    Remove {
        key: String,
    },
}

#[derive(Debug)]
enum Event {
    Panel {
        handles: Vec<isize>,
        owner: u32,
    },
    Shown,
    Resize {
        layout: String,
    },
    Closed,
    Failed,
    #[cfg(all(windows, feature = "tauri-workspace"))]
    CancelTransfer {
        id: u64,
    },
}

pub(crate) enum Change {
    Resize(String),
    #[cfg(all(windows, feature = "tauri-workspace"))]
    CancelTransfer(u64),
}

#[cfg(all(windows, feature = "tauri-workspace"))]
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct QuickViewStats {
    pub route: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub lag_ms: f32,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_bps: u64,
    pub gaps: u32,
    pub path: String,
    pub clip_state: String,
    pub clip_received: u64,
    pub clip_total: u64,
}

enum Request {
    #[cfg(all(windows, feature = "tauri-workspace"))]
    Transfer {
        key: String,
        progress: transfer::Progress,
    },
    #[cfg(all(windows, feature = "tauri-workspace"))]
    Stats {
        key: String,
        stats: QuickViewStats,
    },
    RefreshTheme,
    #[cfg(all(windows, feature = "tauri-workspace"))]
    RefreshShortcuts,
    Open {
        device: String,
        message: Message,
        events: mpsc::UnboundedSender<Event>,
    },
    Send(Message),
    Focus(String),
    Settings(String),
}

pub fn init(
    _app: &tauri::AppHandle,
    _show_devices: impl Fn() + Send + Sync + 'static,
    _dark: impl Fn() -> bool + Send + Sync + 'static,
    _stop: tokio_util::sync::CancellationToken,
) {
    #[cfg(all(windows, feature = "tauri-workspace"))]
    {
        let (tx, rx) = mpsc::unbounded_channel();
        if QUEUE.set(tx).is_err() {
            return;
        }
        let _ = TAURI_ACTIVE.set(());
        lab::start(_app.clone(), rx, _show_devices, _dark, _stop);
    }
}

pub fn refresh_theme() {
    let _ = send(Request::RefreshTheme);
}

fn send(req: Request) -> Result<()> {
    QUEUE
        .get()
        .context("工作区尚未初始化")?
        .send(req)
        .map_err(|_| anyhow!("工作区已退出"))
}

#[tauri::command]
pub fn focus_remote_tab(dev_id: String) -> Result<(), String> {
    send(Request::Focus(dev_id)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn show_display_settings(dev_id: String) -> Result<(), String> {
    send(Request::Settings(dev_id)).map_err(|e| e.to_string())
}

// 屏幕按远端从左到右的顺序分配，移动标签不改变数组下标。
pub struct SessionViews {
    key: String,
    events: mpsc::UnboundedReceiver<Event>,
    panels: Vec<isize>,
    pub owner: u32,
}

fn valid_panels(handles: &[isize], screens: u8) -> bool {
    (1..=4).contains(&screens)
        && handles.len() == usize::from(screens)
        && handles
            .iter()
            .enumerate()
            .all(|(i, h)| *h > 0 && !handles[..i].contains(h))
}

impl SessionViews {
    pub fn recovering(&self, attempt: usize, limit: usize) -> Result<()> {
        send(Request::Send(Message::Recovering {
            key: self.key.clone(),
            attempt,
            limit,
        }))
    }

    // 恢复期间只处理关闭，上一代进程的改屏和取消传输不能跨连接重放。
    pub async fn wait_closed(&mut self) -> Result<()> {
        while self.next_change().await?.is_some() {}
        Ok(())
    }

    pub fn panel_list(&self) -> String {
        self.panels
            .iter()
            .map(isize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }

    pub async fn open(device: &str, title: &str, screens: u8, fullscreen: bool) -> Result<Self> {
        Self::open_inner(device, title, screens, fullscreen, false, false).await
    }

    #[cfg(all(windows, feature = "tauri-workspace"))]
    pub async fn open_quickview(device: &str, title: &str, is_mac: bool) -> Result<Self> {
        anyhow::ensure!(
            tauri_active(),
            "QuickView 标签需要支持嵌入的工作区"
        );
        Self::open_inner(device, title, 1, false, true, is_mac).await
    }

    #[cfg(all(windows, feature = "tauri-workspace"))]
    pub async fn open_mac(device: &str, title: &str) -> Result<Self> {
        Self::open_quickview(device, title, true).await
    }

    #[cfg(all(windows, feature = "tauri-workspace"))]
    pub fn primary_panel(&self) -> Result<isize> {
        self.panels.first().copied().context("未创建主屏面板")
    }

    async fn open_inner(
        device: &str,
        title: &str,
        screens: u8,
        fullscreen: bool,
        _quick_view: bool,
        _is_mac: bool,
    ) -> Result<Self> {
        let key = Uuid::new_v4().to_string();
        let (events, rx) = mpsc::unbounded_channel();
        let msg = Message::Open {
            key: key.clone(),
            screens,
            title: title
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect(),
            fullscreen,
            #[cfg(all(windows, feature = "tauri-workspace"))]
            quick_view: _quick_view,
            #[cfg(all(windows, feature = "tauri-workspace"))]
            is_mac: _is_mac,
        };
        send(Request::Open {
            device: device.into(),
            message: msg,
            events,
        })?;
        VIEWS.fetch_add(1, Ordering::AcqRel);
        let mut view = Self {
            key,
            events: rx,
            panels: Vec::new(),
            owner: 0,
        };
        let Some(Event::Panel { handles, owner, .. }) =
            timeout(Duration::from_secs(12), view.events.recv())
                .await
                .context("等待工作区超时")?
        else {
            bail!("无法打开标签工作区")
        };
        anyhow::ensure!(valid_panels(&handles, 4), "工作区面板与屏幕布局不匹配");
        view.panels = handles;
        view.owner = owner;
        Ok(view)
    }

    pub async fn present(&mut self, pid: u32, layout: String) -> Result<bool> {
        send(Request::Send(Message::Ready {
            key: self.key.clone(),
            pid,
            layout,
        }))?;
        let shown = async {
            loop {
                let event = self.events.recv().await;
                match event {
                    Some(Event::Resize { .. }) => continue,
                    #[cfg(all(windows, feature = "tauri-workspace"))]
                    Some(Event::CancelTransfer { .. }) => continue,
                    _ => return event,
                }
            }
        };
        match timeout(Duration::from_secs(8), shown)
            .await
            .context("标签未显示")?
        {
            Some(Event::Shown) => Ok(true),
            Some(Event::Closed) => Ok(false),
            _ => bail!("工作区连接中断"),
        }
    }

    #[cfg(all(windows, feature = "tauri-workspace"))]
    pub fn transfer(&self, raw: &str) {
        if supports_recovery() {
            if let Some(progress) = transfer::Progress::parse(raw) {
                let _ = send(Request::Transfer {
                    key: self.key.clone(),
                    progress,
                });
            }
        }
    }

    #[cfg(all(windows, feature = "tauri-workspace"))]
    pub fn key(&self) -> &str {
        &self.key
    }

    #[cfg(all(windows, feature = "tauri-workspace"))]
    pub fn update_stats(&self, stats: QuickViewStats) {
        update_stats_for_key(&self.key, stats);
    }

    pub async fn next_change(&mut self) -> Result<Option<Change>> {
        match self.events.recv().await {
            Some(Event::Closed) => Ok(None),
            Some(Event::Resize { layout, .. }) => Ok(Some(Change::Resize(layout))),
            #[cfg(all(windows, feature = "tauri-workspace"))]
            Some(Event::CancelTransfer { id }) => Ok(Some(Change::CancelTransfer(id))),
            _ => bail!("工作区意外退出"),
        }
    }

    pub fn update(&self, layout: Option<String>, error: Option<String>) -> Result<()> {
        send(Request::Send(Message::Layout {
            key: self.key.clone(),
            layout,
            error,
        }))
    }
}

impl Drop for SessionViews {
    fn drop(&mut self) {
        VIEWS.fetch_sub(1, Ordering::AcqRel);
        let _ = send(Request::Send(Message::Remove {
            key: self.key.clone(),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::valid_panels;

    #[cfg(all(windows, feature = "tauri-workspace"))]
    impl super::SessionViews {
        pub(crate) fn simulated(changes: Vec<super::Change>) -> Self {
            use super::*;
            let (tx, events) = mpsc::unbounded_channel();
            let key = "test".to_string();
            for change in changes {
                tx.send(match change {
                    Change::Resize(layout) => Event::Resize {
                        layout,
                    },
                    Change::CancelTransfer(id) => Event::CancelTransfer { id },
                })
                .unwrap();
            }
            tx.send(Event::Closed).unwrap();
            VIEWS.fetch_add(1, Ordering::AcqRel);
            Self {
                key,
                events,
                panels: vec![],
                owner: 0,
            }
        }
    }
    #[test]
    fn require_one_distinct_panel_per_requested_screen() {
        assert!(valid_panels(&[51], 1));
        assert!(valid_panels(&[91, 17], 2));
        assert!(valid_panels(&[91, 17, 5, 7], 4));
        assert!(!valid_panels(&[91, 17, 5, 17], 4));
        assert!(!valid_panels(&[51], 2));
        assert!(!valid_panels(&[51, 51], 2));
        assert!(!valid_panels(&[-1, 51], 2));
        assert!(!valid_panels(&[], 0));
    }
}
