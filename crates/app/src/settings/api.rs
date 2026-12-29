//! What features call to add a Settings page and to open Settings at one.

use std::collections::BTreeMap;
use std::rc::Rc;

use detached_core::adapters::Provider;
use detached_core::store::Scope as StoreScope;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, Global, IntoElement, Render,
    SharedString, Subscription, Window, WindowId,
};
use kernel::agents::Edit;
use kernel::calls::{Machine, Scope, ScopeId, SettingsEdit, SettingsPage};
use kernel::own::owned;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::patterns::said;

pub(crate) use super::ground::{background, on_ground, tiles};
use super::sharing::{self, LookAt};
use super::{Close, GlobalOpener, Open, OpenTarget, Page, Pages, PinnedRepo, RepoTarget};
use crate::pages;
use crate::util::notice_failure;

/// Where a page is listed, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    General,
    Agents,
    Connections,
    Repositories,
    Plugins,
}

impl Group {
    pub(super) fn title(self) -> &'static str {
        match self {
            Group::General => "General",
            Group::Agents => "Agents",
            Group::Connections => "Connections",
            Group::Repositories => "Repositories",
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

/// The id, the title and the group of each page, for a search from outside.
pub(crate) fn pages(cx: &App) -> Vec<(&'static str, &'static str, &'static str)> {
    let pages = cx.try_global::<Pages>().into_iter().flat_map(|p| &p.0);
    pages.map(|p| (p.id, p.title, p.group.title())).collect()
}

/// Changes a setting on the machine of `scope`; a failure is a notice.
pub(crate) fn save(scope: &Scope, edit: SettingsEdit, cx: &mut App) {
    notice_failure(scope.edit_settings(cx, edit), cx);
}

pub(super) fn prefixed(prefix: &str, name: &str) -> SharedString {
    if prefix.is_empty() {
        SharedString::from(name.to_owned())
    } else {
        SharedString::from(format!("{prefix}{name}"))
    }
}

/// Turns on an agent that is installed on the machine of `scope`.
pub(crate) fn turn_on(scope: &ScopeId, agent: &'static Provider, cx: &mut App) {
    if let Some(scope) = Workspace::get(cx).scope_in(scope) {
        notice_failure(
            scope.edit_agents(cx, Edit::Enabled(agent.id.into(), true)),
            cx,
        );
    }
}

const AWAY: &str = "It is not connected, so nothing changes here until it is back";
const OLDER: &str = "Detached there is older, so this does not change from here. Update it there";

/// Says whose settings a page changes when that is another machine, and that it is away.
pub(crate) fn on_host(id: &'static str, scope: &ScopeId, cx: &App) -> Vec<AnyElement> {
    let Machine::Host(host) = &scope.machine else {
        return vec![];
    };
    let line = said(
        id,
        format!("On {}", crate::remote::host_name(host, cx)),
        Tone::Dim,
    );
    let there = Workspace::get(cx).scope_in(scope);
    let away = there.is_none_or(|there| !there.is_connected());
    let away = away.then(|| said("settings.away", AWAY, Tone::Waits));
    let lines = [line].into_iter().chain(away);
    lines.map(IntoElement::into_any_element).collect()
}

/// Why a machine cannot be changed while disconnected.
pub(crate) fn away(scope: &Scope) -> Option<&'static str> {
    (!scope.is_connected()).then_some(AWAY)
}

/// Why the settings of its machine do not change from here now.
pub(crate) fn locked(scope: &Scope) -> Option<&'static str> {
    away(scope).or_else(|| scope.is_older().then_some(OLDER))
}

pub(crate) fn accounts_in(data: &SettingsPage) -> usize {
    super::accounts::entries(data).len()
}

/// A page that shows the settings of the open workspace's machine and nothing of its own.
pub(crate) fn shows_settings<P: Render>(page: fn(Scope) -> P, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    cx.new(|cx| {
        cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify())
            .detach();
        Settings::observe_shown(cx, |_, cx| cx.notify()).detach();
        page(scope)
    })
    .into()
}

/// The machine a page is of, when it is another one, and why nothing changes there now.
pub(crate) fn whose(id: &'static str, scope: &Scope, cx: &App) -> Vec<AnyElement> {
    let lines = on_host(id, scope.id(), cx).into_iter();
    lines.chain(why_older(scope)).collect()
}

pub(crate) fn why_older(scope: &Scope) -> Option<AnyElement> {
    let older = scope.is_older();
    older.then(|| said("settings.locked", OLDER, Tone::Waits).into_any_element())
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

pub(crate) use crate::window::covered as shown;

/// Whether Settings is open on `page` in `window`, with no floating sheet over it.
pub(crate) fn shows_page(page: EntityId, window: &Window, cx: &App) -> bool {
    let id = window.window_handle().window_id();
    crate::window::covered_in(id, cx)
        && crate::window::afloat(window, cx).is_none()
        && crate::window::in_sight_in(page, id, cx)
}

fn ask(cx: &mut App, id: &'static str, window: Option<WindowId>, target: Option<OpenTarget>) {
    let window = window.or_else(|| crate::window::main_window(cx).map(|w| w.window_id()));
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        (o.0.clone()).update(cx, |_, cx| cx.emit(Open(id, window, target)));
    }
}

