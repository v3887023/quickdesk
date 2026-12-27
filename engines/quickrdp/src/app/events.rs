//! 一次 RDP 会话共用一个事件循环。按窗口分发输入和重绘，登录、光标和画面由会话广播。
use super::*;

pub(super) struct App {
    views: Vec<ScreenView>,
    context: softbuffer::Context<OwnedDisplayHandle>,
    // 必须在运行 Windows 消息循环的线程持有唯一的剪贴板监听器。
    _clipboard: Option<LocalClipboard>,
    sidecar: bool,
    pub(super) logged_on: bool,
    pub(super) closed_by_user: bool,
    announced: bool,
    changing: bool,
}

impl App {
    pub(super) fn new(
        event_loop: &EventLoop<UserEvent>,
        views: Vec<ScreenView>,
        clipboard: Option<LocalClipboard>,
        sidecar: bool,
    ) -> anyhow::Result<Self> {
        let context = softbuffer::Context::new(event_loop.owned_display_handle())
            .map_err(|e| anyhow::anyhow!("初始化 softbuffer 上下文失败: {e}"))?;
        Ok(Self {
            views,
            context,
            _clipboard: clipboard,
            sidecar,
            logged_on: false,
            closed_by_user: false,
            announced: false,
            changing: false,
        })
    }

    fn windows(&self) -> impl Iterator<Item = &Window> {
        self.views
            .iter()
            .filter_map(|v| v.window.as_ref().map(|(w, _)| w.as_ref()))
    }

    // 服务器可能很早返回登录通知。只在所有子窗口都已创建后告知主程序，避免宿主拿到空面板。
    fn show_if_ready(&mut self, event_loop: &ActiveEventLoop) {
        if !self.logged_on
            || self.announced
            || self.views.is_empty()
            || self.views.iter().any(|v| v.window.is_none())
        {
            return;
        }
        self.show_views();
        self.announced = true;
        if self.sidecar && crate::sidecar::ready(self.views[0].layout.screens()).is_err() {
            event_loop.exit();
        }
    }

    fn show_views(&mut self) {
        for view in &mut self.views {
            view.logged_on = true;
            view.update_title();
            if self.sidecar
                && let Some((window, _)) = &view.window
            {
                window.set_visible(view.active());
                if view.active() {
                    window.request_redraw();
                }
            }
        }
    }

    fn finish_layout(&mut self, result: Result<ScreenLayout, String>) -> std::io::Result<()> {
        self.changing = false;
        let layout = match result {
            Ok(layout) if layout.len() <= self.views.len() => Arc::new(layout),
            Ok(_) => return crate::sidecar::rejected("可用面板数量不足"),
            Err(reason) => {
                for view in &self.views {
                    if view.active() {
                        view.request_redraw();
                    }
                }
                return crate::sidecar::rejected(&reason);
            }
        };
        for view in &mut self.views {
            view.layout = layout.clone();
        }
        self.show_views();
        crate::sidecar::applied(layout.screens())
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        for view in &mut self.views {
            if let Err(e) = view.create(event_loop, &self.context) {
                error!(%e,"创建窗口失败");
                event_loop.exit();
                return;
            }
        }
        self.show_if_ready(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        const INTERVAL: Duration = Duration::from_secs(5);
        for view in &mut self.views {
            if view.parent.is_some() {
                if view.stats_since.elapsed() >= INTERVAL {
                    view.report_stats();
                }
                event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                    view.stats_since + INTERVAL,
                ));
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::FrameReady => {
                // GNOME Remote Desktop 在安全握手和图形协商成功后可以直接出画面，
                // 不保证发送 Windows 的 SaveSessionInfo。仅 Linux 允许首帧就绪。
                if self.sidecar
                    && !self.logged_on
                    && std::env::var_os("QUICKDESK_LINUX_RDP").as_deref()
                        == Some(std::ffi::OsStr::new("1"))
                {
                    self.logged_on = true;
                    self.show_if_ready(event_loop);
                }
                for window in self.windows() {
                    if window.is_visible() != Some(false) {
                        window.request_redraw();
                    }
                }
            }
            UserEvent::LogonComplete => {
                self.logged_on = true;
                self.show_if_ready(event_loop);
            }
            UserEvent::LayoutChanging => {
                self.changing = true;
                for view in &mut self.views {
                    if view.active() {
                        view.handle_event(WindowEvent::Focused(false));
                    }
                }
            }
            UserEvent::LayoutResult(result) => {
                if self.finish_layout(result).is_err() {
                    event_loop.exit();
                }
            }
            UserEvent::PointerDefault => {
                for window in self.windows() {
                    window.set_cursor(Cursor::from(CursorIcon::Default));
                    window.set_cursor_visible(true);
                }
            }
            UserEvent::PointerHidden => {
                for window in self.windows() {
                    window.set_cursor_visible(false);
                }
            }
            UserEvent::PointerBitmap(pointer) => {
                match CustomCursor::from_rgba(
                    pointer.bitmap_data.clone(),
                    pointer.width,
                    pointer.height,
                    pointer.hotspot_x,
                    pointer.hotspot_y,
                ) {
                    Ok(cursor) => {
                        let cursor = event_loop.create_custom_cursor(cursor);
                        for window in self.windows() {
                            window.set_cursor(Cursor::from(cursor.clone()));
                            window.set_cursor_visible(true);
                        }
                    }
                    Err(error) => warn!(?error, "设置自定义光标失败"),
                }
            }
            UserEvent::SessionEnded { reason, network } => {
                // 退出 winit 后子窗口会销毁。先刷新状态管道，宿主再决定是否恢复原标签。
                if self.sidecar
                    && network.is_some_and(|n| n.report(self.announced, self.closed_by_user))
                {
                    let _ = crate::sidecar::network_lost();
                }
                eprintln!("QDLAYOUT session ended error={}", reason.is_some());
                if let Some(reason) = &reason {
                    error!("会话结束: {reason}");
                }
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(index) = self.views.iter().position(|view| {
            view.window
                .as_ref()
                .is_some_and(|(window, _)| window.id() == id)
        }) else {
            return;
        };
        if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
            eprintln!("QDLAYOUT child closed index={index}");
            self.views.remove(index);
            // 休眠面板也属于同一个会话，收到销毁意味着宿主正在回收这组句柄。
            if self.sidecar || self.views.is_empty() || !self.announced {
                self.closed_by_user = true;
                event_loop.exit();
            }
            return;
        }
        if !self.changing && self.views[index].active() {
            self.views[index].handle_event(event);
        }
    }
}
