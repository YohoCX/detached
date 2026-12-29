//! The pages of the window. A feature registers its own; the menu opens them.

use std::collections::HashMap;

use detached_core::sessions::MAIN;
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyView, App, Entity, EntityId, FocusHandle, Focusable, Global, SharedString, Window, WindowId,
};
use kernel::own::{set_own, take_own};
use kernel::workspace::Workspace;
use kit::basis::Icon;

pub const TODAY: &str = "today";
pub const REPOSITORIES: &str = "repositories";
/// One repository; `Page::of` is its path.
pub const REPOSITORY: &str = "repository";
/// A file opened from outside.
pub const FILE: &str = "file";
pub const MACHINES: &str = "machines";
pub const FIRST: &str = "first-start";
pub const HISTORY: &str = "history";
pub const AGENTS: &str = "agents";
pub const ISSUES: &str = "issues";
pub const MERGE_REQUESTS: &str = "merge-requests";
/// One merge request; `Page::of` is its number and the path of its repository.
pub const MERGE_REQUEST: &str = "merge-request";
pub const PIPELINES: &str = "pipelines";
pub const DOCS: &str = "docs";
pub const PROCESSES: &str = "processes";
/// Of a machine; `Page::of` is its id, empty for this one.
pub const PORTS: &str = "ports";
pub const USAGE: &str = "usage";
pub const SETTINGS: &str = "settings";
/// The chat of the current mission with its panel; the window draws it itself.
pub const MISSION: &str = "mission";

/// Where the usual menu shows a page; a lower number stands higher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Menu(i32),
    More(i32),
    Hidden,
}

/// What a row of the menu or a tab says about what is behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Badge {
    Count(usize),
    /// A dot whose words come up under the pointer.
    State(kit::Tone, SharedString),
}

/// An open page, and of what when there are several.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Page {
    pub id: SharedString,
    pub of: Option<SharedString>,
}

impl Page {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            of: None,
        }
    }

    pub fn of(id: impl Into<SharedString>, what: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            of: Some(what.into()),
        }
    }

    /// The path of the repository it shows.
    fn repo(&self) -> Option<&str> {
        let of = self.of.as_deref()?;
        match &*self.id {
            REPOSITORY => Some(of),
            MERGE_REQUEST => of.split_once(' ').map(|(_, repo)| repo),
            _ => None,
        }
    }
}

/// New work as another place words it: a branch for an issue, a repository, a first message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub text: String,
    /// Paths; none leaves what is picked.
    pub repos: Vec<String>,
    pub branch: Option<String>,
}

#[derive(Clone)]
pub struct PageSpec {
    pub id: SharedString,
    pub title: SharedString,
    pub icon: Icon,
    pub place: Place,
    pub badge: Option<fn(&App) -> Option<Badge>>,
    /// Built when the page is first opened and kept until another workspace is shown.
    pub view: fn(&Page, &mut Window, &mut App) -> AnyView,
    /// It takes the whole window, the menu's place too.
    pub whole: bool,
    /// Opens over the window when a mission is open.
    pub floats: bool,
}

struct Open {
    now: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
    views: HashMap<Page, AnyView>,
    /// A page was gone to since the window is there.
    gone_on: bool,
}

impl Default for Open {
    fn default() -> Self {
        Self {
            now: Page::new(TODAY),
            back: vec![],
            forward: vec![],
            views: HashMap::new(),
            gone_on: false,
        }
    }
}

/// The one repository picked on a page's view; none for all of them.
pub type PickedRepo = fn(&AnyView, &App) -> Option<String>;

/// What gets keyboard focus when a page's view opens.
pub type FocusOf = fn(&AnyView, &App) -> Option<FocusHandle>;

/// Runs when a kept page's view comes back into sight.
pub type Shown = fn(&AnyView, &mut Window, &mut App);

#[derive(Clone, Copy)]
pub(crate) struct OverHost {
    pub show: fn(Page, SharedString, AnyView, Option<FocusHandle>, &mut Window, &mut App),
    pub push: fn(Option<Page>, SharedString, AnyView, Option<FocusHandle>, &mut Window, &mut App),
    pub pop: fn(&mut Window, &mut App) -> bool,
    pub close: fn(&mut Window, &mut App),
    /// Whether anything is over the page.
    pub up: fn(WindowId, &App) -> bool,
    /// The page that was put there first.
    pub shown: fn(WindowId, &App) -> Option<Page>,
    /// Whether any window shows the view now.
    pub in_sight: fn(EntityId, &App) -> bool,
}

