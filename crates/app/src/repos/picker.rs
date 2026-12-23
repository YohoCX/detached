//! Header repository scope and picker, backed by `Workspace` and `Repo`.

use std::rc::Rc;

use detached_core::sessions::MAIN;
use detached_core::types::RepoInfo;
use gpui_kit::{App, Context, ElementId, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::controls::{MenuButton, button, item, menu, menu_button};
use kit::tokens::width;

use super::list::group_repos;
use crate::util::folder_name;

/// Which repository a view shows; `Follow` tracks `Workspace::session_current()` until pinned, and
/// all of the workspace's while the mission has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RepoScope {
    #[default]
    Follow,
    Pinned(String),
    All,
}

impl RepoScope {
    /// The single repo shown, or `None` in `All` mode (or when the session has no repos).
    pub fn resolve<'a>(&'a self, w: &'a Workspace) -> Option<&'a str> {
        match self {
            Self::Follow => w.session_current(),
            Self::Pinned(path) => {
                let known = w.repos_at_hand().iter().any(|r| r.path == *path)
                    || (w.session_id() == MAIN && w.repos().iter().any(|r| r.path == *path));
                known
                    .then_some(path.as_str())
                    .or_else(|| w.session_current())
            }
            Self::All => None,
        }
    }

    /// Every repo this scope covers.
    pub fn repos<'a>(&'a self, w: &'a Workspace) -> Vec<&'a str> {
        match self.resolve(w) {
            Some(repo) => vec![repo],
            None => w.repos_at_hand().iter().map(|r| r.path.as_str()).collect(),
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// Replaces a view's repo scope when changed, then refreshes and notifies the view.
pub fn apply_repo_scope<T: 'static>(
    view: &mut T,
    scope: RepoScope,
    slot: fn(&mut T) -> &mut RepoScope,
    follow: fn(&mut T, &mut Context<T>),
    cx: &mut Context<T>,
) {
    if *slot(view) != scope {
        *slot(view) = scope;
        follow(view, cx);
        cx.notify();
    }
}

/// The branch of a repository, and whether it is only read.
fn repo_place(repo: &RepoInfo, cx: &App) -> Option<String> {
    let branch = Repo::get(cx, &repo.path)
        .and_then(Repo::status)
        .and_then(|s| s.branch.clone());
    match (branch, repo.read_only) {
        (Some(b), true) => Some(format!("{b} · Read only")),
        (None, true) => Some("Read only".into()),
        (b, false) => b,
    }
}

fn trigger_label(w: &Workspace, repo: &str) -> String {
    let grouped = group_repos(w.repos_at_hand());
    if let Some(found) = grouped
        .iter()
        .flat_map(|g| &g.repos)
        .find(|r| r.path == repo)
    {
        return format!("{}{}", found.parent, found.name);
    }
    w.repos()
        .iter()
        .find(|r| r.path == repo && !r.name.is_empty())
        .map_or_else(|| folder_name(repo).to_owned(), |r| r.name.clone())
}

/// The repository a view shows, to pick in its head; none with fewer than 2 at hand. Picking pins
/// the view and leaves `Workspace::current()`.
pub fn repo_menu(
    id: impl Into<ElementId>,
    scope: &RepoScope,
    allow_all: bool,
    on_pick: impl Fn(RepoScope, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<MenuButton> {
    let w = Workspace::get(cx);
    if w.repos_at_hand().len() < 2 {
        return None;
    }
    let label = match scope.resolve(w) {
        Some(repo) => trigger_label(w, repo),
        None if allow_all => "All repos".into(),
        None => "Repository".into(),
    };
    let trigger = button(id, label).quiet().shrinks(width::tag()).opens();
    let (scope, on_pick) = (scope.clone(), Rc::new(on_pick));
    Some(menu_button(trigger, move |cx| {
        let w = Workspace::get(cx);
        let current = scope.resolve(w);
        let mut all = menu();
        let mut n = 0usize;
        if allow_all {
            let pick = on_pick.clone();
            let every = item(("repo", 0usize), "All repos")
                .checked(current.is_none())
                .on_click(move |window, cx| pick(RepoScope::All, window, cx));
            all = all.item(every).line();
        }
        for group in group_repos(w.repos_at_hand()) {
            all = all.group(group.name);
            for repo in group.repos {
                n += 1;
                let pick = on_pick.clone();
                let path = repo.path.clone();
                let checked = current == Some(path.as_str());
                let name = format!("{}{}", repo.parent, repo.name);
                let place = w
                    .repos_at_hand()
                    .iter()
                    .find(|r| r.path == path)
                    .and_then(|r| repo_place(r, cx));
                let row = item(("repo", n), name)
                    .checked(checked)
                    .on_click(move |window, cx| pick(RepoScope::Pinned(path.clone()), window, cx));
                all = all.item(match place {
                    Some(place) => row.place(place),
                    None => row,
                });
            }
        }
        if w.session_id() == MAIN {
            for wt in w.repos().iter().filter(|r| r.worktree_of.is_some()) {
                n += 1;
                let pick = on_pick.clone();
                let path = wt.path.clone();
                let checked = current == Some(path.as_str());
                let main = wt
                    .worktree_of
                    .as_deref()
                    .map(folder_name)
                    .unwrap_or_default();
                let name = if wt.name.is_empty() {
                    folder_name(&wt.path).to_owned()
                } else {
                    wt.name.clone()
                };
                let place = match repo_place(wt, cx) {
                    Some(p) if !main.is_empty() => format!("{main} · {p}"),
                    Some(p) => p,
                    None => main.to_owned(),
                };
                let row = item(("repo", n), name)
                    .checked(checked)
                    .on_find()
                    .on_click(move |window, cx| pick(RepoScope::Pinned(path.clone()), window, cx));
                all = all.item(if place.is_empty() {
                    row
                } else {
                    row.place(place)
                });
            }
        }
        all
    }))
}
