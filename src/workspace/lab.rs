//! Windows Dev 工作区。一个串行事件循环管理所有连接和窗口，前端仅传本窗口中的标签 ID。
mod actions;
mod frame;
#[path = "../../shared/workspace_keys.rs"]
mod keys;
mod moving;
pub(crate) mod shortcuts;
use shortcuts::Bindings;
mod native;
mod progress;
mod session;
mod tabs;
mod views;

use super::{Message, Request};
use frame::Frame;
use serde_json::Value;
use session::Session;
use std::{collections::HashMap, sync::OnceLock, time::Duration};
use tabs::Id;
use tauri::{AppHandle, WebviewWindow};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

type Answer = Result<Value, String>;
enum Signal {
    Window(String, &'static str),
    BrowserExited(String),
    Shortcut(isize, usize),
    DragEnd(isize, Option<(i32, i32)>),
    Action(String, String, Value, oneshot::Sender<Answer>),
}
static SIGNALS: OnceLock<mpsc::UnboundedSender<Signal>> = OnceLock::new();
fn post(signal: Signal) {
    if let Some(tx) = SIGNALS.get() {
        let _ = tx.send(signal);
    }
}

#[tauri::command]
pub(crate) async fn workspace_lab(window: WebviewWindow, action: String, data: Value) -> Answer {
    let label = window.label();
    if !label.starts_with("lab-") {
        return Err("需要实验工作区窗口".into());
    }
    let (tx, rx) = oneshot::channel();
    post(Signal::Action(label.into(), action, data, tx));
    rx.await.map_err(|_| "工作区已退出".to_owned())?
}

struct Lab {
    app: AppHandle,
    sessions: HashMap<String, Session>,
    frames: Vec<Frame>,
    clock: u64,
    bindings: Bindings,
    dark: bool,
    devices: Box<dyn Fn() + Send + Sync>,
}

impl Lab {
    fn session(&self, id: Id) -> Option<&Session> {
        self.sessions.values().find(|s| s.screens.contains(&id))
    }

    fn view(&self, label: &str) -> Option<usize> {
        self.frames.iter().position(|f| f.web.label() == label)
    }

    fn location(&self, id: Id) -> Option<usize> {
        self.frames.iter().position(|f| f.tabs.contains(id))
    }

    fn recent(&self) -> Option<usize> {
        (0..self.frames.len())
            .filter(|&i| !self.frames[i].tabs.order.is_empty())
            .max_by_key(|&i| self.frames[i].recent)
    }

    fn touch(&mut self, i: usize) {
        self.clock += 1;
        self.frames[i].recent = self.clock;
    }

