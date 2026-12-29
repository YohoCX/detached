use std::collections::HashMap;

use gpui::{App, Global, Task};

use crate::calls::ScopeId;
use crate::doc::{Doc, Location};
use crate::ui_state;
use crate::workspace::Workspace;

const RECENT: &str = "nav.recent";

/// Back/forward over files, MR pages and job logs, in memory; recent files, kept in `ui_state`.
#[derive(Default)]
pub struct Nav {
    /// Files only, newest first, `line` dropped.
    pub recent: Vec<Location>,
    history: Vec<Location>,
    index: usize,
}

#[derive(Default)]
struct Histories(HashMap<ScopeId, Nav>);

impl Global for Histories {}

impl Nav {
    /// Recent files (50, deduped) and history (100, forward entries dropped); the current entry is not pushed twice.
    pub fn visit(&mut self, loc: &Location) {
        if loc.doc.is_none() {
            let same = |r: &Location| r.repo == loc.repo && r.rev == loc.rev && r.path == loc.path;
            self.recent.retain(|r| !same(r));
            self.recent.insert(
                0,
                Location {
                    line: None,
                    ..loc.clone()
                },
            );
            self.recent.truncate(50);
        }
        if self.history.get(self.index) == Some(loc) {
            return;
        }
        self.history.truncate(self.index + 1);
        self.history.push(loc.clone());
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.index = self.history.len() - 1;
    }

    pub fn back(&mut self) -> Option<Location> {
        self.index = self.index.checked_sub(1)?;
        self.history.get(self.index).cloned()
    }

    pub fn forward(&mut self) -> Option<Location> {
        let loc = self.history.get(self.index + 1).cloned()?;
        self.index += 1;
        Some(loc)
    }

    /// Fills the line on the nearest matching entry around the current place, without overwriting one.
    pub fn remember_line(&mut self, loc: &Location, line: u32) {
        if loc.doc.is_some() {
            return;
        }
        let same = |entry: &Location| {
            entry.doc.is_none()
                && entry.repo == loc.repo
                && entry.rev == loc.rev
                && entry.path == loc.path
        };
        let around = [Some(self.index), self.index.checked_add(1)]
            .into_iter()
            .flatten()
            .chain((0..self.index).rev());
        for i in around {
            if let Some(entry) = self.history.get_mut(i)
                && same(entry)
            {
                entry.line.get_or_insert(line);
                return;
            }
        }
    }
}

pub(crate) fn migrate(scope: &ScopeId, cx: &mut App) {
    if let Some(recent) = ui_state::get::<Vec<Location>>(RECENT, cx) {
        let key = scope.ui_key(RECENT, &[]);
        if ui_state::value(&key, cx).is_none() {
            ui_state::set(&key, recent, cx);
        }
        ui_state::set(RECENT, None::<()>, cx);
    }
}

fn nav<'a>(cx: &'a mut App, scope: &ScopeId) -> &'a mut Nav {
    if !cx.default_global::<Histories>().0.contains_key(scope) {
        let recent = ui_state::get(&scope.ui_key(RECENT, &[]), cx).unwrap_or_default();
        cx.global_mut::<Histories>().0.insert(
            scope.clone(),
            Nav {
                recent,
                ..Nav::default()
            },
        );
    }
    cx.global_mut::<Histories>()
        .0
        .get_mut(scope)
        .expect("history installed")
}

/// Recent files in the current session, using its checkout paths.
pub fn recent(cx: &mut App) -> Task<Vec<Location>> {
    let scope = Workspace::get(cx).scope().id().clone();
    let recent = nav(cx, &scope).recent.clone();
    let w = Workspace::get(cx);
    let recent: Vec<_> = recent
        .into_iter()
        .filter_map(|mut loc| {
            let key = w.path_key(&loc.repo);
            let repo = w
                .session_repos()
                .iter()
                .find(|r| w.path_key(&r.path) == key)?;
            loc.repo.clone_from(&repo.path);
            Some(loc)
        })
        .collect();
    if recent.is_empty() {
        return Task::ready(vec![]);
    }
    let available = w.scope().available_files(cx, recent.clone());
    cx.spawn(async move |_| available.await.unwrap_or(recent))
}

