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

use crate::util::{folder_name, group_repos, repo_folders};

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

/// The branch of a repository (omitted when it repeats a worktree's name), and read-only note.
fn repo_place(repo: &RepoInfo, name: &str, worktree: bool, cx: &App) -> Option<String> {
    let branch = Repo::get(cx, &repo.path)
        .and_then(Repo::status)
        .and_then(|s| s.branch.clone())
        .filter(|b| !worktree || (b != name && b != folder_name(name)));
    match (branch, repo.read_only) {
        (Some(b), true) => Some(format!("{b} · Read only")),
        (None, true) => Some("Read only".into()),
        (b, false) => b,
    }
}

fn worktree_name(wt: &RepoInfo) -> String {
    if wt.name.is_empty() {
        folder_name(&wt.path).to_owned()
    } else {
        wt.name.clone()
    }
}

fn trigger_label(w: &Workspace, repo: &str) -> String {
    let in_mission = w.session_id() != MAIN && !w.session_repos().is_empty();
    let visible: Vec<RepoInfo> = if in_mission {
        workspace_repos(w).into_iter().cloned().collect()
    } else {
        w.repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .cloned()
            .collect()
    };
    let folders = repo_folders(&visible);
    if let Some(found) = visible.iter().find(|r| r.path == repo) {
        let logical = found.worktree_of.as_deref().unwrap_or(&found.path);
        let short = folder_name(logical);
        return match folders.get(&found.path) {
            Some(folder) => format!("{folder}/{short}"),
            None => short.to_owned(),
        };
    }
    if let Some(wt) = w.repos().iter().find(|r| r.path == repo) {
        let name = worktree_name(wt);
        let dup = w
            .repos()
            .iter()
            .filter(|r| worktree_name(r).eq_ignore_ascii_case(&name))
            .count()
            > 1;
        if dup && let Some(main) = wt.worktree_of.as_deref() {
            return format!("{}/{name}", folder_name(main));
        }
        return name;
    }
    folder_name(repo).to_owned()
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

struct MenuBuilder<'a> {
    w: &'a Workspace,
    current: Option<&'a str>,
    on_pick: &'a RepoPick,
    n: usize,
}

impl<'a> MenuBuilder<'a> {
    fn repo_row(
        &mut self,
        path: String,
        label: String,
        place: Option<String>,
        indent: bool,
    ) -> kit::controls::Item {
        self.n += 1;
        let pick = self.on_pick.clone();
        let checked = self.current == Some(path.as_str());
        let mut row = item(("repo", self.n), label)
            .checked(checked)
            .on_click(move |window, cx| pick(RepoScope::Pinned(path.clone()), window, cx));
        if indent {
            row = row.indent();
        }
        match place {
            Some(place) => row.place(place),
            None => row,
        }
    }

    fn append_grouped(
        &mut self,
        mut all: kit::controls::Menu,
        repos: &[RepoInfo],
        worktrees: &[&RepoInfo],
        fallback_group: Option<&str>,
        cx: &App,
    ) -> kit::controls::Menu {
        let groups = group_repos(repos);
        let mut attached: HashSet<&str> = HashSet::new();
        for group in &groups {
            if group.folder.is_some() || groups.len() > 1 {
                all = all.group(group.name.clone());
            } else if let Some(fb) = fallback_group {
                all = all.group(fb.to_owned());
            }
            for repo in &group.repos {
                let info = repos.iter().find(|r| r.path == repo.path);
                let is_wt = info.is_some_and(|r| r.worktree_of.is_some());
                let name = format!("{}{}", repo.parent, repo.name);
                let place = info.and_then(|r| repo_place(r, &repo.name, is_wt, cx));
                all = all.item(self.repo_row(repo.path.clone(), name, place, false));

                let mut children: Vec<&RepoInfo> = worktrees
                    .iter()
                    .copied()
                    .filter(|wt| {
                        wt.worktree_of
                            .as_deref()
                            .is_some_and(|m| self.w.path_key(m) == self.w.path_key(&repo.path))
                    })
                    .collect();
                children.sort_by(|a, b| {
                    worktree_name(a)
                        .to_lowercase()
                        .cmp(&worktree_name(b).to_lowercase())
                        .then(a.path.cmp(&b.path))
                });
                for wt in children {
                    attached.insert(self.w.path_key(&wt.path));
                    let wt_name = worktree_name(wt);
                    let place = repo_place(wt, &wt_name, true, cx);
                    all = all.item(self.repo_row(wt.path.clone(), wt_name, place, true));
                }
            }
        }
        let orphans: Vec<&RepoInfo> = worktrees
            .iter()
            .copied()
            .filter(|wt| !attached.contains(self.w.path_key(&wt.path)))
            .collect();
        if !orphans.is_empty() {
            let mut by_main: Vec<(&str, Vec<&RepoInfo>)> = Vec::new();
            for wt in orphans {
                let main = wt.worktree_of.as_deref().unwrap_or(&wt.path);
                if let Some((_, list)) = by_main
                    .iter_mut()
                    .find(|(m, _)| self.w.path_key(m) == self.w.path_key(main))
                {
                    list.push(wt);
                } else {
                    by_main.push((main, vec![wt]));
                }
            }
            for (main, mut list) in by_main {
                all = all.group(folder_name(main).to_owned());
                list.sort_by(|a, b| {
                    worktree_name(a)
                        .to_lowercase()
                        .cmp(&worktree_name(b).to_lowercase())
                        .then(a.path.cmp(&b.path))
                });
                for wt in list {
                    let wt_name = worktree_name(wt);
                    let place = repo_place(wt, &wt_name, true, cx);
                    all = all.item(self.repo_row(wt.path.clone(), wt_name, place, true));
                }
            }
        }
        all
    }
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
        w.repos().len()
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
        let mut builder = MenuBuilder {
            w,
            current,
            on_pick: &on_pick,
            n: 0,
        };
        if in_mission {
            all = builder.append_grouped(all, w.session_repos(), &[], None, cx);
            let mut seen: HashSet<&str> = w
                .session_repos()
                .iter()
                .map(|r| w.path_key(&r.path))
                .collect();
            let extras: Vec<RepoInfo> = w
                .repos()
                .iter()
                .filter(|r| r.worktree_of.is_none() && seen.insert(w.path_key(&r.path)))
                .cloned()
                .collect();
            if !extras.is_empty() {
                all = all.line();
                all = builder.append_grouped(all, &extras, &[], Some("Workspace"), cx);
            }
        } else {
            let mains: Vec<RepoInfo> = w
                .repos()
                .iter()
                .filter(|r| r.worktree_of.is_none())
                .cloned()
                .collect();
            let worktrees: Vec<&RepoInfo> = w
                .repos()
                .iter()
                .filter(|r| r.worktree_of.is_some())
                .collect();
            all = builder.append_grouped(all, &mains, &worktrees, None, cx);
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
