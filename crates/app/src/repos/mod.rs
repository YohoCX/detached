//! Sidebar, workspaces, repo switcher, branches, sync, settings and accounts.

mod api;
pub(crate) mod branches;
mod folders;
mod pages;
pub(crate) mod places;
mod sidebar;
pub(crate) mod status;
mod sync;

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
pub(crate) use places::LOCAL_NAME;
use places::pill as workspaces;
use sidebar::sidebar;
use sync::sync_buttons;

use crate::actions::{self, Registration};
use crate::dock::{self, AppSpec};
use crate::settings;
use crate::shell::{self, TopBar};
use branches::Intent;
use kernel::activity::Activity;
use kernel::calls::{Scope, ScopeId, WorkspaceEdit};
use kernel::remote::Remote;
use kernel::workspace::Workspace;
pub(crate) use sync::pull as pull_repo;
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
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "repos",
            since: "0.9.0",
            welcome: true,
            order: 10,
            title: "Repositories",
            steps: vec![crate::tour::Step {
                target: "rail.repos",
                title: "Repositories",
                body: "See every repository in your workspace, its branch, and its git status at a glance.",
                chord: None,
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "places",
            since: "0.9.0",
            welcome: true,
            order: 100,
            title: "Places",
            steps: vec![crate::tour::Step {
                target: "workspaces",
                title: "Places",
                body: "Switch between this machine, paired remote hosts, workspaces, and their sessions.",
                chord: Some(crate::tour::Chord::Action("workspace.switch")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "knowledge-base",
            since: "0.9.3",
            welcome: false,
            order: 50,
            title: "Read-only knowledge base",
            steps: vec![
                crate::tour::Step {
                    target: "rail.repos",
                    title: "Mark a repo read-only",
                    body: "Right-click any repository or folder in Repositories and choose \"Use as knowledge base\" to keep it read-only.",
                    chord: None,
                    prepare: Some(crate::tour::prepare_overview),
                },
                crate::tour::Step {
                    target: "settings.knowledge",
                    title: "Agents read, never write",
                    body: "Agents receive your knowledge base repos as read-only context and never write to them. Manage them or make one writable again here in Settings › Workspace settings.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("workspace", w, cx)),
                },
            ],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "places-switcher",
            since: "0.9.4",
            welcome: false,
            order: 20,
            title: "Places switcher",
            steps: vec![
                crate::tour::Step {
                    target: "workspaces",
                    title: "Places switcher",
                    body: "Click the Places pill or press the shortcut to switch machines, workspaces, and sessions from one compact popover.",
                    chord: Some(crate::tour::Chord::Action("workspace.switch")),
                    prepare: Some(crate::tour::prepare_overview),
                },
                crate::tour::Step {
                    target: "places.filter",
                    title: "Filter across every place",
                    body: "Type to filter local workspaces, paired remote hosts, and their sessions. Press Enter to switch right away.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen("places", "workspace.switch", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "places.footer",
                    title: "Drill into sessions",
                    body: "Press Right on any workspace to browse its sessions, or open a row menu to rename, create, or pair a host.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen("places", "workspace.switch", w, cx)
                    }),
                },
            ],
        },
    );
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
                    ui::overlay::close(w, cx);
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
            settings::open(cx, "accounts");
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

pub(crate) fn add_folder_items(menu: ui::DrawnMenu) -> ui::DrawnMenu {
    menu.item("Add folder…", |w, cx| add_folders(false, w, cx))
        .item("Add knowledge base folder…", |w, cx| {
            add_folders(true, w, cx)
        })
}

pub(crate) fn add_folder_menu() -> ui::DrawnMenu {
    add_folder_items(ui::DrawnMenu::default())
}

fn add_folders(read_only: bool, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    if !scope.id().is_local() {
        return folders::open_with_mode(scope, read_only, window, cx);
    }
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: true,
        prompt: None,
    });
    kernel::spawn(cx, async move |cx| {
        let mut scope = scope;
        let paths = match picked.await {
            Ok(Ok(Some(paths))) => paths,
            Ok(Err(e)) => return cx.update(|cx| say(e.to_string(), true, cx)),
            _ => return,
        };
        for path in paths {
            let path = path.to_string_lossy().into_owned();
            let edit = if read_only {
                WorkspaceEdit::AddKnowledgeFolder(path)
            } else {
                WorkspaceEdit::AddFolder(path)
            };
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
    kernel::spawn(cx, async move |cx| {
        let result = done.await;
        cx.update(|cx| match result {
            Ok(id) => then(id, cx),
            Err(error) => say(error.to_string(), true, cx),
        });
    })
}

pub(crate) fn cancel_selection(cx: &mut App) {
    if let Some(g) = cx.try_global::<GlobalState>() {
        g.0.clone().update(cx, |s, _| s.selection.clear());
    }
}

pub(crate) fn remove_host_scopes(host: &str, cx: &mut App) {
    if let Some(g) = cx.try_global::<GlobalState>() {
        g.0.clone().update(cx, |s, _| {
            s.selection.clear();
            s.hosts.retain(
                |id, _| !matches!(&id.machine, kernel::calls::Machine::Host(h) if h == host),
            );
        });
    }
}

pub(crate) fn open_places_sessions(query: String, window: &mut Window, cx: &mut App) {
    places::open_sessions(query, window, cx);
}

fn select_workspace(scope: &Scope, workspace: String, cx: &mut App) {
    let target = ScopeId {
        machine: scope.id().machine.clone(),
        workspace,
    };
    places::switch_only(target, cx);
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
