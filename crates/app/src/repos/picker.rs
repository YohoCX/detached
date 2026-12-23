//! Header repository scope and picker, backed by `Workspace` and `Repo`.

use std::collections::HashSet;
use std::rc::Rc;

use detached_core::sessions::MAIN;
use detached_core::types::RepoInfo;
use gpui_kit::{AnyElement, App, Context, ElementId, IntoElement, ParentElement, Styled, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::row;
use kit::controls::{MenuButton, button, item, menu, menu_button};
use kit::tokens::{space, width};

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
    /// Every repository of the workspace, even outside the current mission.
    Workspace,
}

/// The mission's repositories plus any other workspace repositories not already in it.
fn workspace_repos(w: &Workspace) -> Vec<&RepoInfo> {
    if w.session_id() == MAIN || w.session_repos().is_empty() {
        return w.repos_at_hand().iter().collect();
    }
    let mut seen = HashSet::new();
    let mut out: Vec<&RepoInfo> = Vec::new();
    for r in w.session_repos() {
        seen.insert(w.path_key(&r.path));
        out.push(r);
    }
    for r in w.repos() {
        if r.worktree_of.is_none() && seen.insert(w.path_key(&r.path)) {
            out.push(r);
        }
    }
    out
}

impl RepoScope {
    /// The single repo shown, or `None` in `All` / `Workspace` mode (or when the session has none).
    pub fn resolve<'a>(&'a self, w: &'a Workspace) -> Option<&'a str> {
        match self {
            Self::Follow => w.session_current(),
            Self::Pinned(path) => {
                let known = w.repos_at_hand().iter().any(|r| r.path == *path)
                    || w.repos().iter().any(|r| r.path == *path);
                known
                    .then_some(path.as_str())
                    .or_else(|| w.session_current())
            }
            Self::All | Self::Workspace => None,
        }
    }

    /// Every repo this scope covers.
    pub fn repos<'a>(&'a self, w: &'a Workspace) -> Vec<&'a str> {
        match self {
            Self::Workspace => workspace_repos(w)
                .into_iter()
                .map(|r| r.path.as_str())
                .collect(),
            _ => match self.resolve(w) {
                Some(repo) => vec![repo],
                None => w.repos_at_hand().iter().map(|r| r.path.as_str()).collect(),
            },
        }
    }

