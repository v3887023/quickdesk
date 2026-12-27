use super::{native, Frame, Id, Lab};
use anyhow::{ensure, Result};

impl Lab {
    fn destination(&self, p: (i32, i32)) -> Option<(usize, usize)> {
        self.frames
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.hit(p).map(|slot| (i, slot)))
            .max_by_key(|&(i, _)| self.frames[i].recent)
    }

    fn mark(&mut self, dest: Option<(usize, usize)>) -> bool {
        let mut changed = false;
        for (i, f) in self.frames.iter_mut().enumerate() {
            let slot = dest.filter(|&(j, _)| i == j).map(|(_, n)| n);
            changed |= f.drop_slot != slot;
            f.drop_slot = slot;
        }
        changed
    }

    pub fn hint(&mut self) {
        if self.frames.iter().any(|f| f.dragging.is_some()) {
            let dest = native::cursor().and_then(|p| self.destination(p));
            if self.mark(dest) {
                let _ = self.broadcast();
            }
        }
    }

    pub async fn drag_end(&mut self, i: usize, point: Option<(i32, i32)>) -> Result<()> {
        let Some(id) = self.frames[i].dragging.take() else {
            return Ok(());
        };
        self.mark(None);
        if point.is_some() {
            self.move_tab(i, id, point).await
        } else {
            self.refresh(Some(i)).await
        }
    }

    pub async fn move_tab(&mut self, src: usize, id: Id, point: Option<(i32, i32)>) -> Result<()> {
        ensure!(self.frames[src].tabs.contains(id), "标签已移动");
        let dest = point.and_then(|p| self.destination(p));
        let f = &mut self.frames[src];
        f.overlay("none");
        let target = match dest {
            Some((i, slot)) if i == src => {
                f.tabs.reorder(id, slot);
                i
            }
            Some((i, slot)) => {
                f.tabs.remove(id);
                self.frames[i].tabs.insert(id, slot);
                i
            }
            None if f.tabs.order.len() == 1 => src,
            None => {
                let at =
                    point.or_else(|| f.web.outer_position().ok().map(|p| (p.x + 140, p.y + 88)));
                let next = Frame::create(&self.app, vec![id], false, at)?;
                f.tabs.remove(id);
                self.frames.push(next);
                self.frames.len() - 1
            }
        };
        self.touch(target);
        if self.frames[target].shown {
            self.frames[target].web.set_focus()?;
        }
        self.refresh(Some(target)).await
    }

    // 一次关窗可能同时涉及多台设备。逐台决定并回还是断开，保留接收窗口原先的活动标签。
    pub fn close_frame(&mut self, i: usize) {
        let order = std::mem::take(&mut self.frames[i].tabs.order);
        self.frames[i].tabs.active = 0;
        self.frames[i].dragging = None;
        self.mark(None);
        let mut stop = vec![];
        let mut destinations = std::collections::HashMap::new();
        for (key, s) in &self.sessions {
            match on_close(&order, &s.screens, |id| self.location(id)) {
                OnClose::Keep => {}
                OnClose::Disconnect => stop.push(key.clone()),
                OnClose::Rejoin(dest) => {
                    for &id in &s.screens {
                        destinations.insert(id, dest);
                    }
                }
            }
        }
        // 不按 HashMap 的设备迭代顺序重新分组，保留多台设备交错的标签顺序。
        for id in order {
            if let Some(&dest) = destinations.get(&id) {
                self.frames[dest].tabs.order.push(id);
            }
        }
        for key in stop {
            self.remove(&key, false);
        }
    }
}

#[derive(Debug, PartialEq)]
enum OnClose {
    Keep,
    Disconnect,
    Rejoin(usize),
}

fn on_close(order: &[Id], screens: &[Id], remaining: impl Fn(Id) -> Option<usize>) -> OnClose {
    if !screens.iter().any(|id| order.contains(id)) {
        return OnClose::Keep;
    }
    match screens.iter().copied().find_map(remaining) {
        Some(i) => OnClose::Rejoin(i),
        None => OnClose::Disconnect,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_window_closes_only_complete_connections() {
        // 窗口内有 A 的副屏、B 的全部屏幕、空白页和 C 的主屏。D 仍在登录。
        let order = [2, 3, 9, 5, 4];
        let remaining = |id| match id {
            1 => Some(0),
            6 => Some(1),
            _ => None,
        };
        assert_eq!(on_close(&order, &[1, 2], remaining), OnClose::Rejoin(0));
        assert_eq!(on_close(&order, &[3, 4], remaining), OnClose::Disconnect);
        assert_eq!(on_close(&order, &[5, 6], remaining), OnClose::Rejoin(1));
        assert_eq!(on_close(&order, &[7, 8], remaining), OnClose::Keep);
    }
}
