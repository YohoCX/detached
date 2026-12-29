//! The files whose changes are open, in the order of their tabs.

use std::collections::BTreeMap;

use gpui_kit::{App, Context, Window};
use kernel::calls::FileStamp;
use kernel::doc::DiffDoc;
use kernel::own::take_own;
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::{self, Workspace};
use kit::controls::{Menu, menu};
use kit::fmt::natural;
use serde::{Deserialize, Serialize};

use super::{Changes, From, LIST_HIDDEN, Want, mission_key, place};
use crate::files;
use crate::sessions::changed::ChangedFile;

/// The open files, the passing one of them and the picked one.
pub(super) type Tabs = (Vec<DiffDoc>, Option<DiffDoc>, Option<DiffDoc>);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Stamp {
    Disk(Option<FileStamp>),
    Turn(String, String),
    Lines(Option<(usize, usize)>),
}

pub(super) type Seen = BTreeMap<String, Stamp>;

impl From {
    fn key(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Commit => "commit",
            Self::Turn => "turn",
        }
    }
}

impl Changes {
    /// Takes what another view asked for.
    pub(super) fn take(&mut self, cx: &mut Context<Self>) {
        if self.at != mission_key(cx) {
            return;
        }
        let Some(want) = take_own::<Want>(cx) else {
            return;
        };
        self.anew = true;
        let doc = match want {
            Want::All => {
                self.only = None;
                return self.compare(From::Base, cx);
            }
            Want::File(doc) => doc,
            Want::Repo(repo) => {
                let status = Repo::get(cx, &repo).and_then(Repo::status);
                let from = match status.is_some_and(|s| s.changes.is_empty()) {
                    true => From::Base,
                    false => From::Commit,
                };
                return self.show_only(repo, from, cx);
            }
            Want::Work(repo) => return self.show_only(repo, From::Base, cx),
        };
        self.open_doc(doc, cx);
    }

    pub(super) fn open_doc(&mut self, doc: DiffDoc, cx: &mut Context<Self>) {
        let from = match (&doc.left, &doc.right) {
            (files::Side::Head, _) => From::Commit,
            (_, files::Side::Worktree) => From::Base,
            _ => From::Turn,
        };
        self.from = from;
        if !self.fixed {
            self.only = None;
        }
        self.follow(cx);
        self.pick(Some(doc), false, cx);
    }

    /// Puts away what is open and brings out what was open in `of`; gives what to pick there.
    pub(super) fn change_tabs(&mut self, of: String) -> Option<DiffDoc> {
        let old = std::mem::replace(&mut self.of, of);
        let (opened, passing, picked) = self.kept.remove(&self.of).unwrap_or_default();
        let opened = std::mem::replace(&mut self.opened, opened);
        let passing = std::mem::replace(&mut self.passing, passing);
        self.kept.insert(old, (opened, passing, self.picked.take()));
        picked
    }

    /// The paths and names of the repositories it is about.
    pub(super) fn listed(&self, cx: &App) -> Vec<(String, String)> {
        let w = Workspace::get(cx);
        let Some(only) = self.only.as_ref().filter(|_| self.fixed) else {
            let all = w.session_checkouts();
            return all.map(|r| (r.path.clone(), r.name.clone())).collect();
        };
        let mut all = w.repos().iter().chain(w.session_repos());
        let repo = all.find(|r| w.path_key(&r.path) == w.path_key(only));
        repo.map(|r| (only.clone(), r.name.clone()))
            .into_iter()
            .collect()
    }

