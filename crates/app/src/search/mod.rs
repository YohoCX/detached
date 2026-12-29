//! The palette and find in files.

mod api;
mod find;
mod palette;
mod shortcuts;

pub(crate) use api::*;

use std::cell::Cell;

use gpui_kit::{AnyView, App, AppContext, Window};
use kernel::own::{own, owned, set_own};

use crate::actions::{self, Registration};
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
    /// By its title, and whether the checkout is written in.
    Checkout(&'static str, bool),
}

impl Mode {
    /// The palette's title, which is also its action's.
    fn title(self) -> &'static str {
        match self {
            Mode::Everywhere => "Search everywhere",
            Mode::File => "Go to file",
            Mode::Action => "Find action",
            Mode::Vcs => "VCS operations",
            Mode::Recent => "Recent files",
            Mode::Session => "Switch mission or tab",
            Mode::Tabs => "Switch tab",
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
    tab_release: bool,
    checkout: Option<CheckoutAction>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            mode: None,
            scope: RepoScope::All,
            find: false,
            tab_step: Cell::new(0),
            tab_release: false,
            checkout: None,
        }
    }
}

fn mode(cx: &App) -> Option<Mode> {
    owned::<Search>(cx)?.mode
}

fn scope(cx: &App) -> RepoScope {
    owned::<Search>(cx).map_or(RepoScope::All, |s| s.scope.clone())
}

/// Go to File while it is open toggles between the active multi-repo scope and the current repo.
fn open(mode: Mode, cx: &mut App) {
    let w = kernel::workspace::Workspace::get(cx);
    let in_mission =
        w.session_id() != detached_core::sessions::MAIN && !w.session_repos().is_empty();
    let many = scope(cx).mission_repos(w).len() > 1;
    let current = w.session_current().map(String::from);
    let s = own::<Search>(cx);
    s.find = false;
    s.checkout = None;
    s.tab_release = false;
    if s.mode == Some(mode) && mode == Mode::File {
        s.scope = match (many, in_mission, current) {
            (true, true, Some(repo)) => RepoScope::Pinned(repo),
            (true, false, Some(_)) => RepoScope::Follow,
            _ => RepoScope::All,
        };
    } else if s.mode == Some(mode) {
        s.mode = None;
    } else {
        s.mode = Some(mode);
    }
}

fn open_tabs(by: isize, window: &Window, cx: &mut App) {
    if crate::dock::focused_tabs(window, cx).0.len() > 1 {
        let search = own::<Search>(cx);
        if search.mode != Some(Mode::Tabs) {
            search.tab_release = window.modifiers().control;
        }
        search.mode = Some(Mode::Tabs);
        search.find = false;
        search.checkout = None;
        search.tab_step.set(search.tab_step.get() + by);
    }
}

fn clear_palette(s: &mut Search) {
    s.mode = None;
    s.tab_release = false;
    s.tab_step.set(0);
    s.checkout = None;
}

fn close(cx: &mut App) {
    clear_palette(own::<Search>(cx));
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    window::gives_way(
        |cx| {
            let search = own::<Search>(cx);
            search.find = false;
            clear_palette(search);
        },
        cx,
    );
    window::overlay(cx, palette);
    window::overlay(cx, find);
    dock::register_focus_blocker(cx, "search.overlay", overlay_open);
    dock::register_checkout_picker(cx, |title, f, w, cx| {
        choose_checkout(title, false, f, w, cx)
    });
    vec![actions::register(cx, "keymap.sheet", shortcuts::toggle)]
}

/// The palette, drawn over the window while open; it registers the palette actions.
fn palette(window: &mut Window, cx: &mut App) -> AnyView {
    set_own(Search::default(), cx);
    cx.new(|cx| palette::Palette::new(window, cx)).into()
}

/// Find in Files, drawn over the window while open; it registers find.inFiles.
fn find(window: &mut Window, cx: &mut App) -> AnyView {
    own::<Search>(cx);
    cx.new(|cx| find::Find::new(window, cx)).into()
}

/// The checkouts quick search reads, and the historical tree when it reads a single checkout.
fn source(scope: &RepoScope, cx: &gpui_kit::App) -> (Vec<String>, Option<String>) {
    let w = kernel::workspace::Workspace::get(cx);
    let repos: Vec<_> = scope
        .mission_repos(w)
        .into_iter()
        .map(String::from)
        .collect();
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
