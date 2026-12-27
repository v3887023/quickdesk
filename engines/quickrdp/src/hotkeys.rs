//! 本机系统热键转发（Windows 低级键盘钩子）。
//!
//! 普通窗口收不到被 Windows 外壳优先处理的组合键（Win 键、Win+R、Alt+Tab、Alt+F4、
//! Ctrl+Esc 等）。当 QuickRDP 窗口位于前台时，这里用 `WH_KEYBOARD_LL` 钩子截获这些按键，
//! 直接以 RDP 扫描码发给远端会话并吞掉本地事件，使全屏/窗口模式下都能操作被控电脑的系统热键。
//!
//! 本地多屏切换快捷键（Ctrl+Alt+1..9 等）不含 Win/Alt+Tab 等组合，仍走 winit 事件处理，
//! 因此优先于远端；`Ctrl+Alt+Delete` 属于系统安全序列无法钩取，改由 `Ctrl+Alt+End` 映射。

use ironrdp::input::{Operation, Scancode};

// 虚拟键码（只列出热键判定需要的按键）。
const VK_TAB: u32 = 0x09;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_F4: u32 = 0x73;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const VK_LMENU: u32 = 0xA4;
const VK_RMENU: u32 = 0xA5;

/// 低级钩子追踪到的修饰键状态。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ModifierState {
    pub win: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// 是否为 Win 键本身（左/右）。
fn is_win_key(vk: u32) -> bool {
    vk == VK_LWIN || vk == VK_RWIN
}

/// 更新修饰键状态（无论事件是否被吞掉都要调用，保持状态与物理键盘一致）。
pub fn apply_modifier_transition(state: &mut ModifierState, vk: u32, pressed: bool) {
    match vk {
        VK_LWIN | VK_RWIN => state.win = pressed,
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => state.ctrl = pressed,
        VK_MENU | VK_LMENU | VK_RMENU => state.alt = pressed,
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => state.shift = pressed,
        _ => {}
    }
}

/// 该按键事件是否应被本地吞掉并直接转发到远端。
///
/// - Win 键本身，以及 Win 按下期间的所有按键（Win+R、Win+D、Win+E、Win+L……）；
/// - Alt 按下期间的 Tab / Esc / F4 / Space（本地会切窗口、关窗口、弹系统菜单）；
/// - Ctrl 按下期间的 Esc（本地会打开开始菜单、任务管理器）。
pub fn should_forward_to_remote(state: ModifierState, vk: u32) -> bool {
    if is_win_key(vk) || state.win {
        return true;
    }
    if state.alt && matches!(vk, VK_TAB | VK_ESCAPE | VK_F4 | VK_SPACE) {
        return true;
    }
    if state.ctrl && vk == VK_ESCAPE {
        return true;
    }
    false
}

/// 把钩子收到的按键事件转成 RDP 操作（扫描码取自 `KBDLLHOOKSTRUCT`）。
pub fn hook_key_operation(scan_code: u8, extended: bool, pressed: bool) -> Operation {
    let scancode = Scancode::from_u8(extended, scan_code);
    if pressed {
        Operation::KeyPressed(scancode)
    } else {
        Operation::KeyReleased(scancode)
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::mpsc::Sender;
    use std::sync::{Mutex, OnceLock};

    use tracing::{info, warn};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
        SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    use super::{
        ModifierState, apply_modifier_transition, hook_key_operation, should_forward_to_remote,
    };
    use crate::input::InputMessage;

    struct HookShared {
        hwnd: isize,
        input_tx: Sender<InputMessage>,
        modifiers: ModifierState,
    }

    static SHARED: OnceLock<Mutex<Option<HookShared>>> = OnceLock::new();

    unsafe extern "system" fn keyboard_hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 {
            // SAFETY: WH_KEYBOARD_LL 回调的 lparam 指向系统提供的有效 KBDLLHOOKSTRUCT。
            let keyboard = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let message = wparam.0 as u32;
            let pressed = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
            let released = matches!(message, WM_KEYUP | WM_SYSKEYUP);
            if pressed || released {
                // SAFETY: GetForegroundWindow 可随时调用。
                let foreground = unsafe { GetForegroundWindow() };
                if let Some(shared) = SHARED.get()
                    && let Ok(mut guard) = shared.lock()
                    && let Some(shared) = guard.as_mut()
                {
                    let is_our_window = foreground.0 as isize == shared.hwnd;
                    let forward = is_our_window
                        && should_forward_to_remote(shared.modifiers, keyboard.vkCode);
                    apply_modifier_transition(&mut shared.modifiers, keyboard.vkCode, pressed);
                    if forward {
                        let extended = keyboard.flags.contains(LLKHF_EXTENDED);
                        let operation =
                            hook_key_operation(keyboard.scanCode as u8, extended, pressed);
                        let _ = shared.input_tx.send(InputMessage::Operation(operation));
                        return LRESULT(1);
                    }
                }
            }
        }
        // SAFETY: 未处理的按键交还给钩子链，由系统与其他应用继续处理。
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// 系统热键钩子守卫；Drop 时卸载钩子。
    pub struct HotkeyHook {
        hook: HHOOK,
    }

    impl HotkeyHook {
        /// 为指定窗口（HWND）安装低级键盘钩子；被吞掉的键通过 `input_tx` 发到会话线程。
        ///
        /// 钩子回调在本线程（winit 主线程）的消息循环中执行。
        pub fn install(hwnd: isize, input_tx: Sender<InputMessage>) -> Option<Self> {
            let shared = SHARED.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = shared.lock() {
                *guard = Some(HookShared {
                    hwnd,
                    input_tx,
                    modifiers: ModifierState::default(),
                });
            }
            // SAFETY: WH_KEYBOARD_LL 无需模块句柄；线程 ID 为 0 表示监听当前桌面。
            match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0) } {
                Ok(hook) => {
                    info!("已安装低级键盘钩子（Win+R / Alt+Tab 等系统热键将转发到远端）");
                    Some(Self { hook })
                }
                Err(error) => {
                    if let Ok(mut guard) = shared.lock() {
                        *guard = None;
                    }
                    warn!(%error, "安装低级键盘钩子失败，系统热键仍由本机处理");
                    None
                }
            }
        }
    }

    impl Drop for HotkeyHook {
        fn drop(&mut self) {
            // SAFETY: hook 由 SetWindowsHookExW 返回，仅在此处卸载一次。
            let _ = unsafe { UnhookWindowsHookEx(self.hook) };
            if let Some(shared) = SHARED.get()
                && let Ok(mut guard) = shared.lock()
            {
                *guard = None;
            }
        }
    }
}

