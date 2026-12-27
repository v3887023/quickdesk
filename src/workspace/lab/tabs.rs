//! 标签 ID 在本次运行内不复用。屏幕序号只在对应会话内有效，不能拿来定位窗口中的标签。
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) type Id = usize;
pub(super) fn fresh() -> Id {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub(super) struct Strip {
    pub order: Vec<Id>,
    pub active: Id,
}

impl Strip {
    pub fn new(ids: Vec<Id>) -> Self {
        Self {
            active: ids[0],
            order: ids,
        }
    }

    pub fn contains(&self, id: Id) -> bool {
        self.order.contains(&id)
    }

    // 接入新连接时只替换发起选择设备的空白页。设备列表直接连接则追加在末尾。
    pub fn join(&mut self, ids: &[Id], replace: Option<Id>) {
        let slot = replace.and_then(|id| self.order.iter().position(|&t| t == id));
        let start = slot.unwrap_or(self.order.len());
        self.order.splice(
            start..start + usize::from(slot.is_some()),
            ids.iter().copied(),
        );
        self.active = ids[0];
    }

    pub fn remove(&mut self, id: Id) -> Option<usize> {
        let slot = self.order.iter().position(|&t| t == id)?;
        self.order.remove(slot);
        if self.active == id {
            // 0 标记待回收的窗口。迁移完成前父窗口仍需存活。
            self.active = self
                .order
                .get(slot)
                .or_else(|| self.order.last())
                .copied()
                .unwrap_or(0);
        }
        Some(slot)
    }

    pub fn insert(&mut self, id: Id, slot: usize) {
        self.order.insert(slot.min(self.order.len()), id);
        self.active = id;
    }

    pub fn reorder(&mut self, id: Id, slot: usize) {
        if let Some(from) = self.remove(id) {
            self.insert(id, slot - usize::from(slot > from));
        }
    }

    pub fn append_screens(&mut self, primary: Id, added: &[Id]) {
        if !added.is_empty() {
            if let Some(at) = self.order.iter().position(|&id| id == primary) {
                self.order.splice(at + 1..at + 1, added.iter().copied());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_only_the_selected_blank() {
        let mut s = Strip::new(vec![1, 2, 3]);
        s.join(&[4, 5], Some(2));
        assert_eq!(s.order, [1, 4, 5, 3]);
        assert_eq!(s.active, 4);
        s.join(&[6], Some(2));
        assert_eq!(s.order, [1, 4, 5, 3, 6]);
    }
    #[test]
    fn mixed_tabs_preserve_identity_and_selection() {
        let mut a = Strip::new(vec![1, 2, 3]);
        let mut b = Strip::new(vec![4, 5]);
        a.reorder(3, 0);
        a.remove(3);
        b.insert(3, 1);
        b.reorder(4, 3);
        assert_eq!(a.order, [1, 2]);
        assert_eq!(b.order, [3, 5, 4]);
        b.remove(4);
        assert_eq!(b.active, 5);
        b.remove(3);
        assert_eq!(b.active, 5);
        b.remove(5);
        assert_eq!(b.active, 0);
    }
}
