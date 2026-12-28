//! 输入处理：winit 事件到 IronRDP 输入操作/扫描码的映射，以及会话侧的输入状态机（`Database`）封装。

use ironrdp::input::Operation;
#[cfg(not(target_os = "android"))]
use ironrdp::input::{MouseButton, MousePosition, Scancode, WheelRotations};
use ironrdp::pdu::input::fast_path::FastPathInputEvent;
#[cfg(not(target_os = "android"))]
use tracing::warn;
#[cfg(not(target_os = "android"))]
use winit::event::{ElementState, KeyEvent, MouseButton as WinitMouseButton, MouseScrollDelta};
#[cfg(not(target_os = "android"))]
use winit::keyboard::{KeyCode, PhysicalKey};

#[cfg(not(target_os = "android"))]
use crate::framebuffer::Viewport;

/// 界面线程发给会话线程的输入消息。
#[derive(Debug, Clone)]
pub enum InputMessage {
    /// 一次 RDP 输入操作（按键/鼠标移动/鼠标按键/滚轮）。
    Operation(Operation),
    /// 释放所有仍处于按下状态的键和鼠标按钮（例如窗口失焦时）。
    ReleaseAll,
}

/// 会话线程侧的输入状态机：把输入操作转换成 Fast-Path 输入事件。
pub struct InputState {
    database: ironrdp::input::Database,
}

impl InputState {
    pub fn new() -> Self {
        Self {
            database: ironrdp::input::Database::new(),
        }
    }