pub(crate) fn file_available(loc: &Location) -> bool {
    loc.rev.is_some()
        || loc.doc.is_some()
        || detached_core::git::files::working_file(std::path::Path::new(&loc.repo), &loc.path)
}

/// Records `loc`.
pub fn visit(cx: &mut App, loc: &Location) {
    let scope = Workspace::get(cx).scope().id().clone();
    visit_in(cx, &scope, loc);
}

pub fn visit_in(cx: &mut App, scope: &ScopeId, loc: &Location) {
    let n = nav(cx, scope);
    n.visit(loc);
    if loc.doc.is_none() {
        let recent = n.recent.clone();
        ui_state::set(&scope.ui_key(RECENT, &[]), recent, cx);
    }
}

/// Records `loc` and shows it.
pub fn open(cx: &mut App, loc: Location) {
    visit(cx, &loc);
    show(loc, cx);
}

/// Records where one read `loc` on the nearest matching history entry.
pub fn remember_line(cx: &mut App, scope: &ScopeId, loc: &Location, line: u32) {
    nav(cx, scope).remember_line(loc, line);
}

pub fn back(cx: &mut App) {
    if let Some(loc) = step(cx, false) {
        show(loc, cx);
    }
}

pub fn forward(cx: &mut App) {
    if let Some(loc) = step(cx, true) {
        show(loc, cx);
    }
}

pub fn step(cx: &mut App, forward: bool) -> Option<Location> {
    let scope = Workspace::get(cx).scope().id().clone();
    let nav = nav(cx, &scope);
    if forward { nav.forward() } else { nav.back() }
}

