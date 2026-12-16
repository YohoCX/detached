//! Shared header repository picker (`RepoScope` + `repo_picker`) and muted `repo_chip` badge.

use std::rc::Rc;

use gpui_kit::base::{Popup, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Div, ElementId, FontWeight, InteractiveElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;

use super::theme::{control, radius, space, text, theme};
use super::{DrawnMenu, Icon, pressable_shrink};

/// Which repository a view shows; `Follow` tracks `Workspace::session_current()` until pinned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RepoScope {
    #[default]
    Follow,
    Pinned(String),
    All,
}

impl RepoScope {
    /// The single repo shown, or `None` in `All` mode (or when the session has no repos).
    pub fn resolve<'a>(&'a self, w: &'a Workspace) -> Option<&'a str> {
        match self {
            Self::Follow => w.session_current(),
            Self::Pinned(path) => w
                .session_repos()
                .iter()
                .any(|r| r.path == *path)
                .then_some(path.as_str())
                .or_else(|| w.session_current()),
            Self::All => None,
        }
    }

    /// Every repo covered by this scope in the current session.
    pub fn repos<'a>(&'a self, w: &'a Workspace) -> Vec<&'a str> {
        match self {
            Self::All => w.session_repos().iter().map(|r| r.path.as_str()).collect(),
            _ => self.resolve(w).into_iter().collect(),
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// Header repo selector for views. Returns `None` when the session has fewer than 2 repos.
/// Picking a repo pins this view without changing `Workspace::current()`.
pub fn repo_picker(
    id: impl Into<ElementId>,
    scope: &RepoScope,
    allow_all: bool,
    on_pick: impl Fn(RepoScope, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Option<Popup> {
    let w = Workspace::get(cx);
    let repos = w.session_repos();
    if repos.len() < 2 {
        return None;
    }
    let id = id.into();
    let menu_id = SharedString::from(format!("{id}.menu"));
    let all = allow_all && scope.is_all();
    let current = scope.resolve(w).map(str::to_owned);
    let label: SharedString = if all {
        "All repos".into()
    } else {
        current
            .as_deref()
            .map(|p| w.name_of(p).to_owned())
            .unwrap_or_else(|| "Repository".to_owned())
            .into()
    };

    let on_pick = Rc::new(on_pick);
    let mut menu = DrawnMenu::default();
    if allow_all {
        let pick = on_pick.clone();
        menu = menu
            .item("All repos", move |w, cx| pick(RepoScope::All, w, cx))
            .checked(all)
            .separator();
    }
    for repo in repos {
        let checked = !all && current.as_deref() == Some(repo.path.as_str());
        let path = repo.path.clone();
        let pick = on_pick.clone();
        let branch = Repo::get(cx, &repo.path)
            .and_then(Repo::status)
            .and_then(|s| s.branch.clone());
        let hint = match (branch, repo.read_only) {
            (Some(b), true) => Some(format!("{b} · Read only")),
            (None, true) => Some("Read only".into()),
            (b, false) => b,
        };
        menu = menu
            .item(repo.name.clone(), move |w, cx| {
                pick(RepoScope::Pinned(path.clone()), w, cx)
            })
            .checked(checked);
        if let Some(hint) = hint {
            menu = menu.hint_text(hint);
        }
    }

    let current_read_only = !all && current.as_deref().is_some_and(|p| w.is_read_only(p));
    let t = theme(cx);
    let tip = label.clone();
    let trigger = pressable_shrink(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label.clone())
        .h(control::height())
        .max_w(control::repo_picker_max())
        .px(space::MD)
        .gap(space::XS)
        .rounded(radius::ITEM)
        .bg(t.card)
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.fg)
        .hover(|s| s.bg(t.hover))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .child(
            div().flex_none().text_color(t.muted).child(
                if current_read_only {
                    Icon::Book
                } else {
                    Icon::Repo
                }
                .size(control::SMALL_ICON),
            ),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(label.clone().test_text(label)),
        )
        .children(current_read_only.then(|| super::badge("Read only", t.muted, cx)))
        .child(
            div()
                .flex_none()
                .text_color(t.muted)
                .child(Icon::Down.size(control::CHEVRON)),
        );

    Some(menu.button(menu_id, trigger, window, cx))
}

/// Muted repository badge for aggregated rows.
pub fn repo_chip(name: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    let name = name.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .max_w(control::repo_chip_max())
        .overflow_hidden()
        .px(space::SM)
        .py(space::XXS)
        .rounded(radius::BADGE)
        .bg(t.card)
        .text_color(t.muted)
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(name.clone().test_text(name)),
        )
}
