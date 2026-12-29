//! The palette and find in files.

mod api;
mod find;
mod palette;
mod shortcuts;

pub(crate) use api::*;

use std::cell::Cell;

use gpui_kit::{AnyView, App, AppContext, Window};
use kernel::own::{own, owned, set_own};
use kernel::workspace::Workspace;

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
    /// Only the repository at hand is read, whatever the scope.
    narrow: bool,
    find: bool,
    tab_step: Cell<isize>,
    /// Ctrl was held as the tabs came up, so letting it go picks one.
    held: bool,
    checkout: Option<CheckoutAction>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            mode: None,
            scope: RepoScope::All,
            narrow: false,
            find: false,
            tab_step: Cell::new(0),
            held: false,
            checkout: None,
        }
    }
}

fn mode(cx: &App) -> Option<Mode> {
    owned::<Search>(cx)?.mode
}

fn scope(cx: &App) -> RepoScope {
    let Some(s) = owned::<Search>(cx) else {
        return RepoScope::All;
    };
    let repo = Workspace::get(cx).session_current().filter(|_| s.narrow);
    repo.map_or_else(|| s.scope.clone(), |repo| RepoScope::Pinned(repo.into()))
}

fn held(cx: &App) -> bool {
    owned::<Search>(cx).is_some_and(|s| s.held)
}

fn set_scope(scope: RepoScope, cx: &mut App) {
    let s = own::<Search>(cx);
    (s.scope, s.narrow) = (scope, false);
}

/// Go to File while it is open toggles between several repositories and the one at hand.
fn open(mode: Mode, cx: &mut App) {
    let many = scope(cx).mission_repos(Workspace::get(cx)).len() > 1;
    let s = own::<Search>(cx);
    s.find = false;
    s.checkout = None;
    if s.mode == Some(mode) && mode == Mode::File {
        s.narrow = many;
        if !many {
            s.scope = RepoScope::All;
        }
    } else if s.mode == Some(mode) && mode == Mode::Session {
        s.mode = None;
    } else {
        s.mode = Some(mode);
    }
}

fn open_tabs(by: isize, window: &mut Window, cx: &mut App) {
    if dock::tabs_at_hand(window, cx).0.len() > 1 {
        let search = own::<Search>(cx);
        if search.mode != Some(Mode::Tabs) {
            search.held = window.modifiers().control;
        }
        search.find = false;
        search.mode = Some(Mode::Tabs);
        search.checkout = None;
        search.tab_step.set(search.tab_step.get() + by);
    }
}

fn close(cx: &mut App) {
    let s = own::<Search>(cx);
    s.mode = None;
    s.checkout = None;
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    window::gives_way(
        |cx| {
            let search = own::<Search>(cx);
            search.find = false;
            close(cx);
        },
        cx,
    );
    window::overlay(cx, palette);
    window::overlay(cx, find);
    dock::register_focus_blocker(cx, "search.overlay", overlay_open);
    dock::register_checkout_picker(cx, |title, writes, f, w, cx| {
        choose_checkout(title, writes, f, w, cx)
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
    let w = Workspace::get(cx);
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
