//! The pages of repositories, workspaces, repo switcher, branches, sync, settings and accounts.

mod api;
pub(crate) mod branches;
mod list;
mod picker;
mod places;
mod repository;
pub(crate) mod status;
mod sync;

use std::collections::HashMap;

use gpui_kit::{
    App, AppContext, Div, Entity, FontWeight, Global, InteractiveElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};

pub use api::*;
use branches::branches;
pub(crate) use places::switch_only;
use sync::sync_buttons;

use crate::actions::{self, Registration};
use crate::dock;
use crate::settings;
use crate::window::{self, Foot};
use branches::Intent;
use kernel::calls::{Scope, ScopeId};
use kernel::remote::Remote;
use kernel::workspace::Workspace;
use sync::{Bulk, Kind};
use ui::{self, Icon, radius, theme};

struct State {
    sync: HashMap<ScopeId, Bulk>,
    /// Per repo, newest first; in memory only.
    recent: HashMap<(ScopeId, String), Vec<String>>,
    hosts: HashMap<ScopeId, Entity<Remote>>,
    selection: Vec<Subscription>,
    _actions: Vec<Registration>,
}

struct GlobalState(Entity<State>);

impl Global for GlobalState {}

impl State {
    /// Made on first use, by the shell's slot constructors at the latest; it registers the actions.
    fn global(cx: &mut App) -> Entity<State> {
        if let Some(g) = cx.try_global::<GlobalState>() {
            return g.0.clone();
        }
        let state = cx.new(|cx| State {
            sync: HashMap::new(),
            recent: HashMap::new(),
            hosts: HashMap::new(),
            selection: Vec::new(),
            _actions: register_actions(cx),
        });
        cx.set_global(GlobalState(state.clone()));
        state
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
    window::foot(cx, Foot::Branch, 0, branches);
    window::foot(cx, Foot::Right, 1, |_, cx| sync_buttons(cx));
    vec![]
}

fn register_actions(cx: &mut App) -> Vec<Registration> {
    use actions::Group::{Vcs, View};
    use actions::register;
    let has_repo = |cx: &App| {
        dock::active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty()
    };
    let has_writable_repo = |cx: &App| {
        let w = Workspace::get(cx);
        dock::active_repo(cx).is_some_and(|r| !w.is_read_only(&r))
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
            "Update Project (Pull)",
            Vcs,
            has_repo,
            targeted("Choose checkout to update", |r, cx| {
                sync::sync_one(Kind::Pull, r, cx)
            }),
        ),
        actions::register_when(
            cx,
            "vcs.fetch",
            "Fetch",
            Vcs,
            has_repo,
            targeted("Choose checkout to fetch", |r, cx| {
                sync::sync_one(Kind::Fetch, r, cx)
            }),
        ),
        actions::register_when(
            cx,
            "vcs.fetchAll",
            "Fetch All Repositories",
            Vcs,
            has_session_repos,
            |window, cx| sync::sync_repos(Kind::Fetch, window, cx),
        ),
        actions::register_when(
            cx,
            "vcs.pullAll",
            "Pull All Repositories",
            Vcs,
            has_session_repos,
            |window, cx| sync::sync_repos(Kind::Pull, window, cx),
        ),
        actions::register_when(
            cx,
            "vcs.checkout",
            "Checkout Branch…",
            Vcs,
            has_writable_repo,
            |w, cx| {
                if branches::is_open(w, cx) {
                    crate::window::sink(w, cx);
                } else {
                    dock::with_active_repo(
                        "Choose checkout for branch",
                        |r, w, cx| branches::open_for(Intent::Checkout, Some(r), w, cx),
                        w,
                        cx,
                    );
                }
            },
        ),
        actions::register_when(
            cx,
            "vcs.newBranch",
            "New Branch…",
            Vcs,
            has_writable_repo,
            |w, cx| {
                dock::with_active_repo(
                    "Choose checkout for new branch",
                    |r, w, cx| branches::open_for(Intent::New, Some(r), w, cx),
                    w,
                    cx,
                );
            },
        ),
        actions::register_when(
            cx,
            "vcs.deleteBranch",
            "Delete Branch…",
            Vcs,
            has_writable_repo,
            |w, cx| {
                dock::with_active_repo(
                    "Choose checkout to delete branch",
                    |r, w, cx| branches::open_for(Intent::Delete, Some(r), w, cx),
                    w,
                    cx,
                );
            },
        ),
        actions::register_when(
            cx,
            "vcs.prune",
            "Prune Remote Branches",
            Vcs,
            has_writable_repo,
            targeted("Choose checkout to prune", sync::prune),
        ),
        actions::register_when(
            cx,
            "vcs.pruneAll",
            "Prune All Repositories",
            Vcs,
            has_writable_session_repos,
            |_, cx| sync::prune_repos(cx),
        ),
        register(cx, "app.settings", "Settings…", View, |w, cx| {
            ui::overlay::close(w, cx);
            settings::open(cx, "appearance");
        }),
        register(
            cx,
            "workspace.switch",
            "Switch Workspace or Host",
            View,
            places::toggle,
        ),
        register(
            cx,
            "remote.connect",
            "Connect to a Host…",
            View,
            crate::remote::open_connect,
        ),
    ]
}

fn select_workspace(scope: &Scope, workspace: String, cx: &mut App) {
    let target = ScopeId {
        machine: scope.id().machine.clone(),
        workspace,
    };
    places::switch_only(target, cx);
}

fn feedback_name<'a>(workspace: &'a Workspace, scope: &ScopeId, repo: &'a str) -> &'a str {
    let name = workspace.name_of_in(scope, repo);
    if name == repo {
        crate::util::folder_name(repo)
    } else {
        name
    }
}

/// A top bar widget that reads `label`; `title` is its tooltip.
fn widget(
    id: &'static str,
    title: &'static str,
    label: impl Into<SharedString>,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    let label = label.into();
    let tip = SharedString::from(format!("{label} — {title}"));
    ui::pressable_shrink(id)
        .gap(ui::space::SM)
        .h(ui::theme::control::height())
        .px(ui::space::MD)
        .rounded(radius::WIDGET)
        .font_weight(FontWeight::MEDIUM)
        .hover(|s| s.bg(t.hover))
        .active(|s| s.bg(t.selected_inactive))
        .role(Role::Button)
        .aria_label(label)
        .aria_description(title)
        .when(open, |b| b.bg(t.selected_inactive))
        // The tooltip would cover the open popup.
        .when(!open, |b| b.tooltip(ui::tooltip::for_text(tip)))
}

/// A widget's muted chevron.
fn caret(cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .text_color(theme(cx).muted)
        .child(Icon::Down.size(theme::control::SMALL_ICON))
}