    /// Goes `by` files up or down the list, also from one that has gone from it.
    pub(super) fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let all: Vec<_> = self
            .shown()
            .filter_map(|r| self.found(r, cx))
            .flatten()
            .collect();
        let to = self.picked.as_ref().map_or(0, |doc| {
            if let Some(at) = all.iter().position(|f| f.doc == *doc) {
                return at.saturating_add_signed(by);
            }
            if by == 0 {
                return 0;
            }
            let place = |repo: &str| self.repos.iter().position(|r| r.path == repo);
            let comes_after = |f: &ChangedFile| {
                let repos = place(&f.doc.repo).cmp(&place(&doc.repo));
                repos.then_with(|| natural(&f.doc.path, &doc.path)).is_gt()
            };
            let next = all.iter().position(comes_after).unwrap_or(all.len());
            let last = all.len().saturating_sub(1);
            next.saturating_add_signed(by.min(0)).min(last)
        });
        if let Some(file) = all.get(to) {
            self.pick(Some(file.doc.clone()), true, cx);
        }
    }

    fn seen_key(&self, cx: &App) -> String {
        let w = Workspace::get(cx);
        w.scope()
            .id()
            .ui_key("changes.seen", &[w.session_id(), self.from.key()])
    }

    pub(super) fn seen(&self, cx: &App) -> Seen {
        ui_state::get(&self.seen_key(cx), cx).unwrap_or_default()
    }

    fn stamp_of(&self, file: &ChangedFile, cx: &App) -> Option<Stamp> {
        match self.from {
            From::Turn => match (&file.doc.left, &file.doc.right) {
                (files::Side::Rev { rev: a }, files::Side::Rev { rev: b }) => {
                    Some(Stamp::Turn(a.clone(), b.clone()))
                }
                _ => None,
            },
            From::Base | From::Commit => {
                let repo = self.repos.iter().find(|r| r.path == file.doc.repo)?;
                let loaded = repo.stamps.as_ref()?.1.loaded(cx)?;
                if let Some(map) = &loaded.value {
                    map.get(&file.doc.path).copied().map(Stamp::Disk)
                } else if loaded.error.is_some() {
                    Some(Stamp::Lines(file.lines))
                } else {
                    None
                }
            }
        }
    }

    pub(super) fn is_seen(&self, file: &ChangedFile, seen: &Seen, cx: &App) -> bool {
        let key = place(file);
        if self.pending_seen.contains(&(self.from, key.clone())) {
            return true;
        }
        let Some(at) = seen.get(&key) else {
            return false;
        };
        self.stamp_of(file, cx).is_some_and(|now| now == *at)
    }

    pub(super) fn see(&mut self, file: &ChangedFile, seen: bool, cx: &mut App) {
        let key = place(file);
        let of = self.seen_key(cx);
        let mut all = self.seen(cx);
        if seen {
            match self.stamp_of(file, cx) {
                Some(stamp) => {
                    self.pending_seen.remove(&(self.from, key.clone()));
                    all.insert(key, stamp);
                }
                None => {
                    self.pending_seen.insert((self.from, key));
                    return;
                }
            }
        } else {
            self.pending_seen.remove(&(self.from, key.clone()));
            if self.auto_see.as_ref() == Some(&file.doc) {
                self.auto_see = None;
            }
            all.remove(&key);
        }
        ui_state::set(&of, all, cx);
    }

    pub(super) fn seen_landed(&mut self, cx: &mut Context<Self>) {
        let shown = self.pane.read(cx).shown(cx).cloned();
        if shown.is_some() && self.auto_see == shown {
            self.auto_see = None;
            if let Some(file) = self
                .all(cx)
                .into_iter()
                .find(|f| Some(&f.doc) == shown.as_ref())
            {
                self.see(&file, true, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn adopt_seen(&mut self, cx: &mut App) {
        if self.pending_seen.is_empty() {
            return;
        }
        let of = self.seen_key(cx);
        let mut all = self.seen(cx);
        let mut changed = false;
        for file in self.all(cx) {
            let key = (self.from, place(&file));
            if self.pending_seen.contains(&key)
                && let Some(stamp) = self.stamp_of(&file, cx)
            {
                self.pending_seen.remove(&key);
                all.insert(key.1, stamp);
                changed = true;
            }
        }
        if changed {
            ui_state::set(&of, all, cx);
        }
    }

    pub(super) fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.opened.len() {
            return;
        }
        let closed = self.opened.remove(ix);
        self.passing.take_if(|passing| *passing == closed);
        if self.picked.as_ref() == Some(&closed) {
            let next = self
                .opened
                .get(ix)
                .or_else(|| ix.checked_sub(1).and_then(|i| self.opened.get(i)))
                .cloned();
            self.pick(next, false, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn close_picked(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(picked) = self.picked.clone() else {
            return false;
        };
        match self.opened.iter().position(|d| *d == picked) {
            Some(ix) => self.close_tab(ix, cx),
            None => self.pick(None, false, cx),
        }
        true
    }

    pub(super) fn list_shown(&self, cx: &App) -> bool {
        if self.narrow() {
            self.over
        } else {
            !workspace::kept(LIST_HIDDEN, cx).unwrap_or(false)
        }
    }

    pub(super) fn focus_list(&self, window: &mut Window, cx: &mut App) {
        if self.picked.is_none() || self.list_shown(cx) {
            window.focus(&self.list, cx);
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

    pub(super) fn tab_menu(&self, ix: usize, cx: &App) -> Menu {
        let Some(doc) = self.opened.get(ix) else {
            return menu();
        };
        let Some(file) = self.all(cx).into_iter().find(|f| f.doc == *doc) else {
            return menu();
        };
        let picked = self.picked.as_ref() == Some(doc);
        let text = self.pane.read(cx).text(cx).filter(|_| picked);
        files::changed_menu(doc, &file.change, text, cx)
    }
}
