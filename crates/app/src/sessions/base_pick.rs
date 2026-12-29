//! What a mission's new branch goes from in a repository.

use detached_core::types::{Branches, RepoInfo};
use gpui_kit::{App, Window};
use kernel::calls::Scope;

use crate::repos::{Chosen, branch_pick, remote_names};

const REMOTES: &str = "refs/remotes/";

pub(crate) fn short(base: &str) -> &str {
    base.trim_start_matches(REMOTES)
}

/// Local branches under `Here`, then branches of servers by their full ref name.
fn groups(b: &Branches, _: &App) -> Vec<(&'static str, Vec<(String, String)>)> {
    let local = b
        .local
        .iter()
        .map(|b| (b.name.clone(), b.name.clone()))
        .collect();
    // By its full name, a tag of the same name is not taken for it.
    let remote = remote_names(b)
        .map(|name| (name.clone(), format!("{REMOTES}{name}")))
        .collect();
    vec![("Here", local), ("Remote", remote)]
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
        base => Chosen::Branch(base.to_owned()),
    };
    let picked = move |to: Chosen, window: &mut Window, cx: &mut App| {
        let base = match to {
            Chosen::Own(0) => String::new(),
            Chosen::Own(_) => "HEAD".into(),
            Chosen::Branch(name) | Chosen::Other(name) => name,
        };
        on_pick(base, window, cx);
    };
    let title = format!("Start {} from", repo.name);
    branch_pick(title, scope, Some(&repo.path), |_, _| vec![])
        .grouped(groups)
        .own(["As in settings", "The main checkout"])
        .here(here)
        .other("Find a branch, or write a tag or a commit")
        .open(picked, window, cx);
}
