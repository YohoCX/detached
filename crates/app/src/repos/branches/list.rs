//! The list of a repository's branches, what can be done with one, and the ones it can track.

use detached_core::types::LocalBranch;
use gpui_kit::{AnyElement, App, AppContext, ElementId, Entity, IntoElement, SharedString, Window};
use kit::Tone;
use kit::basis::Icon;
use kit::fuzzy;
use kit::patterns::{Chooser, Level, Line, group, level, line};

use super::acts::{Act, acts};
use super::edits::{checkout_branch, delete_local, set_upstream};
use super::state::{Branch, BranchState};
use super::{Intent, LIST, sheets};
use crate::repos::{repo_menu, sync};
use crate::window;

/// The most remote branches to choose a tracked one from without typing.
const MOST: usize = 200;

pub(super) fn open(state: Entity<BranchState>, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, _| s.listed = true);
    let chooser = cx.new(|cx| {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let first = branches(state.clone(), cx);
        Chooser::new(LIST, first, "", |w, cx| window::sink(w, cx), window, cx)
            .end(move |_, cx| repositories(&state, cx))
    });
    window::float(LIST, chooser, window, cx);
}

/// Of the repositories of the mission, the one whose branches these are.
fn repositories(state: &Entity<BranchState>, cx: &App) -> Option<AnyElement> {
    let switch = state.clone();
    let pick = move |next, _: &mut Window, cx: &mut App| {
        switch.update(cx, |s, cx| s.switch_repo(next, cx));
    };
    let scope = &state.read(cx).repo_scope;
    let menu = repo_menu("branches.repo", scope, false, pick, cx)?;
    Some(menu.into_any_element())
}

fn branches(state: Entity<BranchState>, cx: &App) -> Level {
    let intent = state.read(cx).intent;
    let (name, find) = match intent {
        Intent::Delete => ("Delete a branch", "Find a branch to delete"),
        _ => ("Branches", "Find or create a branch"),
    };
    let lines = move |typed: &str, cx: &App| {
        let typed = typed.trim();
        let s = state.read(cx);
        let Some((local, remote)) = &s.branches else {
            return vec![group("Loading…")];
        };
        if let Some(error) = &s.error {
            return vec![group(error.clone())];
        }
        if typed.is_empty() {
            let recent = s.recent(cx);
            let mut lines = Vec::new();
            for (name, some) in [("Recent", &recent), ("Local", local), ("Remote", remote)] {
                if !some.is_empty() {
                    lines.push(group(name));
                    lines.extend(some.iter().map(|b| branch(b, vec![], &state, cx)));
                }
            }
            if intent != Intent::Delete {
                lines.extend(more(&state));
            }
            return lines;
        }
        let all: Vec<_> = local.iter().chain(remote).collect();
        let found = fuzzy::filter(&all, typed, |b| b.full()).into_iter();
        let mut lines: Vec<_> = found
            .map(|hit| branch(hit.item, hit.indices, &state, cx))
            .collect();
        if intent != Intent::Delete && local.iter().all(|b| b.full() != typed) {
            lines.push(new_branch(format!("New branch “{typed}”…"), typed, &state));
        }
        lines
    };
    level(name, find, lines).none("No branches match")
}

fn branch(b: &Branch, typed: Vec<usize>, state: &Entity<BranchState>, cx: &App) -> Line {
    let s = state.read(cx);
    let line = line(b.full().to_owned()).typed(typed);
    let line = match b {
        Branch::Local(l) => line.place(tracked(l)).aside(ahead_behind(l)),
        Branch::Remote(..) => line,
    };
    let line = match b.current() {
        true => line.dot(Tone::Good, "Current branch"),
        false => line.icon(Icon::Branch),
    };
    let line = match s.jira.detect_key(s.commits.texts(&b.id(), b.full()), cx) {
        Some(key) => {
            let state = state.clone();
            line.end(move |n, window, cx| issue(("branches.row.jira", n), &key, &state, window, cx))
        }
        None => line,
    };
    let (st, own) = (state.clone(), b.clone());
    let line = line.inside(move |_| inside(st.clone(), own.clone()));
    let (state, b) = (state.clone(), b.clone());
    match (s.intent, b) {
        // Enter goes into it: it can be neither checked out nor deleted.
        (_, b) if b.current() => line,
        (Intent::Delete, Branch::Local(l)) => line.stays().on_pick(move |window, cx| {
            delete_local(state.clone(), l.name.clone(), false, window, cx);
        }),
        (Intent::Delete, Branch::Remote(r, full)) => line.on_pick(move |window, cx| {
            sheets::delete_remote(state.clone(), r.clone(), full.clone(), window, cx);
        }),
        (_, b) => line.on_pick(move |_, cx| checkout_branch(&state, &b, cx)),
    }
}

