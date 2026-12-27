use super::*;

impl ScreenView {
    pub(super) fn create(
        &mut self,
        event_loop: &ActiveEventLoop,
        context: &softbuffer::Context<OwnedDisplayHandle>,
    ) -> anyhow::Result<()> {
        if self.window.is_some() {
            return Ok(());
        }
        let has_tabs = !self.sidecar && self.layout.len() > 1;
        // 未启用的预留面板先创建隐藏窗口，实际尺寸由宿主在挂载时设置。
        let bounds = self
            .layout
            .bounds(if self.active() { self.active_screen } else { 0 });
        let initial_bar = if has_tabs { TAB_BAR_HEIGHT } else { 0 };
        let initial_target = fitted_window_inner_size(
            bounds.width,
            bounds.height,
            event_loop.primary_monitor().map(|monitor| monitor.size()),
            initial_bar,
        );
        let attributes = Window::default_attributes()
            // 连接失败或等待确认时，不让空白桌面挡住设备列表和证书对话框。
            .with_visible(!self.sidecar || self.logged_on)
            .with_title(self.title.clone())
            .with_inner_size(initial_target);
        #[cfg(windows)]
        let attributes = if let Some(parent) = self.parent {
            embedded::attributes(parent, attributes)?
        } else {
            attributes
        };
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = softbuffer::Surface::new(context, Arc::clone(&window))
            .map_err(|e| anyhow::anyhow!("创建渲染表面失败: {e}"))?;
        let scale = window.scale_factor();
        self.tab_bar = has_tabs.then(|| {
            TabBar::new(
                &self.layout,
                self.font.get_or_insert_with(TextRenderer::new),
                scale,
            )
        });
        if self.parent.is_some() {
            #[cfg(windows)]
            embedded::created(&window);
        } else if self.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else {
            let bar_height = self.tab_bar.as_ref().map_or(0, TabBar::height);
            let target = fitted_window_inner_size(
                bounds.width,
                bounds.height,
                window.current_monitor().map(|monitor| monitor.size()),
                bar_height,
            );
            if window.inner_size() != target {
                let _ = window.request_inner_size(target);
            }
        }
        #[cfg(windows)]
        {
            use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
            if let Ok(handle) = window.window_handle()
                && let RawWindowHandle::Win32(win32) = handle.as_raw()
            {
                self.hotkey_hook = HotkeyHook::install(
                    win32.hwnd.get(),
                    self.parent.map(|parent| parent.get()),
                    self.fullscreen,
                    self.input_tx.clone(),
                );
            }
        }
        self.window = Some((window, surface));
        self.update_title();
        self.request_redraw();
        Ok(())
    }

    pub(super) fn handle_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::Resized(_) => self.request_redraw(),
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some((window, _)) = &self.window {
                    let scale = window.scale_factor();
                    if self.tab_bar.is_some() {
                        self.tab_bar = Some(TabBar::new(
                            &self.layout,
                            self.font.get_or_insert_with(TextRenderer::new),
                            scale,
                        ));
                        // 最大化时改尺寸会取消最大化（见 set_active_screen），只重建标签栏并重绘。
                        if self.parent.is_none() && !self.fullscreen && !window.is_maximized() {
                            let bounds = self.layout.bounds(self.active_screen);
                            let bar_height = self.tab_bar.as_ref().map_or(0, TabBar::height);
                            let target = fitted_window_inner_size(
                                bounds.width,
                                bounds.height,
                                window.current_monitor().map(|monitor| monitor.size()),
                                bar_height,
                            );
                            let _ = window.request_inner_size(target);
                        }
                    }
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::KeyboardInput { event, .. } => self.handle_keyboard(&event),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                self.send_cursor_position();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                #[cfg(windows)]
                if self.parent.is_some()
                    && state == ElementState::Pressed
                    && let Some((window, _)) = &self.window
                {
                    embedded::focus(window);
                }
                #[cfg(windows)]
                self.before_pointer();
                if self.is_over_tab_bar() {
                    if state == ElementState::Pressed
                        && button == WinitMouseButton::Left
                        && let Some(index) = self.tab_at_cursor()
                    {
                        self.set_active_screen(index);
                    }
                } else if (state == ElementState::Released || self.send_cursor_position())
                    && let Some(operation) = input::mouse_button_operation(state, button)
                {
                    self.send(InputMessage::Operation(operation));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                #[cfg(windows)]
                self.before_pointer();
                if !self.is_over_tab_bar() && self.send_cursor_position() {
                    for operation in input::wheel_operations(delta) {
                        self.send(InputMessage::Operation(operation));
                    }
                }
            }
            WindowEvent::Focused(true) => self.request_redraw(),
            WindowEvent::Focused(false) => {
                // 窗口失焦后本地收不到按键抬起事件，主动释放远端仍处于按下状态的键和按钮。
                self.send(InputMessage::ReleaseAll);
                #[cfg(windows)]
                {
                    self.workspace_keys = shortcuts::Keyboard::default();
                }
                self.ctrl_down = false;
                self.alt_down = false;
                self.suppressed_keys.clear();
            }
            _ => {}
        }
    }
}
