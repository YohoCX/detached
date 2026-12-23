//! The pages of the window. A feature registers its own; the menu opens them.

use std::collections::HashMap;

use gpui_kit::{AnyView, App, Focusable, Global, SharedString, Window, WindowId};
use kernel::ui_state;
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
pub const PIPELINES: &str = "pipelines";
pub const DOCS: &str = "docs";
pub const PROCESSES: &str = "processes";
/// Of a machine; `Page::of` is its id, empty for this one.
pub const PORTS: &str = "ports";
pub const SETTINGS: &str = "settings";
/// The chat of the current mission with its panel; the window draws it itself.
pub const MISSION: &str = "mission";

/// Where the menu shows a page; a lower number stands higher.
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
}

/// New work as another place words it: a branch for an issue, a repository, a first message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub text: String,
    /// Paths; none leaves what is picked.
    pub repos: Vec<String>,
    pub branch: Option<String>,
}

#[derive(Default)]
pub struct NewWork(Option<Work>);

impl Global for NewWork {}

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
}

struct Open {
    now: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
    views: HashMap<Page, AnyView>,
}

impl Default for Open {
    fn default() -> Self {
        Self {
            now: Page::new(TODAY),
            back: vec![],
            forward: vec![],
            views: HashMap::new(),
        }
    }
}

/// The one repository picked on a page's view; none for all of them.
pub type PickedRepo = fn(&AnyView, &App) -> Option<String>;

#[derive(Default)]
struct Pages {
    specs: Vec<PageSpec>,
    picks: HashMap<&'static str, PickedRepo>,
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

/// Says that a repository is picked on the page `id`, and which.
pub fn picks_repo(cx: &mut App, id: &'static str, repo: PickedRepo) {
    cx.default_global::<Pages>().picks.insert(id, repo);
}

/// What the page open in `window` is on: one repository, or none for all; nothing when none is
/// picked there.
pub fn picked_repo(window: WindowId, cx: &App) -> Option<Option<String>> {
    let pages = cx.try_global::<Pages>()?;
    let open = pages.windows.get(&window)?;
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

const KEPT: &str = "menu.kept";

/// Whether the person keeps the page, or the plugin's tab, out of More.
pub fn is_kept(id: &str, cx: &App) -> bool {
    ui_state::has(KEPT, id, cx)
}

pub fn keep(id: &str, on: bool, cx: &mut App) {
    ui_state::keep(KEPT, id, on, cx);
    cx.refresh_windows();
}

/// The pages the menu shows itself, then those the person keeps there.
pub fn menu(cx: &App) -> Vec<PageSpec> {
    listed(cx, |page| match page.place {
        Place::Menu(_) => true,
        Place::More(_) => is_kept(&page.id, cx),
        _ => false,
    })
}

/// The pages behind the menu's More.
pub fn more(cx: &App) -> Vec<PageSpec> {
    listed(cx, |page| {
        matches!(page.place, Place::More(_)) && !is_kept(&page.id, cx)
    })
}

fn listed(cx: &App, wanted: impl Fn(&PageSpec) -> bool) -> Vec<PageSpec> {
    let mut pages: Vec<_> = cx
        .try_global::<Pages>()
        .into_iter()
        .flat_map(|pages| &pages.specs)
        .filter(|page| wanted(page))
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
}

/// Opens the page `id` with the keyboard in it.
pub fn open_focused<V: Focusable>(id: &'static str, window: &mut Window, cx: &mut App) {
    open(id, window, cx);
    if let Some(Ok(list)) = view(window, cx).map(|v| v.downcast::<V>()) {
        window.focus(&list.focus_handle(cx), cx);
    }
}

fn resolve(page: Page, cx: &App) -> Page {
    if page.id == "events" {
        return Page::new(TODAY);
    }
    if page.id != MISSION
        && cx
            .try_global::<Pages>()
            .is_some_and(|pages| !pages.specs.is_empty())
        && spec(&page.id, cx).is_none()
    {
        return Page::new(TODAY);
    }
    page
}

pub fn open_page(page: Page, window: &mut Window, cx: &mut App) {
    let page = resolve(page, cx);
    let open = opened(window, cx);
    if open.now == page {
        return;
    }
    let was = std::mem::replace(&mut open.now, page);
    open.back.push(was);
    if open.back.len() > HISTORY_MOST {
        open.back.remove(0);
    }
    open.forward.clear();
    window.refresh();
}

/// Opens Today with `work` in its field.
pub fn new_work(work: Work, window: &mut Window, cx: &mut App) {
    cx.set_global(NewWork(Some(work)));
    open(TODAY, window, cx);
    window.refresh();
}

/// The work Today was opened for, once.
pub fn take_work(cx: &mut App) -> Option<Work> {
    // To take tells the observers, and one of them is who asks.
    cx.try_global::<NewWork>()?.0.as_ref()?;
    cx.global_mut::<NewWork>().0.take()
}

pub fn can_step(forward: bool, window: &Window, cx: &App) -> bool {
    cx.try_global::<Pages>()
        .and_then(|pages| pages.windows.get(&window.window_handle().window_id()))
        .is_some_and(|open| !if forward { &open.forward } else { &open.back }.is_empty())
}

/// Goes one page back or forward; false when there is none.
pub fn step(forward: bool, window: &mut Window, cx: &mut App) -> bool {
    let open = opened(window, cx);
    let (from, to) = match forward {
        true => (&mut open.forward, &mut open.back),
        false => (&mut open.back, &mut open.forward),
    };
    let Some(page) = from.pop() else {
        return false;
    };
    to.push(std::mem::replace(&mut open.now, page));
    window.refresh();
    true
}

/// The view of the open page; none for the mission, which the window draws.
pub fn view(window: &mut Window, cx: &mut App) -> Option<AnyView> {
    let page = current(window, cx);
    if let Some(view) = opened(window, cx).views.get(&page) {
        return Some(view.clone());
    }
    let view = (spec(&page.id, cx)?.view)(&page, window, cx);
    opened(window, cx).views.insert(page, view.clone());
    Some(view)
}

/// Forgets the built views, as they show what another workspace had.
pub fn reset(window: &mut Window, cx: &mut App) {
    opened(window, cx).views.clear();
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
            icon: Icon::Today,
            place,
            badge: None,
            view: |_, _, cx| cx.new(|_| Blank).into(),
            whole: false,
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
            register(cx, page("today", "Today", Place::Menu(10)));
            let titles: Vec<_> = menu(cx).into_iter().map(|p| p.title).collect();
            assert_eq!(titles, ["Today", "History"]);
            assert_eq!(more(cx).len(), 1);
            retain(cx, |p| p.id != "pipelines");
            assert!(more(cx).is_empty());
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
            assert!(!can_step(true, w, cx));
            step(false, w, cx);
            open(TODAY, w, cx);
            assert!(!step(true, w, cx), "a new page drops what was ahead");
        });
    }

    #[gpui_kit::test]
    fn a_page_keeps_its_view_until_reset(cx: &mut TestAppContext) {
        cx.update(|cx| register(cx, page("today", "Today", Place::Menu(1))));
        window(cx).update(|w, cx| {
            let first = view(w, cx).unwrap().entity_id();
            assert_eq!(view(w, cx).unwrap().entity_id(), first);
            reset(w, cx);
            assert_ne!(view(w, cx).unwrap().entity_id(), first);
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
}
