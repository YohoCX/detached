//! The files whose changes are open, in the order of their tabs.

use gpui_kit::Context;
use kernel::ui_state;
use kit::fmt::natural;

use super::{Changes, place};
use crate::sessions::changed::ChangedFile;

impl Changes {
    /// Goes `by` files up or down the list, also from one that has gone from it.
    pub(super) fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let all = self.repos.iter().filter(|repo| self.shows(repo));
        let all: Vec<_> = all.filter_map(|r| self.found(r, cx)).flatten().collect();
        let repo_at = |repo: &str| self.repos.iter().position(|r| r.path == repo);
        let to = self.picked.as_ref().map_or(0, |doc| {
            if let Some(at) = all.iter().position(|f| f.doc == *doc) {
                return at.saturating_add_signed(by);
            }
            let at = repo_at(&doc.repo);
            let comes_after = |f: &ChangedFile| {
                repo_at(&f.doc.repo)
                    .cmp(&at)
                    .then_with(|| natural(&f.doc.path, &doc.path))
                    .is_gt()
            };
            let next = all.iter().position(comes_after).unwrap_or(all.len());
            let last = all.len().saturating_sub(1);
            next.saturating_add_signed(by.min(0)).min(last)
        });
        if let Some(file) = all.get(to) {
            self.pick(Some(file.doc.clone()), cx);
        }
    }

    /// What was marked as seen before its lines were counted takes the count.
    pub(super) fn count_seen(&self, cx: &mut Context<Self>) {
        let mut all = self.seen(cx);
        let mut late = false;
        for file in self.all(cx).iter().filter(|f| f.lines.is_some()) {
            if let Some(at @ None) = all.get_mut(&place(file)) {
                (*at, late) = (file.lines, true);
            }
        }
        if late {
            ui_state::set(&self.of, all, cx);
        }
    }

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
