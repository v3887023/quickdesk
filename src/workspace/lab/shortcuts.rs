//! 工作区操作只使用当前窗口的顺序。连接内的屏幕编号不会随重新排序而改变。
use super::{keys, Id, Lab};
use crate::commands::AppBackend;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewWindow};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Bindings {
    fullscreen: String,
    previous: String,
    next: String,
    window: String,
    number: String,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            fullscreen: "F11".into(),
            previous: "Ctrl+Alt+PageUp".into(),
            next: "Ctrl+Alt+PageDown".into(),
            window: "Ctrl+Alt+F8".into(),
            number: "Ctrl+Alt".into(),
        }
    }
}

fn modifiers(text: &str) -> Result<u8> {
    match text {
        "" => Ok(0),
        "Ctrl" => Ok(keys::CTRL),
        "Alt" => Ok(keys::ALT),
        "Shift" => Ok(keys::SHIFT),
        "Ctrl+Alt" => Ok(keys::CTRL_ALT),
        "Ctrl+Shift" => Ok(keys::CTRL | keys::SHIFT),
        "Alt+Shift" => Ok(keys::ALT | keys::SHIFT),
        "Ctrl+Alt+Shift" => Ok(keys::CTRL_ALT | keys::SHIFT),
        _ => anyhow::bail!("无效的修饰键组合"),
    }
}

impl Bindings {
    pub fn load(app: &AppHandle) -> Self {
        let backend = app.state::<Arc<AppBackend>>();
        let value = backend.config.lock().unwrap().workspace_shortcuts.clone();
        serde_json::from_value::<Self>(value)
            .ok()
            .filter(|b| b.encode().is_ok())
            .unwrap_or_default()
    }

    pub fn encode(&self) -> Result<u64> {
        let number = modifiers(&self.number)?;
        ensure!(number != keys::SHIFT, "数字切换不能只使用 Shift");
        let mut table = keys::MARKER | u64::from(number) << keys::NUMBER_SHIFT;
        for (i, s) in [&self.fullscreen, &self.previous, &self.next, &self.window]
            .iter()
            .enumerate()
        {
            if s.is_empty() {
                continue;
            }
            let (prefix, key) = s.rsplit_once('+').unwrap_or(("", s.as_str()));
            ensure!(!s.starts_with('+'), "无效的快捷键");
            let mods = modifiers(prefix)?;
            let code = keys::chord(mods, key).context("不支持此快捷键")?;
            ensure!(
                keys::action(table, mods, key).is_none(),
                "多个动作使用了相同的快捷键"
            );
            table |= code << (i * keys::SLOT_BITS);
        }
        Ok(table)
    }
}

#[tauri::command]
pub(crate) fn set_workspace_shortcuts(
    app: AppHandle,
    window: WebviewWindow,
    raw: String,
) -> Result<(), String> {
    (|| -> Result<()> {
        ensure!(window.label() == "main", "请在 QuickDesk 设置中修改快捷键");
        ensure!(raw.len() <= 512, "快捷键设置过长");
        let next = serde_json::from_str::<Bindings>(&raw)?;
        next.encode()?;
        let backend = app.state::<Arc<AppBackend>>();
        {
            let mut config = backend.config.lock().unwrap();
            let mut updated = config.clone();
            updated.workspace_shortcuts = serde_json::to_value(&next)?;
            crate::config::save_config(&updated)?;
            *config = updated;
        }
        let _ = super::super::send(super::Request::RefreshShortcuts);
        crate::commands::emit_state_and_tray(&app, &backend);
        Ok(())
    })()
    .map_err(|error| error.to_string())
}

fn target(order: &[Id], active: Id, code: usize) -> Option<Id> {
    let at = order.iter().position(|&id| id == active)?;
    let slot = match code {
        2 => (at + order.len() - 1) % order.len(),
        3 => (at + 1) % order.len(),
        11..=19 => code - 11,
        _ => return None,
    };
    order.get(slot).copied()
}

impl Lab {
    pub async fn shortcut(&mut self, i: usize, code: usize) -> Result<()> {
        let f = &mut self.frames[i];
        if f.overlay != "none" || f.dragging.is_some() {
            return Ok(());
        }
        let focus = match code {
            1 => {
                f.toggle()?;
                i
            }
            4 => {
                let n = self.frames.len();
                let Some(j) = (1..n)
                    .map(|offset| (i + offset) % n)
                    .find(|&k| self.frames[k].shown && !self.frames[k].tabs.order.is_empty())
                else {
                    return Ok(());
                };
                let next = &self.frames[j].web;
                if next.is_minimized()? {
                    next.unminimize()?;
                }
                next.set_focus()?;
                self.touch(j);
                j
            }
            _ => {
                let Some(id) = target(&f.tabs.order, f.tabs.active, code) else {
                    return Ok(());
                };
                self.select(i, id)?;
                i
            }
        };
        self.refresh(Some(focus)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_follow_visual_order_and_wrap() {
        let order = [92, 7, 103];
        assert_eq!(target(&order, 92, 2), Some(103));
        assert_eq!(target(&order, 103, 3), Some(92));
        assert_eq!(target(&order, 103, 12), Some(7));
        assert_eq!(target(&order, 103, 14), None);
        assert_eq!(target(&[], 103, 2), None);
    }
    #[test]
    fn mappings_validate_and_disable() {
        let mut b = Bindings::default();
        let t = b.encode().unwrap();
        assert_eq!(keys::action(t, 0, "F11"), Some(1));
        assert_eq!(keys::action(t, keys::CTRL_ALT, "PageDown"), Some(3));
        assert_eq!(keys::action(t, keys::CTRL_ALT, "Digit9"), Some(19));
        assert_eq!(keys::action(t, keys::CTRL_ALT, "F8"), Some(4));
        b.next = b.previous.clone();
        assert!(b.encode().is_err());
        b.next = "Ctrl+Alt+End".into();
        assert!(b.encode().is_err());
        b.next = "Ctrl+Alt+Digit1".into();
        assert!(b.encode().is_err());
        b.next = "Ctrl+Shift+ArrowLeft".into();
        b.fullscreen = "Ctrl+Alt+KeyF".into();
        b.number.clear();
        let t = b.encode().unwrap();
        assert_eq!(keys::action(t, 0, "F11"), None);
        assert_eq!(keys::action(t, keys::CTRL_ALT, "Digit1"), None);
        assert_eq!(keys::action(t, keys::CTRL_ALT, "KeyF"), Some(1));
        assert_eq!(
            keys::action(t, keys::CTRL | keys::SHIFT, "ArrowLeft"),
            Some(3)
        );
    }
}
