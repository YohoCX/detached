//! What the tree shows besides the working tree: a branch, a tag or a commit, by name.

use std::rc::Rc;

use gpui_kit::{App, AppContext, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::fuzzy;
use kit::patterns::{Chooser, Line, group, level, line};

use super::set_ref;
use crate::window;

const REFS: &str = "tree.refs";

/// Lists what the files of `repo` can be seen at; `picked` runs after a choice.
pub(super) fn choose(
    repo: String,
    picked: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    Repo::update(cx, &repo, |r, cx| r.load_branch_names(cx));
    let title = format!("Files of {}", Workspace::get(cx).name_of(&repo));
    let picked: Rc<dyn Fn(&mut App)> = Rc::new(picked);
    let lines = move |typed: &str, cx: &App| lines(&repo, typed.trim(), &picked, cx);
    let first = level(title, "Find a branch, or write a tag or a commit", lines);
    let chooser = cx.new(|cx| {
        Workspace::observe(cx, |_: &mut Chooser, cx| cx.notify()).detach();
        Chooser::new(REFS, first, "", |w, cx| window::sink(w, cx), window, cx)
    });
    window::float(REFS, chooser, window, cx);
}

/// The branches with the typed text in them, the exact one first. What is none of them may be a
/// tag or a commit, so it is offered as it is.
fn lines(repo: &str, typed: &str, picked: &Rc<dyn Fn(&mut App)>, cx: &App) -> Vec<Line> {
    let state = Repo::get(cx, repo);
    let at = state.and_then(|r| r.tree_ref.as_deref());
    let one = |label: String, to: String, hits: Vec<usize>| {
        let here = at.unwrap_or_default() == to;
        let (repo, picked) = (repo.to_owned(), picked.clone());
        let line = line(label).typed(hits).on_pick(move |_, cx| {
            set_ref(&repo, &to, cx);
            picked(cx);
        });
        match here {
            true => line.dot(Tone::Good, "Shown now"),
            false => line.icon(Icon::Branch),
        }
    };
    let names = state.and_then(|r| r.branch_names.as_deref());
    let known = names.unwrap_or_default();
    if typed.is_empty() {
        let tree = one("Working tree".into(), String::new(), vec![]);
        let title = names.map_or("Reading the branches…", |_| "Branches");
        let names = known.iter().map(|n| one(n.clone(), n.clone(), vec![]));
        return [tree, group(title)].into_iter().chain(names).collect();
    }
    let mut found = fuzzy::filter(known, typed, |n| n.as_str());
    found.sort_by_key(|hit| hit.item != typed);
    let mut lines: Vec<_> = found
        .into_iter()
        .map(|hit| one(hit.item.clone(), hit.item.clone(), hit.indices))
        .collect();
    if known.iter().all(|n| n != typed) {
        lines.push(one(typed.to_owned(), typed.to_owned(), vec![]));
    }
    lines
}
