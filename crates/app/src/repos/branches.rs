//! The branch at the foot of the panel, and the list of a repository's branches (Mod+B, Leader B).

mod acts;
mod edits;
mod list;
mod own_commits;
mod sheets;
mod state;
pub(super) mod tab;

use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Subscription,
    Window, div, prelude::FluentBuilder,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use state::BranchState;
use ui::key_hints::HintClick;
use ui::{self, Icon, text, theme, theme::mono};

use super::{caret, widget};
use crate::window;

const LIST: &str = "branches.picker";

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
    let w = Workspace::get(cx);
    let target = repo.as_deref().or_else(|| w.session_current());
    if let Some(path) = target.filter(|p| w.is_read_only(p)) {
        let name = w.name_of(path).to_owned();
        kernel::activity::say(
            format!("{name} is a read-only knowledge base repository."),
            true,
            cx,
        );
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
        let t = theme(cx);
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
        let repo_name = named.then(|| w.name_of(current).to_owned());
        let label = st.map_or("—".to_string(), |st| {
            let head = st.head.as_deref().map_or("?", |h| ui::fmt::short_sha(h, 8));
            st.branch.clone().unwrap_or(format!("{head} (detached)"))
        });
        let counts: Vec<_> = st.map_or(vec![], |st| {
            [("↑", st.ahead), ("↓", st.behind)]
                .into_iter()
                .filter(|(_, n)| *n > 0)
                .map(|(a, n)| format!("{a}{n}"))
                .collect()
        });
        let display = match &repo_name {
            Some(name) => format!("{name} · {label}"),
            None => label.clone(),
        };
        let aria = if counts.is_empty() {
            display
        } else {
            format!("{display} {}", counts.join(" "))
        };
        let pill = widget("branches", "Branches", aria, is_open(window, cx), cx)
            .max_w(theme::control::branch_max())
            .map(|b| match read_only {
                true => b.opacity(0.85),
                false => b.on_hint_click(|_, window, cx| toggle(window, cx)),
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_color(if read_only { t.muted } else { t.accent })
                    .child(
                        if read_only { Icon::Book } else { Icon::Branch }
                            .size(theme::control::ICON),
                    ),
            )
            .when_some(repo_name, |b, name| {
                b.child(
                    div()
                        .flex_none()
                        .max_w(theme::control::repo_chip_max())
                        .truncate()
                        .text_color(t.muted)
                        .child(name),
                )
            })
            .child(div().min_w_0().truncate().child(label))
            .children(read_only.then(|| ui::badge("Read only", t.muted, cx)))
            .children(counts.into_iter().map(|c| {
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(c)
            }))
            .when(!read_only, |b| b.child(caret(cx)));
        ui::disabled(pill, read_only)
            .test_support()
            .into_any_element()
    }
}