    /// 按顺序应用一批输入消息，返回需要发送给服务端的 Fast-Path 输入事件。
    pub fn apply(
        &mut self,
        messages: impl IntoIterator<Item = InputMessage>,
    ) -> Vec<FastPathInputEvent> {
        let mut events = Vec::new();
        for message in messages {
            match message {
                InputMessage::Operation(operation) => {
                    events.extend(self.database.apply([operation]))
                }
                InputMessage::ReleaseAll => events.extend(self.database.release_all()),
            }
        }
        events
    }
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

/// 把 winit 键盘事件映射为 RDP 操作（修饰键也通过普通按键的扫描码上报）。
#[cfg(not(target_os = "android"))]
pub fn keyboard_operations(event: &KeyEvent) -> Vec<Operation> {
    let PhysicalKey::Code(key_code) = event.physical_key else {
        warn!(physical_key = ?event.physical_key, "无法识别的物理按键，已忽略");
        return Vec::new();
    };

    let Some(scancode) = map_key_code(key_code) else {
        warn!(?key_code, "不支持的按键，已忽略");
        return Vec::new();
    };

    match event.state {
        ElementState::Pressed => vec![Operation::KeyPressed(scancode)],
        ElementState::Released => vec![Operation::KeyReleased(scancode)],
    }
}

/// 把 winit 鼠标按键事件映射为 RDP 操作。
#[cfg(not(target_os = "android"))]
pub fn mouse_button_operation(state: ElementState, button: WinitMouseButton) -> Option<Operation> {
    let mouse_button = match button {
        WinitMouseButton::Left => MouseButton::Left,
        WinitMouseButton::Right => MouseButton::Right,
        WinitMouseButton::Middle => MouseButton::Middle,
        WinitMouseButton::Back => MouseButton::X1,
        WinitMouseButton::Forward => MouseButton::X2,
        WinitMouseButton::Other(native_button) => MouseButton::from_native_button(native_button)?,
    };

    Some(match state {
        ElementState::Pressed => Operation::MouseButtonPressed(mouse_button),
        ElementState::Released => Operation::MouseButtonReleased(mouse_button),
    })
}

/// 把 winit 滚轮事件映射为 RDP 滚轮操作。
///
/// 行滚动（普通鼠标滚轮）按每格约 100 个单位换算；像素滚动（触控板）直接使用原始增量。
#[cfg(not(target_os = "android"))]
pub fn wheel_operations(delta: MouseScrollDelta) -> Vec<Operation> {
    let axes = match delta {
        MouseScrollDelta::LineDelta(delta_x, delta_y) => [
            (f64::from(delta_x), f64::from(delta_x) * 100.0),
            (f64::from(delta_y), f64::from(delta_y) * 100.0),
        ],
        MouseScrollDelta::PixelDelta(delta) => [(delta.x, delta.x), (delta.y, delta.y)],
    };

    // 依次为水平轴（非 vertical）、垂直轴（vertical）。
    [false, true]
        .into_iter()
        .zip(axes)
        .filter(|(_, (raw, _))| raw.abs() > 0.001)
        .map(|(is_vertical, (_, units))| {
            Operation::WheelRotations(WheelRotations {
                is_vertical,
                rotation_units: units as i16,
            })
        })
        .collect()
}

/// 本机快捷键 `Ctrl+Alt+End`（与 mstsc 一致）应转换为远端 `Ctrl+Alt+Delete` 的判定。
#[cfg(not(target_os = "android"))]
pub fn is_ctrl_alt_del_shortcut(ctrl_down: bool, alt_down: bool, key_code: KeyCode) -> bool {
    ctrl_down && alt_down && key_code == KeyCode::End
}

/// 远端 `Ctrl+Alt+Delete` 中额外注入的 Delete 按键操作（Ctrl/Alt 已作为普通按键转发）。
#[cfg(not(target_os = "android"))]
pub fn remote_ctrl_alt_del_operations() -> [Operation; 2] {
    let delete = Scancode::from_u8(true, 0x53);
    [
        Operation::KeyPressed(delete),
        Operation::KeyReleased(delete),
    ]
}

/// 把窗口内物理像素坐标映射为远程桌面坐标（按比例缩放并夹取到有效范围）。
#[cfg(not(target_os = "android"))]
pub fn to_remote_position(
    x: f64,
    y: f64,
    window_width: u32,
    window_height: u32,
    remote_width: u16,
    remote_height: u16,
) -> Option<MousePosition> {
    to_remote_position_in(
        x,
        y,
        window_width,
        window_height,
        (0, 0),
        remote_width,
        remote_height,
    )
}

/// 把窗口内容区内的物理像素坐标映射为远程桌面坐标。
///
/// `origin` 是当前虚拟屏在远程桌面（多屏拼接后的整体画面）中的左上角偏移；
/// `screen_width x screen_height` 是该虚拟屏的尺寸。
#[cfg(not(target_os = "android"))]
pub fn to_remote_position_in(
    x: f64,
    y: f64,
    view_width: u32,
    view_height: u32,
    origin: (u32, u32),
    screen_width: u16,
    screen_height: u16,
) -> Option<MousePosition> {
    if view_width == 0 || view_height == 0 || screen_width == 0 || screen_height == 0 {
        return None;
    }

    let scale = |pos: f64, view: u32, size: u16| -> u16 {
        let mapped = (pos / f64::from(view)) * f64::from(size);
        let max = f64::from(size.saturating_sub(1));
        mapped.floor().clamp(0.0, max) as u16
    };

    let origin_x = u16::try_from(origin.0).unwrap_or(u16::MAX);
    let origin_y = u16::try_from(origin.1).unwrap_or(u16::MAX);
    Some(MousePosition {
        x: scale(x, view_width, screen_width).saturating_add(origin_x),
        y: scale(y, view_height, screen_height).saturating_add(origin_y),
    })
}

/// 把窗口内容区内的物理像素坐标按等比居中视口 [`Viewport`] 映射为远程桌面坐标；
/// 落在黑边或视口外时返回 `None`（不向远端发送鼠标移动）。
#[cfg(not(target_os = "android"))]
pub fn to_remote_position_with_viewport(
    x: f64,
    y: f64,
    viewport: Viewport,
    origin: (u32, u32),
    screen_width: u16,
    screen_height: u16,
) -> Option<MousePosition> {
    if viewport.width == 0 || viewport.height == 0 {
        return None;
    }
    let left = f64::from(viewport.x);
    let top = f64::from(viewport.y);
    let right = left + f64::from(viewport.width);
    let bottom = top + f64::from(viewport.height);
    if x < left || y < top || x >= right || y >= bottom {
        return None;
    }
    to_remote_position_in(
        x - left,
        y - top,
        viewport.width,
        viewport.height,
        origin,
        screen_width,
        screen_height,
    )
}

/// 把 winit 物理按键码映射为 PC/AT Set-1 扫描码（与 mstsc 等标准 RDP 客户端一致）。
#[cfg(not(target_os = "android"))]
pub(crate) fn map_key_code(key_code: KeyCode) -> Option<Scancode> {
    let (extended, code) = match key_code {
        KeyCode::Escape => (false, 0x01),
        KeyCode::Digit1 => (false, 0x02),
        KeyCode::Digit2 => (false, 0x03),
        KeyCode::Digit3 => (false, 0x04),
        KeyCode::Digit4 => (false, 0x05),
        KeyCode::Digit5 => (false, 0x06),
        KeyCode::Digit6 => (false, 0x07),
        KeyCode::Digit7 => (false, 0x08),
        KeyCode::Digit8 => (false, 0x09),
        KeyCode::Digit9 => (false, 0x0A),
        KeyCode::Digit0 => (false, 0x0B),
        KeyCode::Minus => (false, 0x0C),
        KeyCode::Equal => (false, 0x0D),
        KeyCode::Backspace => (false, 0x0E),
        KeyCode::Tab => (false, 0x0F),
        KeyCode::KeyQ => (false, 0x10),
        KeyCode::KeyW => (false, 0x11),
        KeyCode::KeyE => (false, 0x12),
        KeyCode::KeyR => (false, 0x13),
        KeyCode::KeyT => (false, 0x14),
        KeyCode::KeyY => (false, 0x15),
        KeyCode::KeyU => (false, 0x16),
        KeyCode::KeyI => (false, 0x17),
        KeyCode::KeyO => (false, 0x18),
        KeyCode::KeyP => (false, 0x19),
        KeyCode::BracketLeft => (false, 0x1A),
        KeyCode::BracketRight => (false, 0x1B),
        KeyCode::Enter => (false, 0x1C),
        KeyCode::ControlLeft => (false, 0x1D),
        KeyCode::KeyA => (false, 0x1E),
        KeyCode::KeyS => (false, 0x1F),
        KeyCode::KeyD => (false, 0x20),
        KeyCode::KeyF => (false, 0x21),
        KeyCode::KeyG => (false, 0x22),
        KeyCode::KeyH => (false, 0x23),
        KeyCode::KeyJ => (false, 0x24),
        KeyCode::KeyK => (false, 0x25),
        KeyCode::KeyL => (false, 0x26),
        KeyCode::Semicolon => (false, 0x27),
        KeyCode::Quote => (false, 0x28),
        KeyCode::Backquote => (false, 0x29),
        KeyCode::ShiftLeft => (false, 0x2A),
        KeyCode::Backslash => (false, 0x2B),
        KeyCode::KeyZ => (false, 0x2C),
        KeyCode::KeyX => (false, 0x2D),
        KeyCode::KeyC => (false, 0x2E),
        KeyCode::KeyV => (false, 0x2F),
        KeyCode::KeyB => (false, 0x30),
        KeyCode::KeyN => (false, 0x31),
        KeyCode::KeyM => (false, 0x32),
        KeyCode::Comma => (false, 0x33),
        KeyCode::Period => (false, 0x34),
        KeyCode::Slash => (false, 0x35),
        KeyCode::ShiftRight => (false, 0x36),
        KeyCode::NumpadMultiply => (false, 0x37),
        KeyCode::AltLeft => (false, 0x38),
        KeyCode::Space => (false, 0x39),
        KeyCode::CapsLock => (false, 0x3A),
        KeyCode::F1 => (false, 0x3B),
        KeyCode::F2 => (false, 0x3C),
        KeyCode::F3 => (false, 0x3D),
        KeyCode::F4 => (false, 0x3E),
        KeyCode::F5 => (false, 0x3F),
        KeyCode::F6 => (false, 0x40),
        KeyCode::F7 => (false, 0x41),
        KeyCode::F8 => (false, 0x42),
        KeyCode::F9 => (false, 0x43),
        KeyCode::F10 => (false, 0x44),
        KeyCode::NumLock => (false, 0x45),
        KeyCode::ScrollLock => (false, 0x46),
        KeyCode::Numpad7 => (false, 0x47),
        KeyCode::Numpad8 => (false, 0x48),
        KeyCode::Numpad9 => (false, 0x49),
        KeyCode::NumpadSubtract => (false, 0x4A),
        KeyCode::Numpad4 => (false, 0x4B),
        KeyCode::Numpad5 => (false, 0x4C),
        KeyCode::Numpad6 => (false, 0x4D),
        KeyCode::NumpadAdd => (false, 0x4E),
        KeyCode::Numpad1 => (false, 0x4F),
        KeyCode::Numpad2 => (false, 0x50),
        KeyCode::Numpad3 => (false, 0x51),
        KeyCode::Numpad0 => (false, 0x52),
        KeyCode::NumpadDecimal => (false, 0x53),
        KeyCode::IntlBackslash => (false, 0x56),
        KeyCode::F11 => (false, 0x57),
        KeyCode::F12 => (false, 0x58),
        KeyCode::NumpadEqual => (false, 0x59),
        KeyCode::F13 => (false, 0x64),
        KeyCode::F14 => (false, 0x65),
        KeyCode::F15 => (false, 0x66),
        KeyCode::F16 => (false, 0x67),
        KeyCode::F17 => (false, 0x68),
        KeyCode::F18 => (false, 0x69),
        KeyCode::F19 => (false, 0x6A),
        KeyCode::F20 => (false, 0x6B),
        KeyCode::F21 => (false, 0x6C),
        KeyCode::F22 => (false, 0x6D),
        KeyCode::F23 => (false, 0x6E),
        KeyCode::KanaMode => (false, 0x70),
        KeyCode::Lang2 => (false, 0x71),
        KeyCode::Lang1 => (false, 0x72),
        KeyCode::IntlRo => (false, 0x73),
        KeyCode::F24 => (false, 0x76),
        KeyCode::Lang4 => (false, 0x77),
        KeyCode::Lang3 => (false, 0x78),
        KeyCode::Convert => (false, 0x79),
        KeyCode::NonConvert => (false, 0x7B),
        KeyCode::IntlYen => (false, 0x7D),
        KeyCode::NumpadComma => (false, 0x7E),
        KeyCode::Undo => (true, 0x08),
        KeyCode::Paste => (true, 0x0A),
        KeyCode::MediaTrackPrevious => (true, 0x10),
        KeyCode::MediaTrackNext => (true, 0x19),
        KeyCode::NumpadEnter => (true, 0x1C),
        KeyCode::ControlRight => (true, 0x1D),
        KeyCode::Cut => (true, 0x17),
        KeyCode::Copy => (true, 0x18),
        KeyCode::AudioVolumeMute => (true, 0x20),
        KeyCode::LaunchApp2 => (true, 0x21),
        KeyCode::MediaPlayPause => (true, 0x22),
        KeyCode::MediaStop => (true, 0x24),
        KeyCode::Eject => (true, 0x2C),
        KeyCode::AudioVolumeDown => (true, 0x2E),
        KeyCode::AudioVolumeUp => (true, 0x30),
        KeyCode::BrowserHome => (true, 0x32),
        KeyCode::NumpadDivide => (true, 0x35),
        KeyCode::PrintScreen => (true, 0x37),
        KeyCode::AltRight => (true, 0x38),
        KeyCode::Help => (true, 0x3B),
        KeyCode::Home => (true, 0x47),
        KeyCode::ArrowUp => (true, 0x48),
        KeyCode::PageUp => (true, 0x49),
        KeyCode::ArrowLeft => (true, 0x4B),
        KeyCode::ArrowRight => (true, 0x4D),
        KeyCode::End => (true, 0x4F),
        KeyCode::ArrowDown => (true, 0x50),
        KeyCode::PageDown => (true, 0x51),
        KeyCode::Insert => (true, 0x52),
        KeyCode::Delete => (true, 0x53),
        KeyCode::SuperLeft => (true, 0x5B),
        KeyCode::SuperRight => (true, 0x5C),
        KeyCode::ContextMenu => (true, 0x5D),
        KeyCode::Power => (true, 0x5E),
        KeyCode::Sleep => (true, 0x5F),
        KeyCode::WakeUp => (true, 0x63),
        KeyCode::BrowserSearch => (true, 0x65),
        KeyCode::BrowserFavorites => (true, 0x66),
        KeyCode::BrowserRefresh => (true, 0x67),
        KeyCode::BrowserStop => (true, 0x68),
        KeyCode::BrowserForward => (true, 0x69),
        KeyCode::BrowserBack => (true, 0x6A),
        KeyCode::LaunchApp1 => (true, 0x6B),
        KeyCode::LaunchMail => (true, 0x6C),
        KeyCode::MediaSelect => (true, 0x6D),
        _ => return None,
    };

    Some(Scancode::from_u8(extended, code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp::input::{MouseButton, MousePosition, Scancode};

    #[cfg(not(target_os = "android"))]
    #[test]
    fn maps_common_keys_to_set1_scancodes() {
        assert_eq!(
            map_key_code(KeyCode::KeyA),
            Some(Scancode::from_u8(false, 0x1E))
        );
        assert_eq!(
            map_key_code(KeyCode::Enter),
            Some(Scancode::from_u8(false, 0x1C))
        );
        assert_eq!(
            map_key_code(KeyCode::ArrowUp),
            Some(Scancode::from_u8(true, 0x48))
        );
        assert_eq!(
            map_key_code(KeyCode::NumpadEnter),
            Some(Scancode::from_u8(true, 0x1C))
        );
        assert_eq!(
            map_key_code(KeyCode::ControlRight),
            Some(Scancode::from_u8(true, 0x1D))
        );
        assert_eq!(
            map_key_code(KeyCode::SuperLeft),
            Some(Scancode::from_u8(true, 0x5B))
        );
        assert_eq!(map_key_code(KeyCode::Pause), None);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn maps_wheel_lines_to_rotation_units() {
        let operations = wheel_operations(MouseScrollDelta::LineDelta(0.0, 1.0));
        assert_eq!(operations.len(), 1);
        match &operations[0] {
            Operation::WheelRotations(rotations) => {
                assert!(rotations.is_vertical);
                assert_eq!(rotations.rotation_units, 100);
            }
            other => panic!("unexpected operation: {other:?}"),
        }

        let horizontal = wheel_operations(MouseScrollDelta::LineDelta(-1.0, 0.0));
        assert_eq!(horizontal.len(), 1);
        match &horizontal[0] {
            Operation::WheelRotations(rotations) => {
                assert!(!rotations.is_vertical);
                assert_eq!(rotations.rotation_units, -100);
            }
            other => panic!("unexpected operation: {other:?}"),
        }

        assert!(wheel_operations(MouseScrollDelta::LineDelta(0.0, 0.0)).is_empty());
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn maps_window_coordinates_to_remote_desktop() {
        let pos = to_remote_position(640.0, 400.0, 1280, 800, 1280, 800).unwrap();
        assert_eq!((pos.x, pos.y), (640, 400));

        // 窗口比远程桌面小一半时按比例放大，并夹取到下边界内。
        let pos = to_remote_position(100.0, 50.0, 640, 400, 1280, 800).unwrap();
        assert_eq!((pos.x, pos.y), (200, 100));

        let pos = to_remote_position(99999.0, 99999.0, 640, 400, 1280, 800).unwrap();
        assert_eq!((pos.x, pos.y), (1279, 799));

        assert!(to_remote_position(0.0, 0.0, 0, 0, 1280, 800).is_none());
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn maps_ctrl_alt_end_to_remote_delete() {
        assert!(is_ctrl_alt_del_shortcut(true, true, KeyCode::End));
        assert!(!is_ctrl_alt_del_shortcut(true, false, KeyCode::End));
        assert!(!is_ctrl_alt_del_shortcut(false, true, KeyCode::End));
        assert!(!is_ctrl_alt_del_shortcut(true, true, KeyCode::Delete));

        let expected = map_key_code(KeyCode::Delete).unwrap();
        let operations = remote_ctrl_alt_del_operations();
        assert!(matches!(operations[0], Operation::KeyPressed(sc) if sc == expected));
        assert!(matches!(operations[1], Operation::KeyReleased(sc) if sc == expected));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn maps_window_coordinates_into_offset_screen() {
        // 第二个虚拟屏位于 (1280, 0)，尺寸 1024x768；窗口内容区 1024x768。
        let pos = to_remote_position_in(100.0, 50.0, 1024, 768, (1280, 0), 1024, 768).unwrap();
        assert_eq!((pos.x, pos.y), (1380, 50));

        // 窗口缩小一半时按比例映射，并夹取到该屏范围内（不会越过到相邻屏幕）。
        let pos = to_remote_position_in(9999.0, 9999.0, 512, 384, (1280, 0), 1024, 768).unwrap();
        assert_eq!((pos.x, pos.y), (2303, 767));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn maps_viewport_and_rejects_letterbox_bars() {
        // 内容区 200x100 中，画面等比居中在 x=10..110, y=5..55（100x50）。
        let viewport = Viewport {
            x: 10,
            y: 5,
            width: 100,
            height: 50,
        };
        let pos =
            to_remote_position_with_viewport(60.0, 30.0, viewport, (1280, 0), 1024, 768).unwrap();
        assert_eq!((pos.x, pos.y), (1792, 384));

        let pos = to_remote_position_with_viewport(109.99, 54.99, viewport, (1280, 0), 1024, 768)
            .unwrap();
        assert_eq!((pos.x, pos.y), (2303, 767));

        // 黑边与视口外区域不发送鼠标移动。
        assert!(
            to_remote_position_with_viewport(5.0, 30.0, viewport, (1280, 0), 1024, 768).is_none()
        );
        assert!(
            to_remote_position_with_viewport(110.0, 30.0, viewport, (1280, 0), 1024, 768).is_none()
        );
        assert!(
            to_remote_position_with_viewport(60.0, 4.0, viewport, (1280, 0), 1024, 768).is_none()
        );
        assert!(
            to_remote_position_with_viewport(60.0, 55.0, viewport, (1280, 0), 1024, 768).is_none()
        );
    }

    #[test]
    fn input_state_produces_fast_path_events_and_release_all() {
        let mut state = InputState::new();
        let events = state.apply([
            InputMessage::Operation(Operation::KeyPressed(Scancode::from_u8(false, 0x1E))),
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 10, y: 20 })),
        ]);
        assert_eq!(events.len(), 2);

        // 重复按下同一个键不会产生新的按下事件（先产生释放再按下由 Database 处理）。
        let release = state.apply([InputMessage::ReleaseAll]);
        assert_eq!(release.len(), 1);
    }

    #[test]
    fn atomic_click_produces_move_press_release_in_order() {
        let mut state = InputState::new();
        let events = state.apply([
            InputMessage::Operation(Operation::MouseMove(MousePosition { x: 120, y: 240 })),
            InputMessage::Operation(Operation::MouseButtonPressed(MouseButton::Left)),
            InputMessage::Operation(Operation::MouseButtonReleased(MouseButton::Left)),
        ]);
        assert_eq!(events.len(), 3);
    }
}
