//! What features call to add a Settings page and to open Settings at one.

use std::collections::HashSet;
use std::rc::Rc;

use detached_core::state::AppState;
use gpui_kit::{
    AnyView, App, AppContext, Context, EntityId, Global, IntoElement, Render, SharedString,
    Subscription, Task, Window, WindowId,
};
use kernel::calls::{Machine, Scope, ScopeId, SettingsPage};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::patterns::said;

pub(crate) use super::ground::{background, on_ground, tiles};
use super::{Close, GlobalOpener, GlobalPinnedRepo, Open, OpenTarget, Page, Pages, RepoTarget};

/// Where a page is listed, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    General,
    Agents,
    Connections,
    Repositories,
    Plugins,
    /// A section of a repository's page, not listed itself.
    Section,
}

impl Group {
    pub(super) fn title(self) -> &'static str {
        match self {
            Group::General => "General",
            Group::Agents => "Agents",
            Group::Connections => "Connections",
            Group::Repositories | Group::Section => "Repositories",
            Group::Plugins => "Plugins",
        }
    }
}

pub type View = fn(&mut Window, &mut App) -> AnyView;

/// Adds a page, made each time Settings opens; a group lists its pages in the order they came.
pub fn register_page(
    cx: &mut App,
    id: &'static str,
    title: &'static str,
    group: Group,
    view: View,
) {
    let page = Page {
        id,
        title,
        group,
        view,
    };
    cx.default_global::<Pages>().0.push(page);
}

pub fn register_page_after(
    cx: &mut App,
    after: &'static str,
    id: &'static str,
    title: &'static str,
    view: View,
) {
    let pages = &mut cx.default_global::<Pages>().0;
    let (at, group) = pages
        .iter()
        .position(|p| p.id == after)
        .map_or((pages.len(), Group::General), |at| {
            (at + 1, pages[at].group)
        });
    pages.insert(
        at,
        Page {
            id,
            title,
            group,
            view,
        },
    );
}

/// Writes through core; a failure is a notice.
pub(crate) fn save(
    cx: &mut App,
    write: impl FnOnce(&AppState) -> detached_core::error::Result<()> + Send + 'static,
) {
    let core = kernel::core(cx).clone();
    let saved = kernel::blocking::run(cx, move || write(&core));
    notice_failure(saved, cx);
}

pub(super) fn prefixed(prefix: &str, name: &str) -> SharedString {
    if prefix.is_empty() {
        SharedString::from(name.to_owned())
    } else {
        SharedString::from(format!("{prefix}{name}"))
    }
}

pub(crate) fn notice_failure<T: 'static>(
    done: Task<detached_core::error::Result<T>>,
    cx: &mut App,
) {
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}

/// Says whose settings a page changes when that is another machine.
pub(crate) fn on_host(id: &'static str, scope: &ScopeId, cx: &App) -> Option<impl IntoElement> {
    let Machine::Host(host) = &scope.machine else {
        return None;
    };
    let line = format!("On {}", crate::remote::host_name(host, cx));
    Some(said(id, line, Tone::Dim))
}

pub(crate) fn accounts_in(data: &SettingsPage) -> usize {
    super::accounts::entries(data).len()
}

/// A page that shows the settings and nothing of its own.
pub(crate) fn shows_settings<P: Render>(page: P, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        cx.observe(&Settings::global(cx), |_, _, cx| cx.notify())
            .detach();
        page
    })
    .into()
}

type Why = fn(&App) -> Option<&'static str>;

#[derive(Default)]
struct Waits(Vec<(&'static str, Why)>);

impl Global for Waits {}

/// Marks page `id` in the menu while `why` says that something on it waits for the owner.
pub fn mark_page(cx: &mut App, id: &'static str, why: Why) {
    cx.default_global::<Waits>().0.push((id, why));
}

pub(super) fn waits(cx: &App, id: &str) -> Option<&'static str> {
    let marks = &cx.try_global::<Waits>()?.0;
    (marks.iter().filter(|(page, _)| *page == id)).find_map(|(_, why)| why(cx))
}

/// Where the page that had this `id` in 0.10 is now.
fn moved(id: &'static str) -> &'static str {
    match id {
        "cli" | "help" => "updates",
        "git" => "accounts",
        id => id,
    }
}

/// The windows Settings are open in, where they stand in place of all else.
#[derive(Default)]
struct Shown(HashSet<WindowId>);

impl Global for Shown {}

pub(super) fn set_shown(window: WindowId, on: bool, cx: &mut App) {
    let all = &mut cx.default_global::<Shown>().0;
    match on {
        true => all.insert(window),
        false => all.remove(&window),
    };
    cx.refresh_windows();
}

pub(crate) fn shown(window: &Window, cx: &App) -> bool {
    let id = window.window_handle().window_id();
    cx.try_global::<Shown>().is_some_and(|s| s.0.contains(&id))
}

/// Opens Settings at page `id`, or shows that page when it is open.
pub fn open(cx: &mut App, id: &'static str) {
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone()
            .update(cx, |_, cx| cx.emit(Open(moved(id), window, None)));
    }
}

/// Opens Settings at page `id` targeting `repo` without changing `Workspace::current()`.
pub fn open_repo(cx: &mut App, id: &'static str, repo: String) {
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| {
            cx.emit(Open(id, window, Some(OpenTarget::Repo(repo))));
        });
    }
}

