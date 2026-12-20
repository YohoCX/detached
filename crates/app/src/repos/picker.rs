//! Header repository scope and picker, backed by `Workspace` and `Repo`.

use gpui_kit::base::Popup;
use gpui_kit::{App, Context, ElementId, SharedString, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use ui::{RepoOption, RepoPickerOptions};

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
    let options = RepoPickerOptions {
        label,
        read_only,
        all_checked: allow_all.then_some(all),
        items,
    };
    Some(ui::repo_picker(
        id,
        options,
        move |picked, w, cx| on_pick(picked.map_or(RepoScope::All, RepoScope::Pinned), w, cx),
        window,
        cx,
    ))
}
