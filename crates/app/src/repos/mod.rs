//! Sidebar, workspaces, repo switcher, branches, sync, settings and accounts.

mod api;
pub(crate) mod branches;
mod folders;
mod pages;
mod sidebar;
pub(crate) mod status;
mod sync;
mod workspaces;

use std::collections::HashMap;

use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, Div, Entity, FontWeight, Global, InteractiveElement, ParentElement,
    PathPromptOptions, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder, px,
};

pub use api::*;
use branches::branches;
use sidebar::sidebar;
use sync::sync_buttons;
use workspaces::workspaces;

use crate::actions::{self, Registration};
use crate::dock::{self, AppSpec};
use crate::settings;
use crate::shell::{self, TopBar};
use crate::ui::{self, Icon, radius, theme};
use branches::Intent;
use kernel::activity::Activity;
use kernel::calls::{Scope, ScopeId, WorkspaceEdit};
use kernel::remote::{LinkState, Remote};
use kernel::workspace::Workspace;
pub(crate) use sync::pull as pull_repo;
use sync::{Bulk, Kind};

struct State {
    sync: HashMap<ScopeId, Bulk>,
    /// Per repo, newest first; in memory only.
    recent: HashMap<(ScopeId, String), Vec<String>>,
    hosts: HashMap<ScopeId, Entity<Remote>>,
    selection: Option<Subscription>,
    branches: Option<(Intent, Option<String>)>,
    workspaces_toggle: u64,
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
            selection: None,
            branches: None,
            workspaces_toggle: 0,
            _actions: register_actions(cx),
        });
        cx.set_global(GlobalState(state.clone()));
        state
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let repos = AppSpec {
        name: "repos",
        id: "tab.repos",
        title: "Repositories",
        action: Some("panel.repositories"),
        view: sidebar,
        shown: None,
        repo: None,
    };
    dock::register_app(cx, repos);
    shell::top_bar(cx, TopBar::Workspace, 0, workspaces);
    shell::top_bar(cx, TopBar::Branch, 0, branches);
    shell::top_bar(cx, TopBar::Right, 1, |_, cx| sync_buttons(cx));
    pages::register(cx);
    vec![]
}

fn register_actions(cx: &mut App) -> Vec<Registration> {
    use actions::Group::{Vcs, View};
    use actions::register;
    let has_repo = |cx: &App| {
        dock::active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty()
    };
    let has_session_repos = |cx: &App| !Workspace::get(cx).session_repos().is_empty();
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
            has_repo,
            targeted("Choose checkout for branch", |r, cx| {
                branches::open_for(Intent::Checkout, Some(r), cx)
            }),
        ),
        actions::register_when(
            cx,
            "vcs.newBranch",
            "New Branch…",
            Vcs,
            has_repo,
            targeted("Choose checkout for new branch", |r, cx| {
                branches::open_for(Intent::New, Some(r), cx)
            }),
        ),
        actions::register_when(
            cx,
            "vcs.deleteBranch",
            "Delete Branch…",
            Vcs,
            has_repo,
            targeted("Choose checkout to delete branch", |r, cx| {
                branches::open_for(Intent::Delete, Some(r), cx)
            }),
        ),
        actions::register_when(
            cx,
            "vcs.prune",
            "Prune Remote Branches",
            Vcs,
            has_repo,
            targeted("Choose checkout to prune", sync::prune),
        ),
        actions::register_when(
            cx,
            "vcs.pruneAll",
            "Prune All Repositories",
            Vcs,
            has_session_repos,
            |_, cx| sync::prune_repos(cx),
        ),
        register(cx, "app.settings", "Settings…", View, |_, cx| {
            settings::open(cx, "accounts")
        }),
        register(
            cx,
            "workspace.switch",
            "Switch Workspace or Host",
            View,
            |_, cx| {
                State::global(cx).update(cx, |s, cx| {
                    s.workspaces_toggle = s.workspaces_toggle.wrapping_add(1);
                    cx.notify();
                });
            },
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

pub(crate) fn add_folders(window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    if !scope.id().is_local() {
        return folders::open(scope, window, cx);
    }
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: true,
        prompt: None,
    });
    cx.spawn(async move |cx| {
        let mut scope = scope;
        let paths = match picked.await {
            Ok(Ok(Some(paths))) => paths,
            Ok(Err(e)) => return cx.update(|cx| say(e.to_string(), true, cx)),
            _ => return,
        };
        for path in paths {
            let edit = WorkspaceEdit::AddFolder(path.to_string_lossy().into_owned());
            let done = cx.update(|cx| scope.edit_workspace(cx, edit));
            match done.await {
                Ok(Some(id)) => scope = Scope::local(id),
                Ok(None) => {}
                Err(error) => cx.update(|cx| say(error.to_string(), true, cx)),
            }
        }
    })
    .detach();
}

pub(crate) fn workspace_then(
    scope: &Scope,
    edit: WorkspaceEdit,
    cx: &App,
    then: impl FnOnce(Option<String>, &mut App) + 'static,
) -> Task<()> {
    let done = scope.edit_workspace(cx, edit);
    cx.spawn(async move |cx| {
        let result = done.await;
        cx.update(|cx| match result {
            Ok(id) => then(id, cx),
            Err(error) => say(error.to_string(), true, cx),
        });
    })
}

pub(crate) fn remove_host_scopes(host: &str, cx: &mut App) {
    if let Some(g) = cx.try_global::<GlobalState>() {
        g.0.clone().update(cx, |s, _| {
            s.hosts.retain(
                |id, _| !matches!(&id.machine, kernel::calls::Machine::Host(h) if h == host),
            );
        });
    }
}

fn select_local(workspace: String, cx: &mut App) {
    State::global(cx).update(cx, |s, _| s.selection = None);
    switch_workspace(&ScopeId::local(workspace), cx);
}

fn select_workspace(scope: &Scope, workspace: String, cx: &mut App) {
    let from = scope.id().clone();
    if from.is_local() {
        return select_local(workspace, cx);
    }
    if Workspace::get(cx).scope().id() != &from || workspace == from.workspace {
        return;
    }
    let state = State::global(cx);
    let remote = Remote::workspace(scope, workspace, cx);
    let target = remote.read(cx).scope().id().clone();
    let selection = if remote.read(cx).state() == &LinkState::Online {
        crate::remote::update_host_remote(remote.clone(), cx);
        switch_workspace(&target, cx);
        None
    } else {
        let target = target.clone();
        Some(cx.observe(&remote, move |remote, cx| {
            if remote.read(cx).state() == &LinkState::Online {
                State::global(cx).update(cx, |s, _| s.selection = None);
                if Workspace::get(cx).scope().id() == &from {
                    crate::remote::update_host_remote(remote, cx);
                    switch_workspace(&target, cx);
                }
            }
        }))
    };
    state.update(cx, |s, _| {
        s.hosts.insert(target, remote);
        s.selection = selection;
    });
}

fn switch_workspace(id: &ScopeId, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| w.switch_scope(id, cx));
}

fn say(text: String, error: bool, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| a.say(text, error, cx));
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
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let label = label.into();
    let tip = SharedString::from(format!("{label} — {title}"));
    ui::pressable_shrink(id)
        .test_support()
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
        .when(!open, |b| {
            b.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
}

/// A widget's muted chevron.
fn caret(cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .text_color(theme(cx).muted)
        .child(Icon::Down.size(px(12.)))
}
