//! The files whose changes are open, in the order of their tabs.

use std::collections::HashMap;

use gpui_kit::{App, Context, Global, px};
use kernel::doc::DiffDoc;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::fmt::natural;

use super::{Changes, place};
use crate::sessions::changed::ChangedFile;

#[derive(Clone, Default)]
struct Kept {
    opened: Vec<DiffDoc>,
    picked: Option<DiffDoc>,
    passing: Option<DiffDoc>,
}

#[derive(Default)]
struct Opened(HashMap<String, Kept>);

impl Global for Opened {}

impl Changes {
    pub(super) fn scope_key(&self, cx: &App) -> String {
        let w = Workspace::get(cx);
        match self.fixed {
            true => {
                let repo = self.only.as_deref().map_or("", |r| w.path_key(r));
                w.scope().id().ui_key("changes.repo", &[repo])
            }
            false => w.scope().id().ui_key("changes", &[w.session_id()]),
        }
    }

    pub(super) fn listed(&self, cx: &App) -> Vec<(String, String)> {
        let w = Workspace::get(cx);
        if self.fixed {
            return self
                .only
                .as_deref()
                .and_then(|only| {
                    let key = w.path_key(only);
                    w.session_checkouts()
                        .chain(w.repos().iter())
                        .find(|r| w.path_key(&r.path) == key)
                })
                .map(|r| (r.path.clone(), r.name.clone()))
                .into_iter()
                .collect();
        }
        w.session_checkouts()
            .map(|r| (r.path.clone(), r.name.clone()))
            .collect()
    }

    pub(super) fn save_opened(&self, cx: &mut Context<Self>) {
        if self.of.is_empty() {
            return;
        }
        let kept = Kept {
            opened: self.opened.clone(),
            picked: self.picked.clone(),
            passing: self.passing.clone(),
        };
        let all = &mut cx.default_global::<Opened>().0;
        if kept.opened.is_empty() && kept.picked.is_none() {
            all.remove(&self.of);
        } else {
            all.insert(self.of.clone(), kept);
        }
    }

    pub(super) fn restore_opened(&mut self, cx: &mut Context<Self>) {
        let was_open = self.picked.is_some();
        let kept = cx
            .try_global::<Opened>()
            .and_then(|o| o.0.get(&self.of).cloned())
            .unwrap_or_default();
        self.opened = kept.opened;
        self.passing = kept.passing;
        self.picked = kept.picked.clone();
        self.over = false;
        self.pane.update(cx, |pane, cx| pane.show(kept.picked, cx));
        if was_open != self.picked.is_some() {
            self.width = px(0.);
            cx.refresh_windows();
        }
    }

    /// Goes `by` files up or down the list, also from one that has gone from it.
    pub(super) fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let all = self.repos.iter().filter(|repo| self.shows(repo));
        let all: Vec<_> = all.filter_map(|r| self.found(r, cx)).flatten().collect();
        let to = self.picked.as_ref().map_or(0, |doc| {
            if let Some(at) = all.iter().position(|f| f.doc == *doc) {
                return at.saturating_add_signed(by);
            }
            let comes_after =
                |f: &ChangedFile| f.doc.repo == doc.repo && natural(&f.doc.path, &doc.path).is_gt();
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
            self.save_opened(cx);
            cx.notify();
        }
    }

    pub(super) fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from != to && from.max(to) < self.opened.len() {
            let doc = self.opened.remove(from);
            self.passing.take_if(|passing| *passing == doc);
            self.opened.insert(to, doc);
            self.save_opened(cx);
            cx.notify();
        }
    }
}