    async fn request(&mut self, req: Request, dark: &impl Fn() -> bool) -> anyhow::Result<()> {
        match req {
            Request::Open {
                device,
                message,
                events,
            } => {
                let target = self.recent().map(|i| self.frames[i].tabs.active);
                let s = Session::open(&self.app, device, message, events, target).await?;
                self.sessions.insert(s.key.clone(), s);
            }
            Request::Transfer { key, progress } => {
                self.transfer_progress(&key, progress);
            }
            Request::Stats { key, stats } => {
                if let Some(session) = self.sessions.get_mut(&key) {
                    session.stats = Some(stats);
                    progress::publish_stats(&self.frames, session);
                }
            }
            Request::RefreshTheme => {
                self.dark = dark();
                self.broadcast()?;
            }
            Request::RefreshShortcuts => {
                self.bindings = Bindings::load(&self.app);
                self.fit(None).await?;
                self.broadcast()?;
            }
            Request::Send(Message::Ready { key, pid, layout }) => {
                if self.sessions.contains_key(&key) {
                    if let Err(e) = self.connect(&key, pid, layout).await {
                        self.remove(&key, true);
                        self.refresh(None).await?;
                        return Err(e);
                    }
                }
            }
            Request::Send(Message::Recovering {
                key,
                attempt,
                limit,
            }) => {
                if let Some(s) = self.sessions.get_mut(&key) {
                    s.engine = 0;
                    s.transfers = Default::default();
                    s.stats = None;
                    s.retry = Some((attempt, limit));
                    s.pending = false;
                    s.error = None;
                    for f in &mut self.frames {
                        if s.screens.contains(&f.tabs.active) {
                            f.overlay("none");
                        }
                    }
                    self.refresh(None).await?;
                }
            }
            Request::Send(Message::Layout { key, layout, error }) => {
                self.complete(&key, layout, error).await?;
            }
            Request::Send(Message::Remove { key }) => {
                self.remove(&key, false);
                self.refresh(None).await?;
            }
            Request::Focus(ref device) | Request::Settings(ref device) => {
                // 同一设备有多个窗口时优先激活最近使用的屏幕。
                if let Some(s) = self
                    .sessions
                    .values()
                    .find(|s| s.device == *device && s.engine != 0)
                {
                    let hit = s
                        .screens
                        .iter()
                        .filter_map(|&id| self.location(id).map(|i| (i, id)))
                        .max_by_key(|&(i, id)| {
                            (self.frames[i].recent, self.frames[i].tabs.active == id)
                        });
                    if let Some((i, id)) = hit {
                        self.select(i, id)?;
                        let cmd = if matches!(req, Request::Focus(_)) {
                            "raise"
                        } else {
                            "settings"
                        };
                        self.action(i, cmd, &Value::Null).await?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn act(&mut self, label: &str, name: &str, data: &Value) -> Answer {
        let i = self.view(label).ok_or("窗口已回收")?;
        self.action(i, name, data)
            .await
            .map_err(|e| e.to_string())?;
        Ok(self
            .view(label)
            .map(|index| self.state(index))
            .unwrap_or_default())
    }

    async fn signal(&mut self, event: Signal) {
        match event {
            Signal::Window(label, name) => {
                let _ = self.act(&label, name, &Value::Null).await;
            }
            Signal::BrowserExited(label) => {
                if let Some(i) = self.view(&label) {
                    let log = crate::diagnostics::Span::new("workspace_webview_recovery");
                    if let Err(error) = self.recover_frame(i).await {
                        log.error("recovery_failed", &error);
                    } else {
                        log.mark("recovered");
                    }
                }
            }
            Signal::DragEnd(panel, point) => {
                if let Some(i) = self
                    .frames
                    .iter()
                    .position(|f| f.dragging.is_some() && f.hwnd == panel)
                {
                    let _ = self.drag_end(i, point).await;
                }
            }
            Signal::Shortcut(panel, code) => {
                let hit = self
                    .sessions
                    .values()
                    .find_map(|s| {
                        s.panels
                            .handles
                            .iter()
                            .position(|&p| p == panel)
                            .and_then(|n| s.screens.get(n))
                    })
                    .copied();
                if let Some(id) = hit {
                    if let Some(i) = self.location(id) {
                        if self.frames[i].tabs.active == id && self.frames[i].overlay == "none" {
                            let _ = self.shortcut(i, code).await;
                        }
                    }
                }
            }
            Signal::Action(label, name, data, tx) => {
                let _ = tx.send(self.act(&label, &name, &data).await);
            }
        }
    }
}

pub(super) fn start(
    app: AppHandle,
    mut requests: mpsc::UnboundedReceiver<Request>,
    devices: impl Fn() + Send + Sync + 'static,
    dark: impl Fn() -> bool + Send + Sync + 'static,
    stop: CancellationToken,
) {
    let (tx, mut signals) = mpsc::unbounded_channel();
    if SIGNALS.set(tx).is_err() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut lab = Lab {
            bindings: Bindings::load(&app),
            app,
            sessions: HashMap::new(),
            frames: vec![],
            clock: 0,
            dark: dark(),
            devices: Box::new(devices),
        };
        let mut timer = tokio::time::interval(Duration::from_millis(16));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _=stop.cancelled()=>break,
                Some(req)=requests.recv()=>{
                    if let Err(err)=lab.request(req,&dark).await{eprintln!("实验工作区: {err}");}
                },
                Some(event)=signals.recv()=>lab.signal(event).await,
                _=timer.tick(),if lab.frames.iter().any(|f|f.fullscreen||f.dragging.is_some())
                    || lab.sessions.values().any(|s|s.transfers.expiring())=>{
                    let mut bar_changed = false;
                    for frame in &mut lab.frames {
                        bar_changed |= frame.auto_bar();
                    }
                    if bar_changed {
                        let _=lab.fit(None).await;
                        let _=lab.broadcast();
                    }
                    lab.hint();
                    lab.expire_transfers();
                }
            }
        }
    });
}