/// Maps a worktree checkout path to its main repository; passes other paths through.
pub(super) fn project_of(repo: String, cx: &App) -> String {
    Workspace::get(cx)
        .repos()
        .iter()
        .find(|r| r.path == repo)
        .and_then(|r| r.worktree_of.clone())
        .unwrap_or(repo)
}

/// Opens the repository's own Settings tab.
type OpenRepository = fn(&str, &mut Window, &mut App);

struct GlobalOpenRepository(OpenRepository);

impl Global for GlobalOpenRepository {}

pub fn register_open_repository(cx: &mut App, open: OpenRepository) {
    cx.set_global(GlobalOpenRepository(open));
}

pub(super) fn open_repository_page(repo: &str, window: &mut Window, cx: &mut App) {
    if let Some(open) = cx.try_global::<GlobalOpenRepository>().map(|g| g.0) {
        open(repo, window, cx);
    }
}

/// Opens Settings on the repository's own Settings tab without changing Settings' page.
pub fn open_project(cx: &mut App, repo: String) {
    open_repo(cx, super::REPOSITORY_TARGET, project_of(repo, cx));
}

/// Opens Settings › Repositories, unfolding `repo` when given.
pub fn open_repositories(cx: &mut App, repo: Option<String>) {
    match repo {
        Some(repo) => open_repo(cx, super::REPOSITORIES_PAGE, project_of(repo, cx)),
        None => open(cx, super::REPOSITORIES_PAGE),
    }
}

/// Switches pages inside an open Settings dialog without changing its pinned repo.
pub(super) fn switch_page(cx: &mut App, id: &'static str) {
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| {
            cx.emit(Open(id, window, Some(OpenTarget::KeepRepo)))
        });
    }
}

/// The explicit repo target when opened via `open_repo` / `open_sharing_check`.
pub(crate) fn pinned_repo(cx: &App) -> Option<String> {
    match &cx.try_global::<GlobalPinnedRepo>()?.0.read(cx).target {
        RepoTarget::Pinned(repo) => Some(repo.clone()),
        RepoTarget::Closed | RepoTarget::Unpinned => None,
    }
}

/// The repo Settings pages act on: explicit target if set, else `dock::active_repo()`.
pub(crate) fn target_repo(cx: &App) -> Option<String> {
    pinned_repo(cx).or_else(|| crate::dock::active_repo(cx))
}

fn is_active_page(id: EntityId, cx: &App) -> bool {
    cx.try_global::<GlobalPinnedRepo>().is_some_and(|p| {
        let state = p.0.read(cx);
        state.target != RepoTarget::Closed && state.active_pages.contains(&id)
    })
}

pub(crate) fn observe_repo<V: 'static>(
    cx: &mut Context<V>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    let f = Rc::new(f);
    let g = f.clone();
    let workspace = Workspace::observe(cx, move |v, cx| {
        if is_active_page(cx.entity_id(), cx) {
            f(v, cx);
        }
    });
    match cx.try_global::<GlobalPinnedRepo>().map(|p| p.0.clone()) {
        Some(pinned) => Subscription::join(
            workspace,
            cx.observe(&pinned, move |v, _, cx| {
                if is_active_page(cx.entity_id(), cx) {
                    g(v, cx);
                }
            }),
        ),
        None => workspace,
    }
}

pub(crate) fn open_agent(scope: Scope, provider: &'static str, window: &Window, cx: &mut App) {
    show_agent(scope, provider, false, window, cx);
}

/// Opens Settings at the agent `provider` with its login begun.
pub(crate) fn log_in(scope: Scope, provider: &'static str, window: &Window, cx: &mut App) {
    show_agent(scope, provider, true, window, cx);
}

fn show_agent(scope: Scope, provider: &'static str, log_in: bool, window: &Window, cx: &mut App) {
    let window = window.window_handle().window_id();
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| {
            cx.emit(Open(
                "agents",
                Some(window),
                Some(OpenTarget::Agent {
                    scope,
                    provider,
                    log_in,
                }),
            ));
        });
    }
}

pub(super) fn open_shared_skill(
    repo: Option<String>,
    name: String,
    scope: detached_core::store::Scope,
    cx: &mut App,
) {
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    if let Some(repo) = repo {
        super::set_repo_target(RepoTarget::Pinned(repo), cx);
    }
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        let item = super::sharing::ItemFocus { name, scope };
        o.0.clone().update(cx, |_, cx| {
            cx.emit(Open("sharing", window, Some(OpenTarget::SharedSkill(item))));
        });
    }
}

/// Closes Settings, as for a page that hands over to a terminal.
pub fn close(cx: &mut App) {
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| cx.emit(Close(window)));
    }
}

pub(crate) fn open_sharing_check(repo: String, cx: &mut App) {
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    let scope = Workspace::get(cx).scope().id().clone();
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        let target = OpenTarget::SharingCheck(super::sharing::CheckLink { scope, repo });
        o.0.clone()
            .update(cx, |_, cx| cx.emit(Open("sharing", window, Some(target))));
    }
}
