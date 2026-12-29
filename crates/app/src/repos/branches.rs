//! The branch at the foot of the panel, and the list of a repository's branches (Mod+B, Leader B).

mod acts;
mod edits;
mod list;
mod own_commits;
mod pick;
pub(crate) mod readiness;
mod sheets;
mod state;
pub(super) mod tab;

use detached_core::sessions::MAIN;
use gpui_kit::{AnyView, App, AppContext, Context, IntoElement, Render, Subscription, Window, div};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::Icon;
use kit::controls::button;
use kit::tokens::width;
use state::BranchState;

use crate::window;
pub(crate) use edits::{land, lands};
pub(crate) use pick::{Chosen, all_names, branch_button, branch_pick, remote_names, short_names};

const LIST: &str = "branches.picker";
/// Letters of a branch in the foot, where there is room for them.
const MOST: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Checkout,
    New,
    Delete,
}

pub(crate) fn is_open(window: &Window, cx: &App) -> bool {
    window::afloat(window, cx).is_some_and(|name| name.starts_with("branches."))
}

pub fn toggle(window: &mut Window, cx: &mut App) {
    match is_open(window, cx) {
        true => window::sink(window, cx),
        false => open_for(Intent::Checkout, None, window, cx),
    }
}

pub fn open_for(intent: Intent, repo: Option<String>, window: &mut Window, cx: &mut App) {
    let target = (repo.clone()).or_else(|| Workspace::get(cx).session_current().map(Into::into));
    if target.is_some_and(|path| refuses(&path, cx)) {
        return;
    }
    let state = cx.new(|cx| BranchState::new(intent, repo, cx));
    if intent == Intent::New {
        let from = ("HEAD".into(), state.read(cx).head.clone());
        sheets::new_branch(state, from, "", window, cx);
    } else {
        list::open(state, window, cx);
    }
}

/// Says so when `repo` is only read.
fn refuses(repo: &str, cx: &mut App) -> bool {
    let w = Workspace::get(cx);
    let read_only = w.is_read_only(repo);
    if read_only {
        let name = w.name_of(repo).to_owned();
        kernel::activity::say(format!("{name} is read only"), true, cx);
    }
    read_only
}

/// The sheet for a branch of `repo` that starts at the commit `sha`.
pub fn new_branch_at(repo: &str, sha: &str, window: &mut Window, cx: &mut App) {
    if refuses(repo, cx) {
        return;
    }
    let state = cx.new(|cx| BranchState::new(Intent::New, Some(repo.to_owned()), cx));
    let from = (sha.to_owned(), kit::fmt::short_sha(sha, 8).to_owned());
    sheets::new_branch(state, from, "", window, cx);
}

/// The branch at the foot of the panel; nothing with no current repo.
pub fn branches(_window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Widget {
        _workspace: Workspace::observe(cx, |_: &mut Widget, cx| cx.notify()),
    })
    .into()
}

struct Widget {
    _workspace: Subscription,
}

impl Render for Widget {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let Some(current) = w.session_current() else {
            return div().into_any_element();
        };
        let read_only = w.is_read_only(current);
        let st = Repo::get(cx, current).and_then(Repo::status);
        let branch = |path: &str| Repo::get(cx, path)?.status()?.branch.as_ref();
        let mut repos = w.session_repos().iter();
        let shared = w.session_id() != MAIN && repos.all(|r| branch(&r.path) == branch(current));
        let named = w.session_repos().len() > 1 && !shared;
        let label = st.map_or("—".to_string(), |st| {
            let head = st
                .head
                .as_deref()
                .map_or("?", |h| kit::fmt::short_sha(h, 8));
            st.branch.clone().unwrap_or(format!("{head} (detached)"))
        });
        let label = match named {
            true => format!("{} · {label}", w.name_of(current)),
            false => label,
        };
        let counts = st.and_then(|st| list::ahead_behind(st.ahead, st.behind));
        let read = read_only.then(|| "Read only".into());
        let aside: Vec<_> = read.into_iter().chain(counts).collect();
        let tip = format!("{label} — Branches");
        let pill = button("branches", label)
            .quiet()
            .shrinks(width::letters(MOST))
            .picked(is_open(window, cx))
            .tip(tip);
        let pill = match aside.is_empty() {
            true => pill,
            false => pill.aside(aside.join(" ")),
        };
        match read_only {
            true => pill.icon(Icon::Book).disabled(true),
            false => (pill.icon(Icon::Branch).opens()).on_click(|_, window, cx| toggle(window, cx)),
        }
        .into_any_element()
    }
}