    /// Every repo covered when a multi-repo list defaults to all repositories of an open mission.
    pub fn mission_repos<'a>(&'a self, w: &'a Workspace) -> Vec<&'a str> {
        if matches!(self, Self::Follow) && w.session_id() != MAIN && !w.session_repos().is_empty() {
            return w.session_repos().iter().map(|r| r.path.as_str()).collect();
        }
        self.repos(w)
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All | Self::Workspace)
    }

    pub fn is_workspace(&self) -> bool {
        matches!(self, Self::Workspace)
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

type RepoPick = Rc<dyn Fn(RepoScope, &mut Window, &mut App)>;

fn repo_menu_label(w: &Workspace, scope: &RepoScope, allow_all: bool, in_mission: bool) -> String {
    match scope {
        RepoScope::Workspace => "All repos".into(),
        RepoScope::Follow if in_mission && allow_all && w.session_repos().len() >= 2 => {
            "Mission repos".into()
        }
        _ => match scope.resolve(w) {
            Some(repo) => trigger_label(w, repo),
            None if allow_all => "All repos".into(),
            None => "Repository".into(),
        },
    }
}

fn append_extra_repos(
    mut all: kit::controls::Menu,
    w: &Workspace,
    current: Option<&str>,
    on_pick: &RepoPick,
    n: &mut usize,
    cx: &App,
) -> kit::controls::Menu {
    let mut seen: HashSet<&str> = w
        .session_repos()
        .iter()
        .map(|r| w.path_key(&r.path))
        .collect();
    let extras: Vec<&RepoInfo> = w
        .repos()
        .iter()
        .filter(|r| r.worktree_of.is_none() && seen.insert(w.path_key(&r.path)))
        .collect();
    if extras.is_empty() {
        return all;
    }
    all = all.group("Workspace");
    for repo in extras {
        *n += 1;
        let pick = on_pick.clone();
        let path = repo.path.clone();
        let checked = current == Some(path.as_str());
        let name = if repo.name.is_empty() {
            folder_name(&repo.path).to_owned()
        } else {
            repo.name.clone()
        };
        let row = item(("repo", *n), name)
            .checked(checked)
            .on_click(move |window, cx| pick(RepoScope::Pinned(path.clone()), window, cx));
        all = all.item(match repo_place(repo, cx) {
            Some(place) => row.place(place),
            None => row,
        });
    }
    all
}

fn append_main_worktrees(
    mut all: kit::controls::Menu,
    w: &Workspace,
    current: Option<&str>,
    on_pick: &RepoPick,
    n: &mut usize,
    cx: &App,
) -> kit::controls::Menu {
    for wt in w.repos().iter().filter(|r| r.worktree_of.is_some()) {
        *n += 1;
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
        let row = item(("repo", *n), name)
            .checked(checked)
            .on_find()
            .on_click(move |window, cx| pick(RepoScope::Pinned(path.clone()), window, cx));
        all = all.item(if place.is_empty() {
            row
        } else {
            row.place(place)
        });
    }
    all
}

/// The repository a view shows, to pick in its head; none with fewer than 2 available. Picking
/// pins the view and leaves `Workspace::current()`.
pub fn repo_menu(
    id: impl Into<ElementId>,
    scope: &RepoScope,
    allow_all: bool,
    on_pick: impl Fn(RepoScope, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<MenuButton> {
    let w = Workspace::get(cx);
    let in_mission = w.session_id() != MAIN && !w.session_repos().is_empty();
    let count = if in_mission {
        workspace_repos(w).len()
    } else {
        w.repos_at_hand().len()
    };
    if count < 2 {
        return None;
    }
    let label = repo_menu_label(w, scope, allow_all, in_mission);
    let trigger = button(id, label).quiet().shrinks(width::tag()).opens();
    let (scope, on_pick): (RepoScope, RepoPick) = (scope.clone(), Rc::new(on_pick));
    Some(menu_button(trigger, move |cx| {
        let w = Workspace::get(cx);
        let in_mission = w.session_id() != MAIN && !w.session_repos().is_empty();
        let current = match &scope {
            RepoScope::Workspace => None,
            RepoScope::Follow if in_mission && allow_all && w.session_repos().len() >= 2 => None,
            _ => scope.resolve(w),
        };
        let mut all = menu();
        let mut n = 0usize;
        if allow_all {
            let pick = on_pick.clone();
            let all_target = if in_mission {
                RepoScope::Workspace
            } else {
                RepoScope::All
            };
            let every = item(("repo", 0usize), "All repos")
                .checked(match &scope {
                    RepoScope::Workspace => true,
                    RepoScope::All if !in_mission => true,
                    _ => current.is_none() && !in_mission,
                })
                .on_click(move |window, cx| pick(all_target.clone(), window, cx));
            all = all.item(every);
            if in_mission && w.session_repos().len() >= 2 {
                let pick = on_pick.clone();
                let mission = item("repo.mission", "Mission repos")
                    .checked(matches!(scope, RepoScope::Follow | RepoScope::All))
                    .on_click(move |window, cx| pick(RepoScope::Follow, window, cx));
                all = all.item(mission);
            }
            all = all.line();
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
        if in_mission {
            all = append_extra_repos(all, w, current, &on_pick, &mut n, cx);
        } else if w.session_id() == MAIN {
            all = append_main_worktrees(all, w, current, &on_pick, &mut n, cx);
        }
        all
    }))
}

/// The repo menu, with an `All` toggle beside it while a mission is open on a subset of repos.
pub fn repo_controls(
    id: impl Into<ElementId>,
    all_id: impl Into<ElementId>,
    scope: &RepoScope,
    allow_all: bool,
    on_pick: impl Fn(RepoScope, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let on_pick = Rc::new(on_pick);
    let pick_menu = on_pick.clone();
    let menu = repo_menu(
        id,
        scope,
        allow_all,
        move |next, w, cx| pick_menu(next, w, cx),
        cx,
    )?;
    let w = Workspace::get(cx);
    let in_mission = w.session_id() != MAIN && !w.session_repos().is_empty();
    if !allow_all || !in_mission {
        return Some(menu.into_any_element());
    }
    let all_on = scope.is_workspace();
    let toggle = button(all_id, "All")
        .quiet()
        .picked(all_on)
        .toggles(all_on)
        .tip("Show all workspace repositories")
        .on_click(move |_, w, cx| {
            let next = if all_on {
                RepoScope::Follow
            } else {
                RepoScope::Workspace
            };
            on_pick(next, w, cx);
        });
    Some(
        row()
            .flex_none()
            .gap(space::XS)
            .child(menu)
            .child(toggle)
            .into_any_element(),
    )
}