#[cfg(windows)]
pub use self::platform::HotkeyHook;

/// 非 Windows 平台没有系统快捷键拦截，提供空实现保持接口一致。
#[cfg(not(windows))]
#[derive(Debug)]
pub struct HotkeyHook;

#[cfg(not(windows))]
impl HotkeyHook {
    pub fn install(
        _hwnd: isize,
        _input_tx: std::sync::mpsc::Sender<crate::input::InputMessage>,
    ) -> Option<Self> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_win_and_system_shortcuts() {
        // Win 键本身。
        assert!(should_forward_to_remote(ModifierState::default(), VK_LWIN));
        // Win 保持按下时的任意键（Win+R / Win+D / Win+E ...）。
        let win = ModifierState {
            win: true,
            ..Default::default()
        };
        assert!(should_forward_to_remote(win, 0x52)); // R
        assert!(should_forward_to_remote(win, 0x45)); // E
        assert!(should_forward_to_remote(win, 0x44)); // D
        // Alt+Tab / Alt+Esc / Alt+F4 / Alt+Space / Alt+Shift+Tab。
        let alt = ModifierState {
            alt: true,
            ..Default::default()
        };
        assert!(should_forward_to_remote(alt, VK_TAB));
        assert!(should_forward_to_remote(alt, VK_ESCAPE));
        assert!(should_forward_to_remote(alt, VK_F4));
        assert!(should_forward_to_remote(alt, VK_SPACE));
        // Ctrl+Esc / Ctrl+Shift+Esc。
        let ctrl = ModifierState {
            ctrl: true,
            ..Default::default()
        };
        assert!(should_forward_to_remote(ctrl, VK_ESCAPE));
    }

    #[test]
    fn passes_through_normal_keys_and_modifiers() {
        assert!(!should_forward_to_remote(ModifierState::default(), 0x52)); // 普通 R
        let ctrl = ModifierState {
            ctrl: true,
            ..Default::default()
        };
        assert!(!should_forward_to_remote(ctrl, 0x43)); // Ctrl+C
        let alt = ModifierState {
            alt: true,
            ..Default::default()
        };
        assert!(!should_forward_to_remote(alt, 0x25)); // Alt+Left（应用内后退）
        assert!(!should_forward_to_remote(ModifierState::default(), VK_TAB)); // 普通 Tab
    }

    #[test]
    fn tracks_modifier_transitions() {
        let mut state = ModifierState::default();
        apply_modifier_transition(&mut state, VK_LWIN, true);
        assert!(state.win);
        apply_modifier_transition(&mut state, VK_LCONTROL, true);
        assert!(state.ctrl);
        apply_modifier_transition(&mut state, VK_RMENU, true);
        assert!(state.alt);
        apply_modifier_transition(&mut state, VK_LSHIFT, true);
        assert!(state.shift);
        apply_modifier_transition(&mut state, VK_LWIN, false);
        apply_modifier_transition(&mut state, VK_LCONTROL, false);
        apply_modifier_transition(&mut state, VK_RMENU, false);
        apply_modifier_transition(&mut state, VK_LSHIFT, false);
        assert_eq!(state, ModifierState::default());
    }

    #[test]
    fn converts_hook_key_to_rdp_scancode() {
        // Win+R：R 的扫描码 0x13，非扩展键。
        let pressed = hook_key_operation(0x13, false, true);
        assert!(matches!(
            pressed,
            Operation::KeyPressed(sc) if sc == Scancode::from_u8(false, 0x13)
        ));
        // 左 Win 键：扩展扫描码 0x5B。
        let released = hook_key_operation(0x5B, true, false);
        assert!(matches!(
            released,
            Operation::KeyReleased(sc) if sc == Scancode::from_u8(true, 0x5B)
        ));
    }
}