fn show(loc: Location, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| w.show(Doc::from(loc), cx));
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::workspace::Event;

    fn loc(path: &str, line: Option<u32>) -> Location {
        Location {
            repo: "/r".into(),
            rev: None,
            path: path.into(),
            line,
            doc: None,
        }
    }

    fn paths(v: &[Location]) -> Vec<&str> {
        v.iter().map(|l| l.path.as_str()).collect()
    }

    #[test]
    fn keeps_the_last_50_recent_files_most_recent_first_deduped() {
        let mut n = Nav::default();
        for i in 0..60 {
            n.visit(&loc(&format!("f{i}"), None));
        }
        n.visit(&loc("f55", Some(3)));
        assert_eq!(n.recent.len(), 50);
        assert_eq!(n.recent[0], loc("f55", None));
        assert_eq!(n.recent.iter().filter(|r| r.path == "f55").count(), 1);
        assert_eq!(n.recent[1].path, "f59");
        n.visit(&Location {
            rev: Some("main".into()),
            ..loc("f59", None)
        });
        assert_eq!(n.recent[0].rev.as_deref(), Some("main"));
        assert_eq!(n.recent[1].rev, None);
    }

    #[test]
    fn caps_history_at_100() {
        let mut n = Nav::default();
        for i in 0..120 {
            n.visit(&loc(&format!("f{i}"), None));
        }
        assert_eq!(n.history.len(), 100);
        assert_eq!(n.history[0].path, "f20");
        assert_eq!(n.index, 99);
    }

    #[test]
    fn walks_back_and_forward_and_a_new_visit_drops_the_forward_entries() {
        let mut n = Nav::default();
        for p in ["a", "b", "c"] {
            n.visit(&loc(p, None));
        }
        assert_eq!(n.back().unwrap().path, "b");
        assert_eq!(n.back().unwrap().path, "a");
        assert!(n.back().is_none());
        assert_eq!(n.forward().unwrap().path, "b");
        n.visit(&loc("d", None));
        assert!(n.forward().is_none());
        assert_eq!(paths(&n.history), ["a", "b", "d"]);
    }

    #[test]
    fn does_not_push_the_current_location_twice_but_a_new_line_counts() {
        let mut n = Nav::default();
        n.visit(&loc("a", Some(1)));
        n.visit(&loc("a", Some(1)));
        n.visit(&loc("a", Some(9)));
        let lines: Vec<_> = n.history.iter().map(|l| l.line).collect();
        assert_eq!(lines, [Some(1), Some(9)]);
    }

    #[test]
    fn an_empty_history_goes_nowhere() {
        let mut n = Nav::default();
        assert!(n.back().is_none());
        assert!(n.forward().is_none());
    }

    #[test]
    fn remember_line_fills_nearest_entry_without_overwriting_an_explicit_line() {
        let mut n = Nav::default();
        n.remember_line(&loc("a", None), 10);

        n.visit(&loc("a", None));
        n.visit(&loc("b", None));
        n.remember_line(&loc("a", None), 40);
        assert_eq!(n.back(), Some(loc("a", Some(40))));
        n.remember_line(&loc("b", None), 15);
        assert_eq!(n.forward(), Some(loc("b", Some(15))));

        n.visit(&loc("a", Some(40)));
        n.visit(&loc("b", None));
        n.remember_line(&loc("a", None), 7);
        assert_eq!(n.back(), Some(loc("a", Some(40))));
    }

    #[gpui::test]
    fn switches_keep_each_machines_history_and_recent_files(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        cx.update(|cx| {
            use crate::calls::{Pipe, Scope};
            use detached_core::types::RepoInfo;

            let workspace = Workspace::global(cx);
            let local = workspace.read(cx).view(cx).local_id().clone();
            let host = Scope::remote("home".into(), local.workspace.clone(), || async {
                Ok(Pipe::pair().0)
            });
            let remote = host.id().clone();
            visit(cx, &loc("local-first", None));
            visit(cx, &loc("local-last", None));
            workspace.update(cx, |w, cx| {
                w.project(
                    host,
                    vec![RepoInfo {
                        path: "/r".into(),
                        name: "repo".into(),
                        folder: "/".into(),
                        worktree_of: None,
                        read_only: false,
                        held: false,
                    }],
                    Default::default(),
                    vec![],
                    cx,
                );
                w.switch_scope(&remote, cx);
            });
            assert!(step(cx, false).is_none());
            let first = loc("remote-first", None);
            let last = loc("remote-last", None);
            visit(cx, &first);
            visit(cx, &last);
            let saved: Vec<Location> = ui_state::get(&remote.ui_key(RECENT, &[]), cx).unwrap();
            assert_eq!(saved, [last, first.clone()]);
            assert_eq!(step(cx, false), Some(first));
            workspace.update(cx, |w, cx| w.switch_scope(&local, cx));
            assert_eq!(step(cx, false), Some(loc("local-first", None)));
            workspace.update(cx, |w, cx| w.switch_scope(&remote, cx));
            assert_eq!(step(cx, true), Some(loc("remote-last", None)));
        });
        let recent = cx.update(recent);
        assert_eq!(
            cx.foreground_executor().block_test(recent),
            [loc("remote-last", None), loc("remote-first", None)]
        );
    }

    #[gpui::test]
    fn records_on_open_and_replays_on_back_and_forward(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let shown = Rc::new(RefCell::new(vec![]));
        let seen = shown.clone();
        cx.update(|cx| {
            cx.subscribe(&Workspace::global(cx), move |_, e: &Event, _| {
                if let Event::Shown { doc, .. } = e
                    && let Doc::File(l) = doc.as_ref()
                {
                    seen.borrow_mut().push(l.path.clone());
                }
            })
            .detach()
        });
        cx.update(|cx| open(cx, loc("x", None)));
        cx.update(|cx| open(cx, loc("y", Some(4))));
        cx.update(back);
        cx.update(forward);
        cx.update(forward);
        assert_eq!(*shown.borrow(), ["x", "y", "x", "y"]);
        cx.read(|cx| {
            let scope = Workspace::get(cx).scope().id();
            assert_eq!(cx.global::<Histories>().0[scope].recent[0].path, "y");
        });
    }
}