#[derive(Default)]
struct Pages {
    specs: Vec<PageSpec>,
    picks: HashMap<&'static str, PickedRepo>,
    focuses: HashMap<&'static str, FocusOf>,
    shown: HashMap<&'static str, Shown>,
    over: Option<OverHost>,
    windows: HashMap<WindowId, Open>,
}

impl Global for Pages {}

const HISTORY_MOST: usize = 100;

/// Adds a page; one with the same id gives its place to it.
pub fn register(cx: &mut App, page: PageSpec) {
    let specs = &mut cx.default_global::<Pages>().specs;
    match specs.iter_mut().find(|p| p.id == page.id) {
        Some(old) => *old = page,
        None => specs.push(page),
    }
}

pub(crate) fn set_over_host(cx: &mut App, host: OverHost) {
    cx.default_global::<Pages>().over = Some(host);
}

/// Says that a repository is picked on the page `id`, and which.
pub fn picks_repo(cx: &mut App, id: &'static str, repo: PickedRepo) {
    cx.default_global::<Pages>().picks.insert(id, repo);
}

/// Registers what takes focus when page `id` opens.
pub fn focuses(cx: &mut App, id: &'static str, focus: FocusOf) {
    cx.default_global::<Pages>().focuses.insert(id, focus);
}

/// Registers what runs when a kept view of page `id` is shown again.
pub fn on_shown(cx: &mut App, id: &'static str, shown: Shown) {
    cx.default_global::<Pages>().shown.insert(id, shown);
}

pub fn focus_for<V: Focusable>(view: &AnyView, cx: &App) -> Option<FocusHandle> {
    Some(view.clone().downcast::<V>().ok()?.focus_handle(cx))
}

pub fn focus_of(id: &str, view: &AnyView, cx: &App) -> Option<FocusHandle> {
    let f = cx.try_global::<Pages>()?.focuses.get(id)?;
    f(view, cx)
}

/// What the page open in `window` is on: one repository, or none for all; nothing when none is
/// picked there.
pub fn picked_repo(window: WindowId, cx: &App) -> Option<Option<String>> {
    let pages = cx.try_global::<Pages>()?;
    let open = pages.windows.get(&window)?;
    if let Some(shown) = pages.over.and_then(|h| (h.shown)(window, cx))
        && let Some(repo) = pages.picks.get(shown.id.as_ref())
        && let Some(view) = open.views.get(&shown)
    {
        return Some(repo(view, cx));
    }
    let repo = pages.picks.get(open.now.id.as_ref())?;
    Some(repo(open.views.get(&open.now)?, cx))
}

/// Drops the pages `keep` refuses, as those of a plugin that was turned off.
pub fn retain(cx: &mut App, keep: impl Fn(&PageSpec) -> bool) {
    cx.default_global::<Pages>().specs.retain(keep);
}

pub fn spec(id: &str, cx: &App) -> Option<PageSpec> {
    let pages = cx.try_global::<Pages>()?;
    pages.specs.iter().find(|p| p.id == id).cloned()
}

/// The pages the menu can show, in its usual order.
pub fn listed(cx: &App) -> Vec<PageSpec> {
    let specs = cx.try_global::<Pages>().map(|pages| &pages.specs);
    let shown = specs.into_iter().flatten();
    let mut pages: Vec<_> = shown
        .filter(|page| page.place != Place::Hidden)
        .cloned()
        .collect();
    pages.sort_by_key(|page| page.place);
    pages
}

pub fn current(window: &Window, cx: &App) -> Page {
    current_in(window.window_handle().window_id(), cx)
}

pub fn current_in(window: WindowId, cx: &App) -> Page {
    cx.try_global::<Pages>()
        .and_then(|pages| pages.windows.get(&window))
        .map_or_else(|| Page::new(TODAY), |open| open.now.clone())
}

pub fn is_open(id: &str, window: &Window, cx: &App) -> bool {
    current(window, cx).id == id
}

pub fn open(id: &str, window: &mut Window, cx: &mut App) {
    open_page(Page::new(id.to_owned()), window, cx);
    to_page(window, cx);
}

