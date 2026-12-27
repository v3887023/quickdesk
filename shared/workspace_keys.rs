//! 两个 Windows 进程共享的只读快捷键表。一个窗口属性原子更新，既不发送原始键盘事件，也不让画面线程同步等待 WebView。
pub const PROPERTY: &[u16] = &[
    81, 117, 105, 99, 107, 68, 101, 115, 107, 46, 75, 101, 121, 115, 46, 49, 0,
]; // QuickDesk.Keys.1
pub const MESSAGE: u32 = 0x8000 + 0x472;
pub const MARKER: u32 = 1 << 30;
pub const CTRL_ALT: u32 = 1;
pub const CTRL_SHIFT: u32 = 2;
pub const ALT_SHIFT: u32 = 3;
pub const KEYS: [&str; 16] = [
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
    "PageUp",
    "PageDown",
    "ArrowLeft",
    "ArrowRight",
];

// 四个动作各占 7 位，0 表示未绑定。28..29 位保存序号切换的修饰键。
pub fn chord(modifiers: u32, key: &str) -> Option<u32> {
    let index = KEYS.iter().position(|&k| k == key)? as u32;
    if modifiers > 3 || (modifiers == 0 && index >= 12) {
        return None;
    }
    Some(1 + 16 * modifiers + index)
}

pub fn action(table: u32, modifiers: u32, key: &str) -> Option<usize> {
    if table & MARKER == 0 {
        return None;
    }
    if let Some(digit) = key.strip_prefix("Digit") {
        let n = digit.parse::<usize>().ok()?;
        return ((1..=9).contains(&n) && modifiers != 0 && ((table >> 28) & 3) == modifiers)
            .then_some(n + 10);
    }
    let code = chord(modifiers, key)?;
    (0..4)
        .find(|i| (table >> (7 * i)) & 127 == code)
        .map(|i| i + 1)
}
