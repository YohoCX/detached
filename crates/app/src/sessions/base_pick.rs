//! What a mission's new branch goes from in a repository.

use detached_core::types::{Branches, RepoInfo};
use gpui_kit::{App, Window};
use kernel::calls::Scope;
use kernel::repo;

use crate::repos::{Chosen, branch_pick, remote_names};

const REMOTES: &str = "refs/remotes/";

pub(crate) fn short(base: &str) -> &str {
    base.trim_start_matches(REMOTES)
}

/// Branches of the server, then those that are only here.
fn names(b: &Branches, _: &App) -> Vec<String> {
    let there = |name: &str| b.remote.iter().any(|r| r.name == name);
    let here = b.local.iter().map(|b| &b.name).filter(|name| !there(name));
    remote_names(b).chain(here.cloned()).collect()
}

/// Asks what the branch goes from in `repo`, now `base`; empty is as its settings say.
pub(crate) fn pick_base(
    scope: &Scope,
    repo: &RepoInfo,
    base: &str,
    on_pick: impl Fn(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let here = match base {
        "" => Chosen::Own(0),
        "HEAD" => Chosen::Own(1),
        base => Chosen::Branch(short(base).to_owned()),
    };
    let branches = repo::branches(cx, scope, &repo.path);
    let picked = move |to: Chosen, window: &mut Window, cx: &mut App| {
        let read = branches.read(cx).value.as_ref();
        let there = |name: &String| read.is_some_and(|b| remote_names(b).any(|r| r == *name));
        let base = match to {
            Chosen::Own(0) => String::new(),
            Chosen::Own(_) => "HEAD".into(),
            // By its full name, a tag of the same name is not taken for it.
            Chosen::Branch(name) if there(&name) => format!("{REMOTES}{name}"),
            Chosen::Branch(name) | Chosen::Other(name) => name,
        };
        on_pick(base, window, cx);
    };
    let title = format!("Start {} from", repo.name);
    branch_pick(title, scope, Some(&repo.path), names)
        .own(["As in settings", "The main checkout"])
        .here(here)
        .other("Find a branch, or write a tag or a commit")
        .open(picked, window, cx);
}