/// Puts the keyboard in the open page.
fn to_page(window: &mut Window, cx: &mut App) {
    let page = current(window, cx);
    if let Some(view) = view(window, cx)
        && let Some(focus) = focus_of(&page.id, &view, cx)
    {
        window.focus(&focus, cx);
    }
}

fn resolve(page: Page, cx: &App) -> Page {
    if page.id == "events" {
        return Page::new(TODAY);
    }
    if page.id == MISSION {
        if page.of.is_none()
            && let Some(w) = Workspace::try_get(cx)
        {
            return Page::of(MISSION, w.session_id().to_owned());
        }
        return page;
    }
    if cx
        .try_global::<Pages>()
        .is_some_and(|pages| !pages.specs.is_empty())
        && spec(&page.id, cx).is_none()
    {
        return Page::new(TODAY);
    }
    page
}

fn mission_alive(id: &str, cx: &App) -> bool {
    let Some(w) = Workspace::try_get(cx) else {
        return true;
    };
    id == MAIN || w.sessions().iter().any(|s| s.id == id && s.visible())
}

pub fn open_page(page: Page, window: &mut Window, cx: &mut App) {
    close_over(window, cx);
    let page = resolve(page, cx);
    let open = opened(window, cx);
    open.gone_on = true;
    if open.now == page {
        return;
    }
    let was = std::mem::replace(&mut open.now, page.clone());
    open.back.push(was);
    if open.back.len() > HISTORY_MOST {
        open.back.remove(0);
    }
    open.forward.clear();
    sync_seen(cx);
    notify_shown(&page, window, cx);
    window.refresh();
}

/// Shows `page` in a float over the mission when its spec allows it, or opens it as a page.
/// Calling it again for the page already floating closes the float.
pub fn over(page: Page, window: &mut Window, cx: &mut App) {
    let page = resolve(page, cx);
    let host = cx.try_global::<Pages>().and_then(|p| p.over);
    let wid = window.window_handle().window_id();
    if let Some(host) = host
        && (host.shown)(wid, cx).is_some_and(|shown| shown.id == page.id)
    {
        (host.close)(window, cx);
        return;
    }
    let Some(spec) = spec(&page.id, cx) else {
        open_page(page, window, cx);
        return;
    };
    if spec.floats
        && is_open(MISSION, window, cx)
        && let Some(host) = host
    {
        notify_shown(&page, window, cx);
        if let Some(view) = view_for(&page, window, cx) {
            let focus = focus_of(&page.id, &view, cx);
            (host.show)(page, spec.title, view, focus, window, cx);
            return;
        }
    }
    open_page(page, window, cx);
    to_page(window, cx);
}

/// Replaces the currently floating page without toggling it closed.
pub fn replace_over(page: Page, window: &mut Window, cx: &mut App) {
    let page = resolve(page, cx);
    let host = cx.try_global::<Pages>().and_then(|p| p.over);
    if let Some(spec) = spec(&page.id, cx)
        && spec.floats
        && is_floating(window, cx)
        && let Some(host) = host
    {
        notify_shown(&page, window, cx);
        if let Some(view) = view_for(&page, window, cx) {
            let focus = focus_of(&page.id, &view, cx);
            (host.show)(page, spec.title, view, focus, window, cx);
            return;
        }
    }
    open_page(page, window, cx);
}

/// Shows one item over the page; over what stands there already it has a way back.
pub fn push_over(
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    peek(None, title, view, focus, window, cx);
}

/// [`push_over`] for an item that has a `page` of its own to open as.
pub fn peek(
    page: Option<Page>,
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(host) = cx.try_global::<Pages>().and_then(|p| p.over) {
        (host.push)(page, title, view, focus, window, cx);
    }
}

/// Steps back inside an open float; false when nothing is pushed there.
pub fn pop_over(window: &mut Window, cx: &mut App) -> bool {
    cx.try_global::<Pages>()
        .and_then(|p| p.over)
        .is_some_and(|host| (host.pop)(window, cx))
}

/// Closes any floating page on `window`.
pub fn close_over(window: &mut Window, cx: &mut App) {
    if let Some(host) = cx.try_global::<Pages>().and_then(|p| p.over) {
        (host.close)(window, cx);
    }
}

pub fn floating(window: &Window, cx: &App) -> Option<Page> {
    floating_in(window.window_handle().window_id(), cx)
}

pub fn floating_in(window: WindowId, cx: &App) -> Option<Page> {
    let host = cx.try_global::<Pages>()?.over?;
    (host.shown)(window, cx)
}

