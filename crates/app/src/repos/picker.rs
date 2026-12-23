//! Header repository scope and picker, backed by `Workspace` and `Repo`.

use std::rc::Rc;

use gpui_kit::base::Popup;
use gpui_kit::{App, Context, ElementId, SharedString, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::controls::{MenuButton, button, item, menu, menu_button};
use kit::tokens::width;
use ui::{RepoOption, RepoPickerOptions};

/// Which repository a view shows; `Follow` tracks `Workspace::session_current()` until pinned, and
/// all of the workspace's while the mission has none.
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
                .repos_at_hand()
                .iter()
                .any(|r| r.path == *path)
                .then_some(path.as_str())
                .or_else(|| w.session_current()),
            Self::All => None,
        }
    }

    /// Every repo this scope covers.
    pub fn repos<'a>(&'a self, w: &'a Workspace) -> Vec<&'a str> {
        match self.resolve(w) {
            Some(repo) => vec![repo],
            None => w.repos_at_hand().iter().map(|r| r.path.as_str()).collect(),
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// Replaces a view's repo scope when changed, then refreshes and notifies the view.
pub fn apply_repo_scope<T: 'static>(
    view: &mut T,
    scope: RepoScope,
    slot: fn(&mut T) -> &mut RepoScope,
    follow: fn(&mut T, &mut Context<T>),
    cx: &mut Context<T>,
) {
    if *slot(view) != scope {
        *slot(view) = scope;
        follow(view, cx);
        cx.notify();
    }
}

/// What a picker offers; nothing with fewer than 2 repos at hand.
fn options(scope: &RepoScope, allow_all: bool, cx: &App) -> Option<RepoPickerOptions> {
    let w = Workspace::get(cx);
    let repos = w.repos_at_hand();
    if repos.len() < 2 {
        return None;
    }
    let current = scope.resolve(w).map(str::to_owned);
    let all = allow_all && current.is_none();
    let label: SharedString = if all {
        "All repos".into()
    } else {
        current
            .as_deref()
            .map(|p| w.name_of(p).to_owned())
            .unwrap_or_else(|| "Repository".to_owned())
            .into()
    };
    let items = repos
        .iter()
        .map(|repo| {
            let branch = Repo::get(cx, &repo.path)
                .and_then(Repo::status)
                .and_then(|s| s.branch.clone());
            let hint = match (branch, repo.read_only) {
                (Some(b), true) => Some(format!("{b} · Read only")),
                (None, true) => Some("Read only".into()),
                (b, false) => b,
            };
            RepoOption {
                path: repo.path.clone(),
                name: repo.name.clone(),
                hint,
                checked: !all && current.as_deref() == Some(repo.path.as_str()),
            }
        })
        .collect();
    let read_only = !all && current.as_deref().is_some_and(|p| w.is_read_only(p));
    Some(RepoPickerOptions {
        label,
        read_only,
        all_checked: allow_all.then_some(all),
        items,
    })
}

/// Header repo selector for views. Returns `None` with fewer than 2 repos at hand.
/// Picking a repo pins this view without changing `Workspace::current()`.
pub fn repo_picker(
    id: impl Into<ElementId>,
    scope: &RepoScope,
    allow_all: bool,
    on_pick: impl Fn(RepoScope, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Option<Popup> {
    let options = options(scope, allow_all, cx)?;
    Some(ui::repo_picker(
        id,
        options,
        move |picked, w, cx| on_pick(picked.map_or(RepoScope::All, RepoScope::Pinned), w, cx),
        window,
        cx,
    ))
}

/// The same choice in the kit's look.
pub(crate) fn repo_menu(
    id: impl Into<ElementId>,
    scope: &RepoScope,
    allow_all: bool,
    on_pick: impl Fn(RepoScope, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<MenuButton> {
    let shown = options(scope, allow_all, cx)?;
    let trigger = button(id, shown.label)
        .quiet()
        .shrinks(width::tag())
        .opens();
    let (scope, on_pick) = (scope.clone(), Rc::new(on_pick));
    Some(menu_button(trigger, move |cx| {
        let Some(options) = options(&scope, allow_all, cx) else {
            return menu();
        };
        let choice = |n: usize, name: String, checked, to: RepoScope| {
            let pick = on_pick.clone();
            item(("repo", n), name)
                .checked(checked)
                .on_click(move |window, cx| pick(to.clone(), window, cx))
        };
        let mut all = menu();
        if let Some(checked) = options.all_checked {
            all = all
                .item(choice(0, "All repos".into(), checked, RepoScope::All))
                .line();
        }
        for (n, repo) in options.items.into_iter().enumerate() {
            let row = choice(n + 1, repo.name, repo.checked, RepoScope::Pinned(repo.path));
            all = all.item(match repo.hint {
                Some(hint) => row.place(hint),
                None => row,
            });
        }
        all
    }))
}
