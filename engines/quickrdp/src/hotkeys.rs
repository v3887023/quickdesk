//! 全屏画面获得焦点时，在 Windows 分发全局热键前处理远端系统键和功能键。
use ironrdp::input::{Operation, Scancode};

const VK_TAB: u32 = 0x09;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_F1: u32 = 0x70;
const VK_F4: u32 = 0x73;
const VK_F11: u32 = 0x7A;
const VK_F12: u32 = 0x7B;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const VK_LMENU: u32 = 0xA4;
const VK_RMENU: u32 = 0xA5;

fn is_win(vk: u32) -> bool {
    matches!(vk, VK_LWIN | VK_RWIN)
}
fn is_alt(vk: u32) -> bool {
    matches!(vk, VK_MENU | VK_LMENU | VK_RMENU)
}
fn is_shift(vk: u32) -> bool {
    matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT)
}
fn is_ctrl(vk: u32) -> bool {
    matches!(vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL)
}

fn function_key(vk: u32) -> Option<usize> {
    (VK_F1..=VK_F12)
        .contains(&vk)
        .then(|| (vk - VK_F1) as usize)
}

fn forward(
    vk: u32,
    fullscreen: bool,
    remote_win: bool,
    alt: bool,
    ctrl: bool,
    standalone: bool,
) -> bool {
    if is_win(vk) || remote_win || (alt && vk == VK_TAB) {
        return fullscreen;
    }
    if standalone
        && ((alt && matches!(vk, VK_ESCAPE | VK_F4 | VK_SPACE)) || (ctrl && vk == VK_ESCAPE))
    {
        return true;
    }
    fullscreen && function_key(vk).is_some() && !(standalone && vk == VK_F11)
}