pub fn is_floating(window: &Window, cx: &App) -> bool {
    is_floating_in(window.window_handle().window_id(), cx)
}

pub fn is_floating_in(window: WindowId, cx: &App) -> bool {
    let host = cx.try_global::<Pages>().and_then(|p| p.over);
    host.is_some_and(|host| (host.up)(window, cx))
}

pub fn floating_view<V: 'static>(id: &str, window: &Window, cx: &App) -> Option<Entity<V>> {
    let page = floating(window, cx).filter(|p| p.id == id)?;
    let pages = cx.try_global::<Pages>()?;
    let open = pages.windows.get(&window.window_handle().window_id())?;
    open.views.get(&page)?.clone().downcast::<V>().ok()
}

/// Opens Home with `work` in its field.
pub fn new_work(work: Work, window: &mut Window, cx: &mut App) {
    set_own(work, cx);
    open(TODAY, window, cx);
    window.refresh();
}

/// Opens Home with `repo`, or the main one of a worktree, picked for the work.
pub(crate) fn new_work_over(repo: Option<String>, window: &mut Window, cx: &mut App) {
    let main = repo.map(|path| {
        let repo = kernel::workspace::Workspace::get(cx)
            .repos()
            .iter()
            .find(|r| r.path == path);
        repo.and_then(|r| r.worktree_of.clone()).unwrap_or(path)
    });
    let work = Work {
        repos: main.into_iter().collect(),
        ..Work::default()
    };
    new_work(work, window, cx);
}

/// The work Home was opened for, once.
pub fn take_work(cx: &mut App) -> Option<Work> {
    take_own(cx)
}

pub(crate) fn gone_on(window: &Window, cx: &App) -> bool {
    let windows = cx.try_global::<Pages>().map(|pages| &pages.windows);
    let open = windows.and_then(|all| all.get(&window.window_handle().window_id()));
    open.is_some_and(|open| open.gone_on)
}

/// Goes one page back or forward; false when there is none.
pub fn step(forward: bool, window: &mut Window, cx: &mut App) -> bool {
    let page = loop {
        let candidate = {
            let open = opened(window, cx);
            let from = match forward {
                true => &mut open.forward,
                false => &mut open.back,
            };
            from.pop()
        };
        let Some(page) = candidate else {
            return false;
        };
        if page == current(window, cx) {
            continue;
        }
        if page.id == MISSION
            && let Some(id) = page.of.as_deref()
            && !mission_alive(id, cx)
        {
            continue;
        }
        break page;
    };
    let open = opened(window, cx);
    let was = std::mem::replace(&mut open.now, page.clone());
    match forward {
        true => open.back.push(was),
        false => open.forward.push(was),
    }
    if page.id == MISSION
        && let Some(id) = page.of.as_deref()
        && Workspace::try_get(cx).is_some()
    {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(id, cx));
    }
    sync_seen(cx);
    notify_shown(&page, window, cx);
    to_page(window, cx);
    window.refresh();
    true
}

fn notify_shown(page: &Page, window: &mut Window, cx: &mut App) {
    let Some(shown) = cx
        .try_global::<Pages>()
        .and_then(|pages| pages.shown.get(page.id.as_ref()).copied())
    else {
        return;
    };
    if let Some(view) = opened(window, cx).views.get(page).cloned() {
        shown(&view, window, cx);
    }
}

/// The kept view of `page`, built on first use.
pub fn view_for(page: &Page, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    if let Some(view) = opened(window, cx).views.get(page) {
        return Some(view.clone());
    }
    let view = (spec(&page.id, cx)?.view)(page, window, cx);
    opened(window, cx).views.insert(page.clone(), view.clone());
    Some(view)
}

/// The view of the page open in `window`.
pub(crate) fn shown_in(window: WindowId, cx: &App) -> Option<EntityId> {
    let open = cx.try_global::<Pages>()?.windows.get(&window)?;
    Some(open.views.get(&open.now)?.entity_id())
}

/// The built view of the page open in `window`, without creating one.
pub(crate) fn shown_view(window: &Window, cx: &App) -> Option<AnyView> {
    let id = window.window_handle().window_id();
    let open = cx.try_global::<Pages>()?.windows.get(&id)?;
    open.views.get(&open.now).cloned()
}

