//! The files whose changes are open, in the order of their tabs.

use gpui_kit::Context;

use super::Changes;

impl Changes {
    pub(super) fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.opened.len() {
            return;
        }
        let closed = self.opened.remove(ix);
        if self.picked.as_ref() == Some(&closed) {
            let next = self
                .opened
                .get(ix)
                .or_else(|| ix.checked_sub(1).and_then(|i| self.opened.get(i)))
                .cloned();
            self.pick(next, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from != to && from.max(to) < self.opened.len() {
            let doc = self.opened.remove(from);
            self.passing.take_if(|passing| *passing == doc);
            self.opened.insert(to, doc);
            cx.notify();
        }
    }
}