fn key_operation(scan: u8, extended: bool, down: bool) -> Operation {
    let code = Scancode::from_u8(extended, scan);
    if down {
        Operation::KeyPressed(code)
    } else {
        Operation::KeyReleased(code)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::{app::keys, input::InputMessage};
    use std::{cell::RefCell, collections::HashMap, sync::mpsc::Sender};
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            UI::WindowsAndMessaging::{
                CallNextHookEx, GUITHREADINFO, GetGUIThreadInfo, GetPropW, HHOOK, KBDLLHOOKSTRUCT,
                LLKHF_EXTENDED, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
                WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
            },
        },
        core::PCWSTR,
    };

    struct Window {
        high: Option<u16>,
        panel: Option<isize>,
        fullscreen: bool,
        tx: Sender<InputMessage>,
    }

    #[derive(Clone, Copy)]
    struct Key {
        vk: u32,
        scan: u8,
        extended: bool,
    }

    impl Key {
        fn send(self, tx: &Sender<InputMessage>, down: bool) {
            let _ = tx.send(InputMessage::Operation(key_operation(
                self.scan,
                self.extended,
                down,
            )));
        }
    }

    struct Captured {
        window: isize,
        key: Key,
        pass_release: bool,
    }

    #[derive(Default)]
    struct State {
        hook: Option<HHOOK>,
        windows: HashMap<isize, Window>,
        held: Vec<Key>,
        captured: HashMap<u32, Captured>,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
    }

    impl State {
        fn route(&mut self, key: Key, down: bool, focus: isize) -> bool {
            if !down {
                self.held.retain(|held| held.vk != key.vk);
                if let Some(captured) = self.captured.remove(&key.vk) {
                    if let Some(window) = self.windows.get(&captured.window) {
                        captured.key.send(&window.tx, false);
                    }
                    return !captured.pass_release;
                }
                return false;
            }
            let alt = self.held.iter().any(|held| is_alt(held.vk));
            let ctrl = self.held.iter().any(|held| is_ctrl(held.vk));
            let remote_win = self
                .captured
                .values()
                .any(|held| held.window == focus && is_win(held.key.vk));
            if (is_alt(key.vk) || is_ctrl(key.vk) || is_shift(key.vk) || is_win(key.vk))
                && !self.held.iter().any(|held| held.vk == key.vk)
            {
                self.held.push(key);
            }
            if let Some(captured) = self.captured.get(&key.vk) {
                return !captured.pass_release;
            }
            let Some(window) = self.windows.get(&focus) else {
                return false;
            };
            let (fullscreen, bindings) = match window.panel {
                Some(panel) => {
                    // SAFETY: the registered panel belongs to this embedded renderer.
                    let value =
                        unsafe { GetPropW(HWND(panel as _), PCWSTR(keys::PROPERTY.as_ptr())) };
                    let bindings = value.0 as usize as u64;
                    (bindings & keys::FULLSCREEN_SYSTEM_KEYS != 0, bindings)
                }
                None => (window.fullscreen, 0),
            };
            if !forward(
                key.vk,
                fullscreen,
                remote_win,
                alt,
                ctrl,
                window.panel.is_none(),
            ) {
                return false;
            }

            if !remote_win && let Some(index) = function_key(key.vk) {
                let shift = self.held.iter().any(|held| is_shift(held.vk));
                let modifiers = (if ctrl { keys::CTRL } else { 0 })
                    | (if alt { keys::ALT } else { 0 })
                    | (if shift { keys::SHIFT } else { 0 });
                if keys::action(bindings, modifiers, keys::KEYS[index]).is_some() {
                    // A configured QuickDesk action is handled by the workspace keyboard.
                    return false;
                }
            }

            if (alt && key.vk == VK_TAB) || is_win(key.vk) || function_key(key.vk).is_some() {
                // The embedded keyboard defers modifiers until it sees an ordinary key.
                // Deliver held modifiers before the system key, then let their real ups
                // also clear the renderer's deferred keyboard state.
                for held in self.held.iter().filter(|held| !is_win(held.vk)) {
                    self.captured.entry(held.vk).or_insert_with(|| {
                        held.send(&window.tx, true);
                        Captured {
                            window: focus,
                            key: *held,
                            pass_release: true,
                        }
                    });
                }
            }
            key.send(&window.tx, true);
            self.captured.insert(
                key.vk,
                Captured {
                    window: focus,
                    key,
                    pass_release: false,
                },
            );
            true
        }
    }

    fn decode(high: &mut Option<u16>, unit: u16) -> Option<char> {
        let last = high.take();
        match unit {
            0xd800..=0xdbff => {
                *high = Some(unit);
                None
            }
            0xdc00..=0xdfff => char::decode_utf16([last?, unit]).next()?.ok(),
            _ => char::from_u32(unit.into()),
        }
    }

    #[test]
    fn packet_code_units() {
        let sample = "RELAY 6|Y 你好😀";
        let mut high = None;
        assert_eq!(
            sample
                .encode_utf16()
                .filter_map(|unit| decode(&mut high, unit))
                .collect::<String>(),
            sample
        );
        assert_eq!(decode(&mut high, 0xde00), None);
        assert_eq!(decode(&mut high, 0xd83d), None);
        assert_eq!(decode(&mut high, 89), Some('Y'));
    }

    unsafe extern "system" fn callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let message = wparam.0 as u32;
            let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
            if down || matches!(message, WM_KEYUP | WM_SYSKEYUP) {
                // SAFETY: WH_KEYBOARD_LL supplies this pointer for the current callback.
                let raw = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
                let key = Key {
                    vk: raw.vkCode,
                    scan: raw.scanCode as u8,
                    extended: raw.flags.contains(LLKHF_EXTENDED),
                };
                let mut info = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                let focus = if unsafe { GetGUIThreadInfo(0, &mut info) }.is_ok() {
                    info.hwndFocus.0 as isize
                } else {
                    0
                };
                let captured = STATE
                    .try_with(|state| {
                        state.try_borrow_mut().is_ok_and(|mut state| {
                            // VK_PACKET carries a UTF-16 unit, not an 8-bit scan code.
                            if key.vk
                                == u32::from(
                                    windows::Win32::UI::Input::KeyboardAndMouse::VK_PACKET.0,
                                )
                            {
                                let Some(window) = state.windows.get_mut(&focus) else {
                                    return false;
                                };
                                if down
                                    && let Some(c) = decode(&mut window.high, raw.scanCode as u16)
                                {
                                    for op in [
                                        Operation::UnicodeKeyPressed(c),
                                        Operation::UnicodeKeyReleased(c),
                                    ] {
                                        let _ = window.tx.send(InputMessage::Operation(op));
                                    }
                                }
                                return true;
                            }
                            if down && let Some(window) = state.windows.get_mut(&focus) {
                                window.high = None;
                            }
                            state.route(key, down, focus)
                        })
                    })
                    .unwrap_or(false);
                if captured {
                    return LRESULT(1);
                }
            }
        }
        // SAFETY: Preserve the current hook chain for keys that remain local.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    pub struct HotkeyHook {
        hwnd: isize,
    }

    pub(crate) fn local_win_down() -> bool {
        STATE.with(|state| {
            let state = state.borrow();
            state
                .held
                .iter()
                .any(|key| is_win(key.vk) && !state.captured.contains_key(&key.vk))
        })
    }

    impl HotkeyHook {
        pub fn install(
            hwnd: isize,
            panel: Option<isize>,
            fullscreen: bool,
            tx: Sender<InputMessage>,
        ) -> Option<Self> {
            STATE.with(|state| {
                let mut state = state.borrow_mut();
                if state.hook.is_none() {
                    // SAFETY: a low-level keyboard hook runs on this UI thread.
                    match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), None, 0) } {
                        Ok(hook) => state.hook = Some(hook),
                        Err(error) => {
                            tracing::warn!(%error, "无法接管全屏系统快捷键");
                            return None;
                        }
                    }
                }
                state.windows.insert(
                    hwnd,
                    Window {
                        high: None,
                        panel,
                        fullscreen,
                        tx,
                    },
                );
                Some(Self { hwnd })
            })
        }

        pub fn set_fullscreen(&self, fullscreen: bool) {
            STATE.with(|state| {
                if let Some(window) = state.borrow_mut().windows.get_mut(&self.hwnd) {
                    window.fullscreen = fullscreen;
                }
            })
        }
    }

    impl Drop for HotkeyHook {
        fn drop(&mut self) {
            let hook = STATE
                .try_with(|state| {
                    let mut state = state.borrow_mut();
                    state.windows.remove(&self.hwnd);
                    if state.windows.is_empty() {
                        state.held.clear();
                        state.captured.clear();
                        state.hook.take()
                    } else {
                        None
                    }
                })
                .ok()
                .flatten();
            if let Some(hook) = hook {
                // SAFETY: this is the sole owning registration for the desktop hook.
                let _ = unsafe { UnhookWindowsHookEx(hook) };
            }
        }
    }
}