/// The view of the open page; none for the mission, which the window draws.
pub fn view(window: &mut Window, cx: &mut App) -> Option<AnyView> {
    let page = current(window, cx);
    view_for(&page, window, cx)
}

/// Forgets the built views, as they show what another workspace had, and the pages of repositories
/// that are not among `repos`. The page in front keeps the keyboard.
pub fn reset(repos: Vec<RepoInfo>, window: &mut Window, cx: &mut App) {
    close_over(window, cx);
    let page = current(window, cx);
    let view = opened(window, cx).views.get(&page).cloned();
    let focus = view.and_then(|view| focus_of(&page.id, &view, cx));
    let had_keys = focus.is_some_and(|focus| focus.contains_focused(window, cx));
    let current_mission = Workspace::try_get(cx).map(|w| w.session_id().to_owned());
    let open = opened(window, cx);
    open.views.clear();
    let is_here = |page: &Page| {
        page.id != MISSION && (page.repo()).is_none_or(|repo| repos.iter().any(|r| r.path == repo))
    };
    open.back.retain(is_here);
    open.forward.retain(is_here);
    if open.now.id == MISSION {
        if let Some(id) = current_mission {
            open.now = Page::of(MISSION, id);
        }
    } else if !is_here(&open.now) {
        let of_requests = open.now.id == MERGE_REQUEST;
        open.now = Page::new(if of_requests {
            MERGE_REQUESTS
        } else {
            REPOSITORIES
        });
    }
    let page = open.now.clone();
    if had_keys
        && let Some(view) = view_for(&page, window, cx)
        && let Some(focus) = focus_of(&page.id, &view, cx)
    {
        window.focus(&focus, cx);
    }
}

/// Tells every cached page view whether any window currently shows it.
pub(crate) fn sync_seen(cx: &mut App) {
    let Some(pages) = cx.try_global::<Pages>() else {
        return;
    };
    let Some(OverHost { in_sight, .. }) = pages.over else {
        return;
    };
    let open = pages.windows.values();
    let all: Vec<AnyView> = open.flat_map(|open| open.views.values().cloned()).collect();
    for view in all {
        let seen = in_sight(view.entity_id(), cx);
        crate::seen::tell(&view, seen, cx);
    }
}

pub(crate) fn window_closed(window: WindowId, cx: &mut App) {
    cx.default_global::<Pages>().windows.remove(&window);
    sync_seen(cx);
}

/// Lets go of what a page has built and loaded.
pub fn forget(id: &str, window: &mut Window, cx: &mut App) {
    opened(window, cx).views.retain(|page, _| page.id != id);
}

