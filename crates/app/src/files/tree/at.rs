//! What the tree shows besides the working tree: a branch, a tag or a commit, by name.

use gpui_kit::{App, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;

use super::set_ref;
use crate::repos::{Chosen, all_names, branch_pick};

/// Lists what the files of `repo` can be seen at; `picked` runs after a choice.
pub(super) fn choose(
    repo: String,
    picked: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let w = Workspace::get(cx);
    let title = format!("Files of {}", w.name_of(&repo));
    let here = match Repo::get(cx, &repo).and_then(|r| r.tree_ref.clone()) {
        Some(name) => Chosen::Branch(name),
        None => Chosen::Own(0),
    };
    let pick = branch_pick(title, w.scope(), Some(&repo), all_names)
        .own(["Working tree"])
        .here(here)
        .other("Find a branch, or write a tag or a commit");
    let on_pick = move |to: Chosen, _: &mut Window, cx: &mut App| {
        set_ref(&repo, &to.name(), cx);
        picked(cx);
    };
    pick.open(on_pick, window, cx);
}
