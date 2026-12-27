//! 编码在一个 Windows 面板属性中，宿主更新与 QuickRDP 读取不需要跨进程同步。
pub const PROPERTY: &[u16] = &[
    81, 117, 105, 99, 107, 68, 101, 115, 107, 46, 75, 101, 121, 115, 46, 50, 0,
]; // QuickDesk.Keys.2
pub const MESSAGE: u32 = 0x8000 + 0x472;
pub const CTRL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;
pub const CTRL_ALT: u8 = CTRL | ALT;
pub const SLOT_BITS: usize = 10;
pub const NUMBER_SHIFT: usize = 4 * SLOT_BITS;
pub const MARKER: u64 = 1 << (NUMBER_SHIFT + 3);
pub const FULLSCREEN_SYSTEM_KEYS: u64 = MARKER << 1;
pub const KEYS: [&str; 64] = [
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "KeyA",
    "KeyB",
    "KeyC",
    "KeyD",
    "KeyE",
    "KeyF",
    "KeyG",
    "KeyH",
    "KeyI",
    "KeyJ",
    "KeyK",
    "KeyL",
    "KeyM",
    "KeyN",
    "KeyO",
    "KeyP",
    "KeyQ",
    "KeyR",
    "KeyS",
    "KeyT",
    "KeyU",
    "KeyV",
    "KeyW",
    "KeyX",
    "KeyY",
    "KeyZ",
    "Digit0",
    "Digit1",
    "Digit2",
    "Digit3",
    "Digit4",
    "Digit5",
    "Digit6",
    "Digit7",
    "Digit8",
    "Digit9",
    "PageUp",
    "PageDown",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "ArrowDown",
    "Home",
    "End",
    "Insert",
    "Delete",
    "Minus",
    "Equal",
    "Comma",
    "Period",
    "Slash",
    "Backslash",
];

pub fn chord(modifiers: u8, key: &str) -> Option<u64> {
    let index = KEYS.iter().position(|&k| k == key)?;
    let function = index < 12;
    let printable = (12..48).contains(&index) || index >= 58;
    if modifiers > 7
        || (modifiers == 0 && !function)
        || (modifiers == SHIFT && printable)
        || (modifiers & ALT != 0 && key == "F4")
        || (modifiers == CTRL_ALT && key == "End")
    {
        return None;
    }
    Some(1 + 64 * u64::from(modifiers) + index as u64)
}

pub fn action(table: u64, modifiers: u8, key: &str) -> Option<usize> {
    if table & MARKER == 0 {
        return None;
    }
    if modifiers != 0 && (table >> NUMBER_SHIFT) & 7 == u64::from(modifiers) {
        if let Some(digit) = key
            .strip_prefix("Digit")
            .and_then(|digit| digit.parse::<usize>().ok())
        {
            if (1..=9).contains(&digit) {
                return Some(digit + 10);
            }
        }
    }
    let code = chord(modifiers, key)?;
    (0..4)
        .find(|i| (table >> (SLOT_BITS * i)) & ((1 << SLOT_BITS) - 1) == code)
        .map(|i| i + 1)
}