#[cfg(windows)]
pub use self::platform::HotkeyHook;
#[cfg(windows)]
pub(crate) use self::platform::local_win_down;

#[cfg(not(windows))]
pub struct HotkeyHook;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_and_alt_tab_only_forward_in_fullscreen() {
        for standalone in [false, true] {
            assert!(!forward(VK_LWIN, false, false, false, false, standalone));
            assert!(!forward(VK_TAB, false, false, true, false, standalone));
            assert!(forward(VK_LWIN, true, false, false, false, standalone));
            assert!(forward(VK_TAB, true, false, true, false, standalone));
            assert!(forward(0x52, true, true, false, false, standalone));
            assert!(!forward(0x52, true, false, false, false, standalone));
            assert!(!forward(VK_TAB, true, false, false, false, standalone));
        }
    }

    #[test]
    fn standalone_keeps_existing_system_combinations() {
        assert!(forward(VK_F4, false, false, true, false, true));
        assert!(forward(VK_ESCAPE, false, false, false, true, true));
        assert!(!forward(VK_SPACE, true, false, true, false, false));
    }

    #[test]
    fn captures_function_keys_only_in_fullscreen() {
        for standalone in [false, true] {
            assert!(forward(VK_F1, true, false, false, false, standalone));
            assert!(!forward(VK_F1, false, false, false, false, standalone));
            assert!(forward(VK_F1 + 1, true, false, true, false, standalone));
            assert!(!forward(VK_F1 + 1, false, false, false, false, standalone));
        }
        assert!(!forward(VK_F11, true, false, false, false, true));
        assert!(forward(VK_F11, true, false, false, false, false));
    }
}
