//! The palette and find in files.

mod api;
mod find;
mod palette;

pub(crate) use api::*;

use std::cell::Cell;

use gpui_kit::{AnyView, App, AppContext, Global, Window};

use crate::actions::Registration;
use crate::dock;
use crate::repos::RepoScope;
use crate::window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Everywhere,
    File,
    Action,
    Vcs,
    Recent,
    Session,
    Tabs,
    Checkout(&'static str, bool),
}

impl Mode {
    /// The palette's title, which is also its action's.
    fn title(self) -> &'static str {
        match self {
            Mode::Everywhere => "Search Everywhere",
            Mode::File => "Go to File",
            Mode::Action => "Find Action",
            Mode::Vcs => "VCS Operations",
            Mode::Recent => "Recent Files",
            Mode::Session => "Switch Session or Tab",
            Mode::Tabs => "Switch Tab",
            Mode::Checkout(title, _) => title,
        }
    }
}

type CheckoutAction = Box<dyn FnOnce(String, &mut Window, &mut App)>;

struct Search {
    mode: Option<Mode>,
    scope: RepoScope,
    find: bool,
    tab_step: Cell<isize>,
    checkout: Option<CheckoutAction>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            mode: None,
            scope: RepoScope::All,
            find: false,
            tab_step: Cell::new(0),
            checkout: None,
        }
    }
}

impl Global for Search {}

/// Go to File while it is open toggles between All repos and the current repo.
fn open(mode: Mode, cx: &mut App) {
    let s = cx.global_mut::<Search>();
    s.checkout = None;
    if s.mode == Some(mode) && mode == Mode::File {
        s.scope = if s.scope.is_all() {
            RepoScope::Follow
        } else {
            RepoScope::All
        };
    } else if s.mode == Some(mode) && mode == Mode::Session {
        s.mode = None;
    } else {
        s.mode = Some(mode);
    }
}

fn open_tabs(by: isize, cx: &mut App) {
    if crate::dock::focused_tabs(cx).0.len() > 1 {
        let search = cx.global_mut::<Search>();
        search.mode = Some(Mode::Tabs);
        search.checkout = None;
        search.tab_step.set(search.tab_step.get() + by);
    }
}

fn close(cx: &mut App) {
    let s = cx.global_mut::<Search>();
    s.mode = None;
    s.checkout = None;
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    window::gives_way(
        |cx| {
            let search = cx.global_mut::<Search>();
            search.find = false;
            close(cx);
        },
        cx,
    );
    window::overlay(cx, palette);
    window::overlay(cx, find);
    dock::register_focus_blocker(cx, "search.overlay", overlay_open);
    dock::register_checkout_picker(cx, |title, writable, f, w, cx| {
        choose_checkout_in(title, writable, f, w, cx);
    });
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "files-picker",
            since: "0.9.0",
            welcome: true,
            order: 50,
            title: "Go to file",
            steps: vec![crate::tour::Step {
                target: "rail.files",
                title: "Go to file",
                body: "Jump straight to any file across your repositories, or toggle the file tree from the rail.",
                chord: Some(crate::tour::Chord::Action("file.goto")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "session-picker",
            since: "0.9.0",
            welcome: true,
            order: 60,
            title: "Switch sessions",
            steps: vec![crate::tour::Step {
                target: "overview.dispatch",
                title: "Switch sessions & tabs",
                body: "Jump between sessions, open chats, tabs, or merge requests by number.",
                chord: Some(crate::tour::Chord::Action("session.switch")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "command-palette",
            since: "0.9.0",
            welcome: true,
            order: 70,
            title: "Find Action",
            steps: vec![crate::tour::Step {
                target: "status.bar",
                title: "Find Action",
                body: "Run any command in Detached by name, including restarting this tour or checking What's new.",
                chord: Some(crate::tour::Chord::Action("action.find")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    vec![]
}

/// The palette, drawn over the window while open; it registers the palette actions.
fn palette(window: &mut Window, cx: &mut App) -> AnyView {
    cx.set_global(Search::default());
    cx.new(|cx| palette::Palette::new(window, cx)).into()
}

/// Find in Files, drawn over the window while open; it registers find.inFiles.
fn find(window: &mut Window, cx: &mut App) -> AnyView {
    cx.default_global::<Search>();
    cx.new(|cx| find::Find::new(window, cx)).into()
}

/// The checkouts quick search reads, and the historical tree when it reads a single checkout.
fn source(scope: &RepoScope, cx: &gpui_kit::App) -> (Vec<String>, Option<String>) {
    let w = kernel::workspace::Workspace::get(cx);
    let repos: Vec<_> = scope.repos(w).into_iter().map(String::from).collect();
    let revision = match repos.as_slice() {
        [repo] => kernel::repo::Repo::get(cx, repo).and_then(|r| r.tree_ref.clone()),
        _ => None,
    };
    (repos, revision)
}

fn at_rev(name: &str, rev: Option<&str>) -> String {
    rev.map_or_else(|| name.to_owned(), |rev| format!("{name} @ {rev}"))
}

fn source_label(repos: &[String], revision: Option<&str>, cx: &gpui_kit::App) -> String {
    match repos {
        [] => "No repository".into(),
        [repo] => {
            let name = kernel::workspace::Workspace::get(cx).name_of(repo);
            revision.map_or_else(
                || format!("{name} · Working tree"),
                |rev| format!("{name} @ {rev}"),
            )
        }
        _ => format!("Working trees · {} repositories", repos.len()),
    }
}
