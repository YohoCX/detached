//! The files whose changes are open, in the order of their tabs.

use gpui_kit::{App, Context};
use kernel::doc::DiffDoc;
use kernel::own::take_own;
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::fmt::natural;

use super::{Changes, From, Want, mission_key, place};
use crate::files;
use crate::sessions::changed::ChangedFile;

/// The open files, the passing one of them and the picked one.
pub(super) type Tabs = (Vec<DiffDoc>, Option<DiffDoc>, Option<DiffDoc>);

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
        let from = match (&doc.left, &doc.right) {
            (files::Side::Head, _) => From::Commit,
            (_, files::Side::Worktree) => From::Base,
            _ => From::Turn,
        };
        self.from = from;
        self.only = None;
        self.follow(cx);
        self.pick(Some(doc), cx);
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