/// The remote branch it tracks, unless that is only its own name again.
pub(super) fn tracked(b: &LocalBranch) -> Option<String> {
    let upstream = b.upstream.as_ref()?;
    let same = (upstream.split_once('/')).is_some_and(|(_, name)| name == b.name);
    match b.upstream_gone {
        true => Some(format!("{upstream} (gone)")),
        false => (!same).then(|| upstream.clone()),
    }
}

pub(super) fn ahead_behind(b: &LocalBranch) -> Option<String> {
    let counts = [("↑", b.ahead), ("↓", b.behind)];
    let some = counts.into_iter().filter(|(_, n)| *n > 0);
    let words: Vec<_> = some.map(|(sign, n)| format!("{sign}{n}")).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The chip of the issue the name or the commits of `b` speak of.
pub(super) fn issue_of(
    b: &Branch,
    state: &Entity<BranchState>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let s = state.read(cx);
    let key = (s.jira).detect_key(s.commits.texts(&b.id(), b.full()), cx)?;
    let id = SharedString::from(format!("branches.jira.{}", b.id()));
    Some(issue(id, &key, state, window, cx))
}

fn issue(
    id: impl Into<ElementId>,
    key: &str,
    state: &Entity<BranchState>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let scope = state.read(cx).scope.clone();
    if !state.read(cx).jira.has_key(key, cx) {
        let (state, scope, key) = (state.clone(), scope.clone(), key.to_owned());
        window.defer(cx, move |_, cx| {
            state.update(cx, |s, cx| {
                s.jira.ensure_key(&scope, &key, cx);
            });
        });
    }
    let chip = state.read(cx).jira.state(key, cx);
    crate::jira::issue_chip(id, key, &chip, scope, window, cx).into_any_element()
}

fn new_branch(label: String, name: &str, state: &Entity<BranchState>) -> Line {
    let (state, name) = (state.clone(), name.to_owned());
    line(label).icon(Icon::Plus).on_pick(move |window, cx| {
        let head = state.read(cx).head.clone();
        let from = ("HEAD".into(), head);
        sheets::new_branch(state.clone(), from, &name, window, cx);
    })
}

fn more(state: &Entity<BranchState>) -> [Line; 3] {
    let prune = state.clone();
    [
        group("More"),
        new_branch("New branch…".into(), "", state),
        line("Prune remote branches")
            .icon(Icon::Trash)
            .on_pick(move |_, cx| {
                let s = prune.read(cx);
                if let Some(repo) = s.repo.clone() {
                    sync::prune_in(s.scope.clone(), repo, cx);
                }
            }),
    ]
}

/// What can be done with `b`, under its last commit.
fn inside(state: Entity<BranchState>, b: Branch) -> Level {
    let name = b.full().to_owned();
    let last = b.last();
    let commit = format!("{} {}", kit::fmt::short_sha(&last.sha, 8), last.subject);
    level(name, "What to do with it", move |typed, _| {
        let found = matching(acts_of(&b, &state), typed);
        let head = (!found.is_empty()).then(|| group(commit.clone()));
        head.into_iter().chain(found).collect()
    })
}

fn acts_of(b: &Branch, state: &Entity<BranchState>) -> Vec<(&'static str, Line)> {
    let one = |act: Act| {
        let (state, b) = (state.clone(), b.clone());
        let line = line(act.label());
        let line = match act {
            Act::Track => line.inside(move |_| upstreams(state.clone(), b.full().to_owned())),
            _ => line.on_pick(move |window, cx| act.run(&b, &state, window, cx)),
        };
        let line = match act {
            Act::Untrack | Act::Delete => line.stays(),
            _ => line,
        };
        (act.label(), line)
    };
    acts(b).into_iter().map(one).collect()
}

pub(super) fn upstreams(state: Entity<BranchState>, name: String) -> Level {
    let title = format!("Tracking branch for {name}");
    level(title, "Find a remote branch", move |typed, cx| {
        let listed = state.read(cx).listed;
        let loaded = &state.read(cx).branches;
        let remote = loaded.as_ref().map_or(&[][..], |(_, remote)| remote);
        let found = fuzzy::filter(remote, typed.trim(), |b| b.full()).into_iter();
        let one = |hit: fuzzy::Hit<'_, Branch>| {
            let (state, name) = (state.clone(), name.clone());
            let up = hit.item.full().to_owned();
            let line = line(up.clone()).typed(hit.indices).icon(Icon::Branch);
            let line = if listed { line.stays() } else { line };
            line.on_pick(move |window, cx| {
                set_upstream(&state, name.clone(), Some(up.clone()), window, cx);
            })
        };
        found.take(MOST).map(one).collect()
    })
    .none("No remote branches")
}

fn matching(lines: Vec<(&'static str, Line)>, typed: &str) -> Vec<Line> {
    let found = fuzzy::filter(&lines, typed.trim(), |l| l.0).into_iter();
    found
        .map(|hit| hit.item.1.clone().typed(hit.indices))
        .collect()
}
