//! Header repository scope and picker, backed by `Workspace` and `Repo`.

use std::rc::Rc;

use detached_core::types::RepoInfo;
use gpui_kit::{App, Context, ElementId, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::controls::{MenuButton, button, item, menu, menu_button};
use kit::tokens::width;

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
            Self::Pinned(path) => w
                .repos_at_hand()
                .iter()
                .any(|r| r.path == *path)
                .then_some(path.as_str())
                .or_else(|| w.session_current()),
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

/// The repository a view shows, to pick in its head; none with fewer than 2 at hand. Picking pins the
/// view and leaves `Workspace::current()`.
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
        Some(repo) => w.name_of(repo).to_owned(),
        None if allow_all => "All repos".into(),
        None => "Repository".into(),
    };
    let trigger = button(id, label).quiet().shrinks(width::tag()).opens();
    let (scope, on_pick) = (scope.clone(), Rc::new(on_pick));
    Some(menu_button(trigger, move |cx| {
        let w = Workspace::get(cx);
        let current = scope.resolve(w);
        let choice = |n: usize, name: String, checked, to: RepoScope| {
            let pick = on_pick.clone();
            item(("repo", n), name)
                .checked(checked)
                .on_click(move |window, cx| pick(to.clone(), window, cx))
        };
        let mut all = menu();
        if allow_all {
            let every = choice(0, "All repos".into(), current.is_none(), RepoScope::All);
            all = all.item(every).line();
        }
        for (n, repo) in w.repos_at_hand().iter().enumerate() {
            let (name, path) = (repo.name.clone(), repo.path.clone());
            let checked = current == Some(path.as_str());
            let row = choice(n + 1, name, checked, RepoScope::Pinned(path));
            all = all.item(match repo_place(repo, cx) {
                Some(place) => row.place(place),
                None => row,
            });
        }
        all
    }))
}
