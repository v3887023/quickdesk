//! 只在 Tauri 画面子窗口处理按键，不注册全局热键。
use super::{ElementState, InputMessage, KeyCode, KeyEvent, Operation, ScreenView, input, keys};
use std::collections::HashSet;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{GetPropW, PostMessageW},
    },
    core::PCWSTR,
};

fn modifier(key: KeyCode) -> u8 {
    use KeyCode::*;
    match key {
        ControlLeft | ControlRight => 1,
        AltLeft | AltRight => 2,
        ShiftLeft | ShiftRight => 4,
        SuperLeft | SuperRight => 8,
        _ => 0,
    }
}
fn shortcut_name(key: KeyCode) -> Option<&'static str> {
    use KeyCode::*;
    let list = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, PageUp, PageDown, ArrowLeft, ArrowRight,
    ];
    if let Some(i) = list.iter().position(|&k| k == key) {
        return Some(keys::KEYS[i]);
    }
    Some(match key {
        Digit1 => "Digit1",
        Digit2 => "Digit2",
        Digit3 => "Digit3",
        Digit4 => "Digit4",
        Digit5 => "Digit5",
        Digit6 => "Digit6",
        Digit7 => "Digit7",
        Digit8 => "Digit8",
        Digit9 => "Digit9",
        _ => return None,
    })
}

#[derive(Default)]
pub(super) struct Keyboard {
    held: Vec<KeyCode>,
    sent: HashSet<KeyCode>,
    local: HashSet<KeyCode>,
    consumed: bool,
}

impl Keyboard {
    fn combo(&self) -> Option<u32> {
        match self.held.iter().fold(0, |m, &k| m | modifier(k)) {
            0 => Some(0),
            3 => Some(keys::CTRL_ALT),
            5 => Some(keys::CTRL_SHIFT),
            6 => Some(keys::ALT_SHIFT),
            _ => None,
        }
    }
    fn flush(&mut self, mut send: impl FnMut(Operation)) {
        for &key in &self.held {
            if self.sent.insert(key)
                && let Some(scan) = input::map_key_code(key)
            {
                send(Operation::KeyPressed(scan));
            }
        }
        self.consumed = false;
    }
    // 修饰键先留在本机，确定为普通组合键或鼠标操作才补发。单独按下并松开仍按原顺序转发。
    fn route(
        &mut self,
        table: u32,
        key: KeyCode,
        down: bool,
        repeat: bool,
        mut send: impl FnMut(Operation),
    ) -> Option<usize> {
        if modifier(key) != 0 {
            if down {
                if !self.held.contains(&key) {
                    self.held.push(key);
                }
            } else if self.held.contains(&key) {
                if !self.consumed {
                    self.flush(&mut send);
                }
                self.held.retain(|k| *k != key);
                if self.sent.remove(&key)
                    && let Some(scan) = input::map_key_code(key)
                {
                    send(Operation::KeyReleased(scan));
                }
                if self.held.is_empty() {
                    self.consumed = false;
                }
            }
            return None;
        }
        if self.local.contains(&key) {
            if !down {
                self.local.remove(&key);
            }
            return None;
        }
        if down
            && let Some(combo) = self.combo()
            && let Some(name) = shortcut_name(key)
            && let Some(code) = keys::action(table, combo, name)
        {
            self.local.insert(key);
            self.consumed = true;
            return (!repeat).then_some(code);
        }
        if down {
            self.flush(&mut send);
        }
        if key == KeyCode::End && down && self.combo() == Some(keys::CTRL_ALT) {
            self.local.insert(key);
            if !repeat {
                for op in input::remote_ctrl_alt_del_operations() {
                    send(op);
                }
            }
            return None;
        }
        if let Some(scan) = input::map_key_code(key) {
            send(if down {
                Operation::KeyPressed(scan)
            } else {
                Operation::KeyReleased(scan)
            });
        }
        None
    }
}

impl ScreenView {
    pub(super) fn workspace_key(&mut self, event: &KeyEvent, key: KeyCode) -> bool {
        let Some(panel) = self.parent.filter(|_| self.sidecar) else {
            return false;
        };
        let hwnd = HWND(panel.get() as _);
        // SAFETY: 宿主面板来自本次会话。属性值仅表示数字编码，不解引用。
        let table = unsafe { GetPropW(hwnd, PCWSTR(keys::PROPERTY.as_ptr())) }.0 as u32;
        if table & keys::MARKER == 0 {
            return false;
        }
        let tx = &self.input_tx;
        let action = self.workspace_keys.route(
            table,
            key,
            event.state == ElementState::Pressed,
            event.repeat,
            |op| {
                let _ = tx.send(InputMessage::Operation(op));
            },
        );
        if let Some(action) = action {
            // SAFETY: 异步发送动作编号，不发送键值或内存地址。
            let _ = unsafe { PostMessageW(Some(hwnd), keys::MESSAGE, WPARAM(action), LPARAM(0)) };
        }
        true
    }
    pub(super) fn before_pointer(&mut self) {
        if !self.workspace_keys.held.is_empty() {
            let tx = &self.input_tx;
            self.workspace_keys.flush(|op| {
                let _ = tx.send(InputMessage::Operation(op));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;
    #[test]
    fn local_chord_never_sends_modifiers_or_repeats() {
        let t = keys::MARKER | (keys::chord(keys::CTRL_ALT, "PageDown").unwrap() << 14);
        let mut keyboard = Keyboard::default();
        let mut out = vec![];
        let mut route = |k, d, r| keyboard.route(t, k, d, r, |op| out.push(op));
        route(ControlLeft, true, false);
        route(AltLeft, true, false);
        assert_eq!(route(PageDown, true, false), Some(3));
        assert_eq!(route(PageDown, true, true), None);
        route(AltLeft, false, false);
        route(ControlLeft, false, false);
        route(PageDown, false, false);
        assert!(out.is_empty());
    }
    #[test]
    fn passes_disabled_f11_and_keeps_normal_shortcuts() {
        let mut k = Keyboard::default();
        let mut out = vec![];
        for (key, d) in [
            (F11, true),
            (F11, false),
            (ControlLeft, true),
            (KeyV, true),
            (KeyV, false),
            (ControlLeft, false),
        ] {
            assert_eq!(
                k.route(keys::MARKER, key, d, false, |op| out.push(op)),
                None
            );
        }
        assert_eq!(out.len(), 6);
        assert!(k.held.is_empty() && k.sent.is_empty());
    }
}
