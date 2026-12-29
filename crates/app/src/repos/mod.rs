//! The pages of repositories, workspaces, repo switcher, branches, sync, settings and accounts.

mod api;
pub(crate) mod branches;
mod list;
mod picker;
mod places;
mod repo_settings;
mod repository;
pub(crate) mod status;
mod sync;

use std::collections::HashMap;

use gpui_kit::{App, AppContext, Entity, Global, Subscription, Window};

pub use api::*;
use branches::branches;
pub(crate) use places::{delete_workspace, new_workspace, rename_workspace, scope_of, switch_only};
use sync::sync_buttons;

use crate::actions::{self, Registration};
use crate::dock;
use crate::settings;
use crate::window::{self, Foot};
use branches::Intent;
use kernel::calls::ScopeId;
use kernel::workspace::Workspace;
use sync::{Bulk, Kind};

struct State {
    sync: HashMap<ScopeId, Bulk>,
    /// Per repo, newest first; in memory only.
    recent: HashMap<(ScopeId, String), Vec<String>>,
    /// Bumped when a fetch finishes, so cached worktree merge checks run again.
    fetched: HashMap<ScopeId, u64>,
}

/// Says so and returns false when `repo` is read-only in `scope`.
pub(super) fn writable_in(scope: &ScopeId, repo: &str, cx: &mut App) -> bool {
    let w = Workspace::get(cx);
    if !w.is_read_only_in(scope, repo) {
        return true;
    }
    let name = w.name_of_in(scope, repo).to_owned();
    kernel::activity::say(format!("{name} is read-only"), false, cx);
    false
}

/// What waits to go to another workspace.
#[derive(Default)]
struct Selection(Vec<Subscription>);

struct GlobalState(Entity<State>);

impl Global for GlobalState {}

impl State {
    fn global(cx: &mut App) -> Entity<State> {
        if let Some(g) = cx.try_global::<GlobalState>() {
            return g.0.clone();
        }
        let state = cx.new(|_| State {
            sync: HashMap::new(),
            recent: HashMap::new(),
            fetched: HashMap::new(),
        });
        cx.set_global(GlobalState(state.clone()));
        state
    }

    fn fetched(scope: &ScopeId, cx: &App) -> u64 {
        cx.try_global::<GlobalState>()
            .and_then(|g| g.0.read(cx).fetched.get(scope).copied())
            .unwrap_or(0)
    }

    fn note_fetched(scope: &ScopeId, cx: &mut App) {
        let state = Self::global(cx);
        state.update(cx, |s, cx| {
            *s.fetched.entry(scope.clone()).or_default() += 1;
            cx.notify();
        });
    }

    fn recent_for(scope: &ScopeId, repo: &str, cx: &App) -> Vec<String> {
        cx.try_global::<GlobalState>()
            .and_then(|g| {
                g.0.read(cx)
                    .recent
                    .get(&(scope.clone(), repo.to_owned()))
                    .cloned()
            })
            .unwrap_or_default()
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    list::register(cx);
    repository::register(cx);
    let tab = RepoTab {
        name: "branches",
        title: "Branches",
        order: 40,
        view: |repo, w, cx| {
            cx.new(|cx| branches::tab::BranchesTab::new(repo, w, cx))
                .into()
        },
    };
    register_tab(cx, tab);
    crate::seen::on::<branches::tab::BranchesTab>(branches::tab::BranchesTab::set_seen, cx);
    register_tab(
        cx,
        RepoTab {
            name: "settings",
            title: "Settings",
            order: 70,
            view: |repo, _, cx| {
                cx.new(|cx| repo_settings::SettingsTab::new(repo.to_owned(), cx))
                    .into()
            },
        },
    );
    register_tab(
        cx,
        RepoTab {
            name: "worktrees",
            title: "Worktrees",
            order: 45,
            view: settings::worktrees_tab,
        },
    );
    register_tab(
        cx,
        RepoTab {
            name: "sharing",
            title: "Sharing",
            order: 65,
            view: settings::sharing_tab,
        },
    );
    settings::register_open_repository(cx, repository::open_tab);
    cx.set_global(crate::notices::OpenPlace(places::open));
    window::foot(cx, Foot::Branch, 0, branches);
    window::foot(cx, Foot::Right, 1, |_, cx| sync_buttons(cx));
    register_actions(cx)
}

fn register_actions(cx: &mut App) -> Vec<Registration> {
    use actions::register;
    let active = dock::active_repo;
    let has_repo =
        move |cx: &App| active(cx).is_some() || !Workspace::get(cx).session_repos().is_empty();
    let has_writable_repo = move |cx: &App| {
        let w = Workspace::get(cx);
        active(cx).is_some_and(|r| !w.is_read_only(&r))
            || w.session_repos().iter().any(|r| !r.read_only)
    };
    let has_session_repos = |cx: &App| !Workspace::get(cx).session_repos().is_empty();
    let has_writable_session_repos = |cx: &App| {
        Workspace::get(cx)
            .session_repos()
            .iter()
            .any(|r| !r.read_only)
    };
    let targeted = |title: &'static str, f: fn(String, &mut App)| {
        move |w: &mut Window, cx: &mut App| {
            dock::with_active_repo(title, move |repo, _, cx| f(repo, cx), w, cx);
        }
    };
    vec![
        actions::register_when(
            cx,
            "vcs.update",
            has_repo,
            targeted("Choose checkout to update", |r, cx| {
                sync::sync_one(Kind::Pull, r, cx)
            }),
        ),
        actions::register_when(
            cx,
            "vcs.fetch",
            has_repo,
            targeted("Choose checkout to fetch", |r, cx| {
                sync::sync_one(Kind::Fetch, r, cx)
            }),
        ),
        actions::register_when(cx, "vcs.fetchAll", has_session_repos, |_, cx| {
            sync::sync_repos(Kind::Fetch, cx)
        }),
        actions::register_when(cx, "vcs.pullAll", has_session_repos, |_, cx| {
            sync::sync_repos(Kind::Pull, cx)
        }),
        actions::register_when(cx, "vcs.checkout", has_writable_repo, |w, cx| {
            if branches::is_open(w, cx) {
                crate::window::sink(w, cx);
            } else {
                dock::with_active_writable_repo(
                    "Choose checkout for branch",
                    |r, w, cx| branches::open_for(Intent::Checkout, Some(r), w, cx),
                    w,
                    cx,
                );
            }
        }),
        actions::register_when(cx, "vcs.newBranch", has_writable_repo, |w, cx| {
            dock::with_active_writable_repo(
                "Choose checkout for new branch",
                |r, w, cx| branches::open_for(Intent::New, Some(r), w, cx),
                w,
                cx,
            );
        }),
        actions::register_when(cx, "vcs.deleteBranch", has_writable_repo, |w, cx| {
            dock::with_active_writable_repo(
                "Choose checkout to delete branch",
                |r, w, cx| branches::open_for(Intent::Delete, Some(r), w, cx),
                w,
                cx,
            );
        }),
        actions::register_when(cx, "vcs.prune", has_writable_repo, |w, cx| {
            dock::with_active_writable_repo(
                "Choose checkout to prune",
                |repo, _, cx| sync::prune(repo, cx),
                w,
                cx,
            );
        }),
        actions::register_when(cx, "vcs.pruneAll", has_writable_session_repos, |_, cx| {
            sync::prune_repos(cx)
        }),
        register(cx, "app.settings", |w, cx| {
            window::sink(w, cx);
            settings::open(cx, "appearance");
        }),
        register(cx, "workspace.switch", places::toggle),
        register(cx, "remote.connect", crate::remote::open_connect),
    ]
}
