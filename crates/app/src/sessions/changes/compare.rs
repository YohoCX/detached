//! Which branch the work is compared with.

use detached_core::error::Error;
use detached_core::git::error_summary;
use detached_core::said::Refusal;
use gpui_kit::{AnyElement, App, Entity, IntoElement, SharedString, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::Icon;
use kit::controls::{icon_button, item, menu, menu_button};

use super::{Changes, From};
use crate::repos::{Chosen, all_names, branch_pick};

/// Chooses it for one of `repos`, given by path and name, and compares with it in `view`.
pub(super) fn button(view: Entity<Changes>, repos: Vec<(String, String)>) -> AnyElement {
    let more = icon_button(
        "changes.base",
        Icon::More,
        "Compare with another branch or commit",
    );
    match &repos[..] {
        [(repo, _)] => {
            let repo = repo.clone();
            more.on_click(move |_, window, cx| compare_with(&view, &repo, window, cx))
                .into_any_element()
        }
        _ => menu_button(more, move |_| {
            let menu = menu().group("Compare with another branch");
            repos.iter().fold(menu, |all, (path, name)| {
                let (id, repo) = (SharedString::from(path.clone()), path.clone());
                let (view, one) = (view.clone(), item(id, name.clone()));
                all.item(one.on_click(move |window, cx| compare_with(&view, &repo, window, cx)))
            })
        })
        .into_any_element(),
    }
}

/// Why the work cannot be compared with `typed`.
fn why(typed: &str, error: &Error) -> String {
    let said = error.to_string();
    match error {
        Error::Refused(Refusal::BadName(_)) => format!("There is no {typed} here"),
        // All that a host on 0.11.2 says of it.
        _ if said.is_empty() => format!("{typed} has no commit in common with the work"),
        _ => error_summary(&said),
    }
}

/// Asks for the branch to compare the work in `path` with.
fn compare_with(view: &Entity<Changes>, path: &str, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let title = format!("Compare {} with", w.name_of(path));
    let compare = Repo::get(cx, path).and_then(|repo| repo.compare.clone());
    let here = match compare.filter(|name| !name.is_empty()) {
        Some(name) => Chosen::Branch(name),
        None => Chosen::Own(0),
    };
    let fixed = view.read(cx).fixed;
    let (view, repo) = (view.clone(), path.to_owned());
    let on_pick = move |to: Chosen, _: &mut Window, cx: &mut App| {
        Repo::update(cx, &repo, |repo, cx| {
            repo.compare = match to {
                Chosen::Own(_) => None,
                Chosen::Branch(name) => Some(name),
            };
            cx.notify();
        });
        view.update(cx, |this, cx| this.compare(From::Base, cx));
    };
    let (scope, of) = (w.scope().clone(), path.to_owned());
    let check = move |typed: String, cx: &mut App| {
        let compared = scope.compare_files(cx, of.clone(), typed.clone(), None);
        cx.spawn(async move |_| {
            let found = compared.await.map(|_| ());
            found.map_err(|e| why(&typed, &e))
        })
    };
    branch_pick(title, w.scope(), Some(path), all_names)
        .own([if fixed {
            "The main branch"
        } else {
            "Where the work began"
        }])
        .here(here)
        .revision("Compare with", check, cx)
        .open(on_pick, window, cx);
}