/// Opens Settings at page `id`, or shows that page when it is open.
pub fn open(cx: &mut App, id: &'static str) {
    ask(cx, moved(id), None, None);
}

/// Opens Settings at page `id` in `window`, or shows that page when it is open.
pub fn open_in(window: &Window, cx: &mut App, id: &'static str) {
    ask(
        cx,
        moved(id),
        Some(window.window_handle().window_id()),
        None,
    );
}

/// Opens Settings at page `id` targeting `repo` without changing `Workspace::current()`.
pub fn open_repo(cx: &mut App, id: &'static str, repo: String) {
    ask(cx, id, None, Some(OpenTarget::Repo(repo)));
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

/// What `all` has for the checkout `repo` itself, then what for its repository.
pub(crate) fn kept_for<'a, T>(
    all: &'a BTreeMap<String, T>,
    (scope, repo): (&ScopeId, &str),
    cx: &App,
) -> impl Iterator<Item = &'a T> {
    let w = Workspace::get(cx);
    let listed = w.repos_in(scope).iter().find(|r| r.path == repo);
    let main = listed.and_then(|r| r.worktree_of.clone());
    let paths = std::iter::once(repo.to_owned()).chain(main);
    paths.filter_map(move |path| {
        let same = |k: &&String| w.path_key_in(scope, k) == w.path_key_in(scope, &path);
        all.get(&path).or_else(|| all.get(all.keys().find(same)?))
    })
}

/// Opens the page of a repository with a tab of it in sight, and gives what the tab shows.
type OpenRepository = fn(&str, &'static str, &mut Window, &mut App) -> Option<AnyView>;

struct GlobalOpenRepository(OpenRepository);

impl Global for GlobalOpenRepository {}

pub fn register_open_repository(cx: &mut App, open: OpenRepository) {
    cx.set_global(GlobalOpenRepository(open));
}

/// Leaves Settings for a tab of the repository's own page.
pub(super) fn open_repository_tab(
    repo: &str,
    tab: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyView> {
    close_in(window, cx);
    let open = cx.try_global::<GlobalOpenRepository>()?.0;
    open(repo, tab, window, cx)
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

/// The same with the skills of `repo` unfolded.
pub(super) fn open_skills(cx: &mut App, repo: String) {
    ask(
        cx,
        super::REPOSITORIES_PAGE,
        None,
        Some(OpenTarget::Skills(repo)),
    );
}

/// The explicit repo target when opened via `open_repo`.
pub(crate) fn pinned_repo(cx: &App) -> Option<String> {
    match &owned::<Entity<PinnedRepo>>(cx)?.read(cx).target {
        RepoTarget::Pinned(repo) => Some(repo.clone()),
        RepoTarget::Closed | RepoTarget::Unpinned => None,
    }
}

/// The repo Settings pages act on: explicit target if set, else `dock::active_repo()`.
pub(crate) fn target_repo(cx: &App) -> Option<String> {
    pinned_repo(cx).or_else(|| crate::dock::active_repo(cx))
}

fn is_active_page(id: EntityId, cx: &App) -> bool {
    owned::<Entity<PinnedRepo>>(cx).is_some_and(|p| {
        let state = p.read(cx);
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
    match owned::<Entity<PinnedRepo>>(cx).cloned() {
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

/// Leaves Settings for the skill `name` among what `repo` shares.
pub(super) fn open_shared_skill(
    repo: &str,
    name: String,
    scope: StoreScope,
    window: &mut Window,
    cx: &mut App,
) {
    let shown = open_repository_tab(repo, "sharing", window, cx);
    if let Some(Ok(page)) = shown.map(|view| view.downcast::<sharing::Page>()) {
        page.update(cx, |page, cx| {
            page.look_at(LookAt::Skill { name, scope }, cx)
        });
    }
}

fn close_window(window: Option<WindowId>, cx: &mut App) {
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| cx.emit(Close(window)));
    }
}

/// Closes Settings, as for a page that hands over to a terminal.
pub fn close(cx: &mut App) {
    close_window(crate::window::main_window(cx).map(|w| w.window_id()), cx);
}

/// Closes Settings in `window`.
pub fn close_in(window: &Window, cx: &mut App) {
    close_window(Some(window.window_handle().window_id()), cx);
}

/// Shows what `repo` shares over what is in sight.
pub(crate) fn show_sharing(repo: &str, window: &mut Window, cx: &mut App) {
    over(repo, None, window, cx);
}

/// [`show_sharing`] at the check, which waits for a yes.
pub(crate) fn show_check(repo: &str, window: &mut Window, cx: &mut App) {
    over(repo, Some(LookAt::Check), window, cx);
}

fn over(repo: &str, look_at: Option<LookAt>, window: &mut Window, cx: &mut App) {
    let title = SharedString::from(format!("Sharing of {}", Workspace::get(cx).name_of(repo)));
    let view = sharing::page(repo, Some(title.clone()), look_at, cx);
    pages::push_over(title, view, None, window, cx);
}