fn opened<'a>(window: &Window, cx: &'a mut App) -> &'a mut Open {
    cx.default_global::<Pages>()
        .windows
        .entry(window.window_handle().window_id())
        .or_default()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, Context, IntoElement, Render, TestAppContext, VisualTestContext};

    use super::*;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui_kit::Empty
        }
    }

    fn page(id: &'static str, title: &'static str, place: Place) -> PageSpec {
        PageSpec {
            id: id.into(),
            title: title.into(),
            icon: Icon::Home,
            place,
            badge: None,
            view: |_, _, cx| cx.new(|_| Blank).into(),
            whole: false,
            floats: false,
        }
    }

    fn window(cx: &mut TestAppContext) -> &mut VisualTestContext {
        let window = cx.add_window(|_, _| Blank);
        VisualTestContext::from_window(window.into(), cx).into_mut()
    }

    #[gpui_kit::test]
    fn the_menu_lists_pages_by_their_place_and_a_later_one_replaces(cx: &mut TestAppContext) {
        cx.update(|cx| {
            register(cx, page("history", "History", Place::Menu(30)));
            register(cx, page("today", "Overview", Place::Menu(10)));
            register(cx, page("pipelines", "Pipelines", Place::More(10)));
            register(cx, page("today", "Home", Place::Menu(10)));
            register(cx, page("settings", "Settings", Place::Hidden));
            let titles = |cx: &App| listed(cx).into_iter().map(|p| p.title).collect::<Vec<_>>();
            assert_eq!(titles(cx), ["Home", "History", "Pipelines"]);
            retain(cx, |p| p.id != "pipelines");
            assert_eq!(titles(cx), ["Home", "History"]);
        });
    }

    #[gpui_kit::test]
    fn back_and_forward_walk_the_opened_pages(cx: &mut TestAppContext) {
        window(cx).update(|w, cx| {
            open(HISTORY, w, cx);
            open_page(Page::of(REPOSITORY, "/r"), w, cx);
            assert!(step(false, w, cx));
            assert_eq!(current(w, cx), Page::new(HISTORY));
            assert!(step(true, w, cx));
            assert_eq!(current(w, cx), Page::of(REPOSITORY, "/r"));
            assert!(!step(true, w, cx));
            step(false, w, cx);
            open(TODAY, w, cx);
            assert!(!step(true, w, cx), "a new page drops what was ahead");
        });
    }

    #[gpui_kit::test]
    fn a_page_keeps_its_view_until_reset(cx: &mut TestAppContext) {
        cx.update(|cx| register(cx, page("today", "Home", Place::Menu(1))));
        window(cx).update(|w, cx| {
            let first = view(w, cx).unwrap().entity_id();
            assert_eq!(view(w, cx).unwrap().entity_id(), first);
            reset(vec![], w, cx);
            assert_ne!(view(w, cx).unwrap().entity_id(), first);
        });
    }

    #[gpui_kit::test]
    fn a_workspace_without_the_repository_of_a_page_shows_the_list(cx: &mut TestAppContext) {
        window(cx).update(|w, cx| {
            for (id, of, list) in [
                (REPOSITORY, "/r", REPOSITORIES),
                (MERGE_REQUEST, "7 /r", MERGE_REQUESTS),
            ] {
                open_page(Page::of(id, of), w, cx);
                reset(vec![], w, cx);
                assert_eq!(current(w, cx), Page::new(list));
            }
            while step(false, w, cx) {
                assert_eq!(current(w, cx).repo(), None);
            }
        });
    }

    #[gpui_kit::test]
    fn opening_removed_events_page_opens_today(cx: &mut TestAppContext) {
        window(cx).update(|w, cx| {
            open(HISTORY, w, cx);
            assert_eq!(current(w, cx), Page::new(HISTORY));
            open("events", w, cx);
            assert_eq!(current(w, cx), Page::new(TODAY));
        });
    }

    #[gpui_kit::test]
    fn over_floats_on_mission_toggles_off_and_shares_view_with_page(cx: &mut TestAppContext) {
        #[derive(Default)]
        struct Slot(Option<(Page, AnyView)>);
        impl Global for Slot {}

        let mut floating_spec = page(PIPELINES, "Pipelines", Place::More(10));
        floating_spec.floats = true;
        cx.update(|cx| {
            register(cx, floating_spec);
            register(cx, page(HISTORY, "History", Place::Menu(10)));
            set_over_host(
                cx,
                OverHost {
                    show: |page, _, view, _, _, cx| cx.set_global(Slot(Some((page, view)))),
                    push: |_, _, _, _, _, _| {},
                    pop: |_, _| false,
                    close: |_, cx| cx.set_global(Slot(None)),
                    up: |_, cx| cx.try_global::<Slot>().is_some_and(|s| s.0.is_some()),
                    shown: |_, cx| cx.try_global::<Slot>()?.0.as_ref().map(|(p, _)| p.clone()),
                    in_sight: |_, _| true,
                },
            );
        });
        window(cx).update(|w, cx| {
            // Without a mission, opens as a page.
            over(Page::new(PIPELINES), w, cx);
            assert_eq!(current(w, cx), Page::new(PIPELINES));
            assert!(!is_floating(w, cx));
            let page_view_id = view(w, cx).unwrap().entity_id();

            // On a mission, floats and reuses the exact same view.
            open(MISSION, w, cx);
            over(Page::new(PIPELINES), w, cx);
            assert_eq!(current(w, cx), Page::new(MISSION));
            assert_eq!(floating(w, cx), Some(Page::new(PIPELINES)));
            let float_view_id = cx.global::<Slot>().0.as_ref().unwrap().1.entity_id();
            assert_eq!(float_view_id, page_view_id);

            // Calling over again closes the float.
            over(Page::new(PIPELINES), w, cx);
            assert!(!is_floating(w, cx));

            // Opening a non-floating page opens as a page and closes any float.
            over(Page::new(PIPELINES), w, cx);
            assert!(is_floating(w, cx));
            over(Page::new(HISTORY), w, cx);
            assert!(!is_floating(w, cx));
            assert_eq!(current(w, cx), Page::new(HISTORY));
        });
    }
}
