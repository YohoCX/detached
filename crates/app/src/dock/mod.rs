//! The live session's tabs and panes on the kit's dock.

mod chats;
mod closing;
mod doc;
mod drafts;
mod file_tabs;
mod held;
mod hooks;
mod panes;
mod place;
mod saved;
mod skin;
mod tabs;
mod terminals;
mod tools;

use chats::all_tabs;
pub(crate) use chats::{
    add as add_chat, beside_first, chat, chat_comes, chat_focused, click as click_chat,
    focus as focus_chat, has_chat, show_first,
};
pub(crate) use closing::{
    close_chat, close_chat_later, close_chat_there, close_docs_where, remove_doc, running,
};
pub use closing::{close_doc, close_docs, confirm_restart, confirm_window_close, quit};
pub use doc::{DocKind, DocTab, ViewPosition, doc_kind, register_doc};
use drafts::save_drafts;
use file_tabs::replace_file;
pub(crate) use file_tabs::{close_other_files, file, files, move_file, select_file};
use held::Held;
pub(crate) use hooks::*;
pub(crate) use panes::open_companion;
pub(crate) use place::{
    Fill, bring_panel, chat_in_sight, columns, find_in_chat, focus_seen, hide_panel, panel_alone,
    place, set_panel_width, set_place, show_panel, to_chat, toggle_fill,
};
use place::{Place, widen};
pub use saved::save_current;
use saved::{SavedLayout, persist, persist_key, saved_focus};
pub(crate) use saved::{Unseen, session_chats, unseen};
pub(crate) use skin::{commit_rename, rename_input, render_rename_input, start_rename};
pub use tabs::tabs_of;
pub(crate) use tabs::{
    RecentTab, archived_tabs, close_terminal, open_archived, recent_tabs, switchable_tabs, tabs_in,
    unmount_where,
};
pub(crate) use terminals::{
    active as terminal_active, add as add_terminal, click as click_terminal,
    close_others as close_other_terminals, count as terminal_count, focus as focus_terminal,
    focused as terminal_focused, has_any as has_terminals, hide as hide_terminal,
    is_expanded as terminal_expanded, is_open as terminal_open, is_split as terminal_split,
    move_to as move_terminal, opened as terminal_opened, pair_next as pair_next_terminal,
    running_hidden as terminal_running_hidden, seen as terminals_seen, show as show_terminal,
    show_at as select_terminal, shrink as shrink_terminal,
    split_existing as split_existing_terminal, tabs as terminal_tabs, terminal_below_in,
    toggle_expanded as toggle_terminal_expanded, unsplit as unsplit_terminal,
};

use tools::{Missing, Tab, ToolDocs, ToolStub, missing};

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
};

use gpui_kit::base::dock::{
    DockArea, DockEvent, DockPlacement, NodeId, PaneNode, PaneRef, Panel, PanelId, PanelState,
    PanelView, register_panel,
};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EntityId, Global, IntoElement, Pixels, Render,
    SharedString, Window,
};

use crate::actions::{self, Registration};
use crate::{pages, panel};
use detached_core::sessions::MAIN;
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::own::{each, every, own, owned, take_own};
use kernel::ui_state;
use kernel::workspace::Workspace;

const VERSION: usize = 2;

/// Pane and tab actions, and categories for the archive.
pub fn register(cx: &mut App) -> Vec<Registration> {
    register_doc(cx, "tool", ToolDocs);
    let doc = |doc, w: &mut Window, cx: &mut App| open_doc(doc, true, w, cx);
    let opener = panel::Opener {
        tool: open,
        doc,
        replace_file,
        return_to_chat: place::return_to_chat,
    };
    panel::set_opener(cx, opener);
    let mut all = tabs::register(cx);
    all.extend(panes::register(cx).into_iter().chain([skin::register(cx)]));
    cx.on_app_quit(|cx| {
        each::<Layouts>(cx, save_current);
        save_drafts(cx);
        std::future::ready(())
    })
    .detach();
    all.push(actions::register(cx, "app.quit", |_, cx| quit(cx)));
    all
}

/// Closes workspace `id`'s tabs.
pub fn forget_workspace(id: &str, window: &mut Window, cx: &mut App) {
    tabs::forget(id, window, cx);
}

pub(crate) fn forget_workspace_in(id: &ScopeId, window: &mut Window, cx: &mut App) {
    if id.is_local() {
        forget_workspace(&id.workspace, window, cx);
    } else {
        for tab in tabs_in(id, cx) {
            remove_doc(tab, window, cx);
        }
    }
}

/// What a window has of the missions it showed; another window that opens one takes it over.
#[derive(Default)]
struct Layouts {
    current: String,
    visible: bool,
    /// Whether its mission is on screen, and whether the chat of it is.
    sight: (bool, bool),
    areas: HashMap<String, (ScopeId, Entity<DockArea>)>,
    chats: HashMap<String, Held>,
    files: HashMap<String, Held>,
    terminals: HashMap<String, terminals::Strip>,
    places: HashMap<String, Place>,
    /// The width the page had when it was last drawn.
    room: Cell<Pixels>,
    visits: u64,
}

/// The chats of missions that no window has shown.
#[derive(Default)]
struct SavedChats(RefCell<HashMap<String, Vec<(String, u32)>>>);

impl Global for SavedChats {}

fn layout_key(cx: &App) -> String {
    let w = Workspace::get(cx);
    w.scope()
        .id()
        .ui_key("session", &[w.session_id(), "layout"])
}

fn session_key(workspace: &str, session: &str) -> String {
    format!("session.{workspace}.{session}.layout")
}

fn areas(cx: &App) -> Vec<Entity<DockArea>> {
    let areas = owned::<Layouts>(cx).into_iter();
    areas
        .flat_map(|l| l.areas.values().map(|(_, area)| area.clone()))
        .collect()
}

pub(crate) fn open_views(cx: &App) -> Vec<(Option<String>, AnyView)> {
    all_tabs(cx)
        .into_iter()
        .filter_map(|tab| {
            let tab = tab.read(cx);
            if tab.archived() {
                return None;
            }
            Some((tab.session.clone(), tab.view.clone()?))
        })
        .collect()
}

pub fn current_area(cx: &App) -> Option<Entity<DockArea>> {
    let areas = &owned::<Layouts>(cx)?.areas;
    areas.get(&layout_key(cx)).map(|(_, area)| area.clone())
}

pub(super) fn new_window(window: &mut Window, cx: &mut App) {
    take_own::<Layouts>(cx);
    restore(window, cx);
    set_visible(window.is_visible(), cx);
    window.on_window_should_close(cx, confirm_window_close);
    kit::frame::set_cross(closing::close_window, cx);
}

/// The window at hand is gone.
pub(crate) fn window_closed(cx: &mut App) {
    set_visible(false, cx);
    let_go(None, cx);
}

/// The window at hand forgets `scope`, which another one opens; all it has without one.
fn let_go(scope: Option<&ScopeId>, cx: &mut App) {
    let areas = owned::<Layouts>(cx).into_iter().flat_map(|l| &l.areas);
    let keys: Vec<_> = areas
        .filter(|(_, (of, _))| scope.is_none_or(|scope| of == scope))
        .map(|(key, _)| key.clone())
        .collect();
    if !keys.is_empty() {
        save_drafts(cx);
    }
    for key in keys {
        persist_key(&key, cx);
        terminals::let_go(&key, cx);
        let l = own::<Layouts>(cx);
        l.areas.remove(&key);
        l.chats.remove(&key);
        l.files.remove(&key);
        l.places.remove(&key);
    }
}

pub fn area(window: &mut Window, cx: &mut App) -> Entity<DockArea> {
    if let Some(area) = current_area(cx) {
        return area;
    }
    if owned::<Layouts>(cx).is_none() {
        register_panel(cx, doc::NAME, |b, _, cx| {
            doc::load(b.state(), cx).unwrap_or_else(|| missing(b.state(), cx))
        });
        own::<Layouts>(cx);
    }
    let key = layout_key(cx);
    build_area(key, window, cx)
}

fn build_area(key: String, window: &mut Window, cx: &mut App) -> Entity<DockArea> {
    let w = Workspace::get(cx);
    let (scope, session) = (w.scope().id().clone(), w.session_id().to_owned());
    let here = kernel::workspace::window(cx);
    each::<Layouts>(cx, |cx| {
        if kernel::workspace::window(cx) != here {
            let_go(Some(&scope), cx);
        }
    });
    let saved = ui_state::get::<SavedLayout>(&key, cx)
        .filter(|layout| layout.dock.version == Some(VERSION));
    let (saved, chats, files, term_strip, place) =
        saved.map_or_else(Default::default, |mut layout| {
            layout.gather(&scope.workspace, &session);
            (
                Some(layout.dock),
                layout.chats,
                layout.files,
                layout.terminals,
                layout.place,
            )
        });
    let place = match saved.is_none() && session != MAIN {
        true => Place::of_new_mission(),
        false => place,
    };
    let (chats, files, term_strip) = (
        Held::load(chats, cx),
        Held::load(files, cx),
        terminals::Strip::load(&key, term_strip, cx),
    );
    let layouts = own::<Layouts>(cx);
    layouts.chats.insert(key.clone(), chats);
    layouts.files.insert(key.clone(), files);
    layouts.terminals.insert(key.clone(), term_strip);
    layouts.places.insert(key.clone(), place);
    let area = cx.new(|cx| {
        let mut area =
            DockArea::new("dock", Some(VERSION), window, cx).with_renderer(skin::Skin::new(cx));
        if let Some(mut dock) = saved {
            dock.left_dock = None;
            dock.right_dock = None;
            dock.bottom_dock = None;
            let _ = area.load(dock, window, cx);
            panes::stack(&mut area, window, cx);
        }
        if lacks_pinned(&area, cx) {
            panes::add_pinned(&mut area, pinned(cx), window, cx);
        }
        area
    });
    cx.default_global::<SavedChats>().0.get_mut().remove(&key);
    let areas = &mut own::<Layouts>(cx).areas;
    areas.insert(key.clone(), (scope.clone(), area.clone()));
    saved::show_drafts(scope, session, window, cx);
    let save = move |area: &Entity<DockArea>, cx: &mut App| {
        persist(&key, area, cx);
        panes::changed(area, cx);
    };
    save(&area, cx);
    cx.subscribe(&area, move |area, e: &DockEvent, cx| {
        if matches!(e, DockEvent::LayoutChanged) {
            save(&area, cx);
        }
    })
    .detach();
    window.defer(cx, hooks::catch_up_terminals);
    area
}

/// The tools that stand in every mission's panel and cannot be closed.
fn pinned(cx: &App) -> Vec<Doc> {
    if Workspace::get(cx).session_tab_only() {
        return vec![Doc::SessionOverview];
    }
    let tools = panel::standing(cx).into_iter().map(|tool| Doc::Tool {
        name: tool.name.into(),
        tab: tool.id.into(),
    });
    std::iter::once(Doc::SessionOverview).chain(tools).collect()
}

fn lacks_pinned(area: &DockArea, cx: &App) -> bool {
    let tabs = docs(area);
    let held = |doc: &Doc| tabs.iter().any(|(_, t)| t.read(cx).doc == *doc);
    pinned(cx).iter().any(|doc| !held(doc))
}

pub(crate) fn ensure_pinned(window: &mut Window, cx: &mut App) {
    if let Some(area) = current_area(cx)
        && lacks_pinned(area.read(cx), cx)
    {
        let tools = pinned(cx);
        area.update(cx, |a, cx| panes::add_pinned(a, tools, window, cx));
    }
}

fn with(cx: &mut App, f: impl FnOnce(&mut DockArea, &mut Context<DockArea>)) {
    if let Some(area) = current_area(cx) {
        area.update(cx, f);
    }
}

/// Opens the app in the focused pane.
pub fn open(name: &str, window: &mut Window, cx: &mut App) {
    hooks::enter_session(window, cx);
    if let Some(open) = hooks::opener(name, cx) {
        open(window, cx);
    } else if let Some(doc) = tool_doc(name, cx) {
        open_doc(doc, true, window, cx);
    }
}

/// Opens a dock app and returns its mounted view entity.
pub fn open_view<V: 'static>(name: &str, window: &mut Window, cx: &mut App) -> Option<Entity<V>> {
    let doc = tool_doc(name, cx)?;
    let app_tab = open_doc_view(doc, window, cx)?.downcast::<Tab>().ok()?;
    app_tab
        .update(cx, |tab, cx| tab.mount(window, cx))
        .downcast::<V>()
        .ok()
}

pub fn is_shown(name: &str, cx: &App) -> bool {
    tool_doc(name, cx).is_some_and(|doc| Workspace::get(cx).shown() == Some(&doc))
}

fn tool_doc(name: &str, cx: &App) -> Option<Doc> {
    panel::tools(cx)
        .into_iter()
        .find(|a| a.name == name)
        .map(|tool| Doc::Tool {
            name: tool.name.into(),
            tab: tool.id.into(),
        })
}

pub(crate) fn can_focus_doc_view(view: EntityId, cx: &App) -> bool {
    if hooks::focus_blocked(cx) {
        return false;
    }
    let (Some(area), Some(doc)) = (current_area(cx), Workspace::get(cx).shown()) else {
        return false;
    };
    let held = [chat(cx), file(cx)]
        .into_iter()
        .flatten()
        .chain(terminals::visible_tabs(cx))
        .any(|tab| {
            let tab = tab.read(cx);
            tab.view.as_ref().is_some_and(|v| v.entity_id() == view) && &tab.doc == doc
        });
    let area = area.read(cx);
    held || docs(area).into_iter().any(|(id, tab)| {
        let tab = tab.read(cx);
        tab.view.as_ref().is_some_and(|v| v.entity_id() == view)
            && &tab.doc == doc
            && active(area).contains(&id)
    })
}

pub fn reveal(area: &mut DockArea, id: PanelId, window: &mut Window, cx: &mut Context<DockArea>) {
    if let Some(node) = area
        .layout(DockPlacement::Center)
        .and_then(|t| t.find_panel_node(id))
    {
        panes::focus(area, node, id, window, cx);
    }
}

pub fn show_doc(
    area: &mut DockArea,
    doc: Doc,
    keep: bool,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(kind) = doc_kind(doc.kind(), cx) {
        panes::show_doc(area, doc, kind, panes::Open::live(keep), None, window, cx);
    }
}

/// A document dragged out of an app's own list; dropped on the dock, it gets a tab.
#[derive(Clone)]
pub struct DragDoc {
    pub doc: Doc,
    pub title: SharedString,
}

impl Render for DragDoc {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        skin::dragged(self.title.clone(), cx)
    }
}

/// Opens a dropped document in the target pane.
pub fn drop_doc(doc: Doc, node: Option<NodeId>, window: &mut Window, cx: &mut App) {
    let Some(kind) = doc_kind(doc.kind(), cx) else {
        return;
    };
    if file_tabs::is_file(&doc) || matches!(doc, Doc::Terminal { .. }) {
        return open_doc(doc, true, window, cx);
    }
    if let Some(node) = node
        && !current_area(cx).is_some_and(|a| {
            a.read(cx)
                .layout(DockPlacement::Center)
                .is_some_and(|t| t.find_node(node).is_some())
        })
    {
        return;
    }
    hooks::enter_session(window, cx);
    kind.adopt(&doc, cx);
    if matches!(doc, Doc::Chat { .. }) {
        chats::show(doc, window, cx);
        return;
    }
    with(cx, |a, cx| {
        panes::show_doc(a, doc, kind, panes::Open::Keep, node, window, cx);
    });
}

pub(crate) fn show(doc: Doc, window: &mut Window, cx: &mut App) {
    open_doc(doc, false, window, cx);
}

/// Whether `doc` is the first chat of a mission, come while a list already stands over it.
fn comes_under(doc: &Doc, window: &Window, cx: &App) -> bool {
    matches!(doc, Doc::Chat { .. })
        && crate::pages::is_floating(window, cx)
        && Workspace::get(cx).session_id() != MAIN
        && chat(cx).is_none()
}

pub(crate) fn open_doc(doc: Doc, keep: bool, window: &mut Window, cx: &mut App) {
    if comes_under(&doc, window, cx) {
        chats::add(doc, cx);
        sync_chat_visibility(cx);
        window.refresh();
        return;
    }
    crate::pages::close_over(window, cx);
    if file_tabs::is_file(&doc) {
        file_tabs::open(doc, keep, window, cx);
        return;
    }
    hooks::enter_session(window, cx);
    let area = area(window, cx);
    if matches!(doc, Doc::Chat { .. }) {
        chats::show(doc, window, cx);
    } else if matches!(doc, Doc::Terminal { .. }) {
        terminals::open(doc, window, cx);
    } else {
        place::uncover(window, cx);
        area.update(cx, |area, cx| show_doc(area, doc, keep, window, cx));
    }
}

pub(crate) fn open_doc_view(doc: Doc, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    let kind = doc_kind(doc.kind(), cx)?;
    if file_tabs::is_file(&doc) {
        let tab = file_tabs::open(doc, true, window, cx)?;
        return Some(tab.update(cx, |t, cx| t.mount(window, cx)));
    }
    hooks::enter_session(window, cx);
    let area = area(window, cx);
    let tab = if matches!(doc, Doc::Chat { .. }) {
        chats::show(doc, window, cx)?
    } else if matches!(doc, Doc::Terminal { .. }) {
        terminals::open(doc, window, cx)?
    } else {
        place::uncover(window, cx);
        area.update(cx, |a, cx| {
            panes::show_doc(a, doc, kind, panes::Open::Keep, None, window, cx)
        })?
    };
    Some(tab.update(cx, |t, cx| t.mount(window, cx)))
}

/// Every document tab in the center.
pub fn docs(area: &DockArea) -> Vec<(PanelId, Entity<DocTab>)> {
    let Some(tree) = area.layout(DockPlacement::Center) else {
        return vec![];
    };
    tree.panels()
        .filter_map(|id| Some((id, area.panel(id)?.view().downcast::<DocTab>().ok()?)))
        .collect()
}

fn active(area: &DockArea) -> Vec<PanelId> {
    let mut active = vec![];
    if let Some(tree) = area.layout(DockPlacement::Center) {
        tree.root().walk(&mut |n: &PaneNode| {
            if let PaneRef::Tabs { panels, active_ix } = n.kind() {
                active.extend(panels.get(active_ix).copied());
            }
        });
    }
    active
}

pub(crate) fn set_visible(visible: bool, cx: &mut App) {
    own::<Layouts>(cx).visible = visible;
    let any = every::<Layouts>(cx).any(|(_, l)| l.visible);
    kernel::invalidate::set_visible(cx, any);
    sync_chat_visibility(cx);
}

/// Whether the mission of the window at hand is on screen, and whether its chat is.
pub(crate) fn set_in_sight(sight: (bool, bool), cx: &mut App) {
    let layouts = own::<Layouts>(cx);
    if std::mem::replace(&mut layouts.sight, sight) != sight {
        sync_chat_visibility(cx);
    }
}

pub(crate) fn sync_chat_visibility(cx: &mut App) {
    let mut shown = vec![];
    each::<Layouts>(cx, |cx| shown.extend(sync_visible(cx)));
    hooks::chat_visibility(&shown, cx);
}

/// Tells the tabs of the window at hand whether they are on screen; gives its chat that is.
fn sync_visible(cx: &mut App) -> Option<SeenChat> {
    let mut shown = None;
    let mut visible_tabs = HashSet::new();
    let layouts = owned::<Layouts>(cx)?;
    let on_screen = layouts.visible && layouts.sight.0;
    let chat_seen = layouts.sight.1;
    let all = layouts.tabs(cx);
    if let Some(area) = current_area(cx).filter(|_| on_screen) {
        if let Some(tab) = chat(cx).filter(|_| chat_seen) {
            visible_tabs.insert(tab.entity_id());
            if let Doc::Chat { repo, n } = &tab.read(cx).doc {
                let w = Workspace::get(cx);
                shown = Some((
                    w.scope().id().clone(),
                    w.session_id().to_owned(),
                    repo.clone(),
                    *n,
                ));
            }
        }
        for tab in terminals::visible_tabs(cx) {
            visible_tabs.insert(tab.entity_id());
        }
        let area = area.read(cx);
        for (_, tabs, selected) in panes::groups(area) {
            if let Some(tab) = tabs
                .get(selected)
                .and_then(|id| area.panel(*id))
                .and_then(|p| p.view().downcast::<DocTab>().ok())
                && !tab.read(cx).archived()
            {
                visible_tabs.insert(tab.entity_id());
            }
        }
    }
    let mounted: Vec<_> = all
        .into_iter()
        .filter_map(|tab| {
            let t = tab.read(cx);
            let view = t.view.clone()?;
            let visible = !t.archived() && visible_tabs.contains(&tab.entity_id());
            Some((t.kind(), view, visible))
        })
        .collect();
    for (kind, view, visible) in mounted {
        kind.set_visible(&view, visible, cx);
    }
    shown
}

fn visit(tab: &mut DocTab, cx: &mut Context<DocTab>) {
    let l = own::<Layouts>(cx);
    l.visits += 1;
    tab.visited = l.visits;
}

pub(crate) fn select_tab(id: PanelId, w: &mut Window, cx: &mut App) {
    if let Some(tab) = files(cx).0.into_iter().find(|t| t.panel_id(cx) == id) {
        let doc = tab.read(cx).doc.clone();
        open_doc(doc, false, w, cx);
        return file_tabs::select_file(&tab, w, cx);
    }
    hooks::enter_session(w, cx);
    if terminals::select_panel_id(id, w, cx) {
        return;
    }
    if current_area(cx).is_some_and(|a| a.read(cx).panel(id).is_some()) {
        place::uncover(w, cx);
        return with(cx, |a, cx| reveal(a, id, w, cx));
    }
    let tab = all_tabs(cx).into_iter().find(|t| t.panel_id(cx) == id);
    if let Some(doc) = tab.map(|t| t.read(cx).doc.clone()) {
        open_doc(doc, true, w, cx);
    }
}

pub(crate) fn restore(w: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some((old, area)) = owned::<Layouts>(cx)
        .filter(|z| z.current != key)
        .and_then(|z| Some((z.current.clone(), z.areas.get(&z.current)?.1.clone())))
    {
        persist(&old, &area, cx);
    }
    let area = area(w, cx);
    own::<Layouts>(cx).current = key;
    let work = Workspace::get(cx);
    if work.scope().id().is_local() {
        ui_state::assign_archived_tabs(work.id().map(String::from), cx);
    }
    panes::changed(&area, cx);
}

/// The tab the keys are for: the terminal strip's, the chat's, or the panel's focused half.
fn focused_tab(cx: &App) -> Option<Entity<DocTab>> {
    if terminals::focused(cx) {
        return terminals::active(cx);
    }
    if chat_focused(cx) {
        return chat(cx);
    }
    let shown = Workspace::get(cx).shown();
    if let Some(file) = file(cx).filter(|f| shown == Some(&f.read(cx).doc)) {
        return Some(file);
    }
    let tab = panes::focused_tab(current_area(cx)?.read(cx), cx)?;
    Some(inner(&tab, cx))
}

/// The open file when `tab` is the tool that has the files, else the tab itself.
fn inner(tab: &Entity<DocTab>, cx: &App) -> Entity<DocTab> {
    let files = file(cx).filter(|_| file_tabs::is_tool(&tab.read(cx).doc));
    files.unwrap_or_else(|| tab.clone())
}

fn focused_doc_tab(cx: &App) -> Option<Entity<DocTab>> {
    let w = Workspace::get(cx);
    focused_tab(cx).filter(|tab| w.shown().is_none_or(|doc| *doc == tab.read(cx).doc))
}

/// What the page in front is on, when a repository is picked there: one, or none for all.
fn page_repo(cx: &App) -> Option<Option<String>> {
    let window = hooks::main_window(cx)?.window_id();
    let on_page =
        hooks::active_view(cx) == Some(HostView::Other) || crate::pages::is_floating_in(window, cx);
    on_page.then_some(())?;
    crate::pages::picked_repo(window, cx)
}

/// Whether the current focus is Overview or an "All repos" view in a multi-repo session.
pub fn repo_ambiguous(cx: &App) -> bool {
    let w = Workspace::get(cx);
    if let Some(picked) = page_repo(cx) {
        return picked.is_none() && w.repos_at_hand().len() >= 2;
    }
    if w.session_repos().len() < 2 {
        return false;
    }
    let view = hooks::active_view(cx);
    if view == Some(HostView::Overview) {
        return true;
    }
    if view.is_some_and(|v| v != HostView::Session) {
        return false;
    }
    let focused = focused_doc_tab(cx);
    w.shown() == Some(&Doc::SessionOverview)
        || focused.as_ref().is_some_and(|tab| {
            tab.read(cx).doc == Doc::SessionOverview || tab.read(cx).all_repos(cx)
        })
}

/// The repo for a global action: the page's or the focused view's picked repo, else shown `Doc::repo()`, else
/// `Workspace::session_current()`.
pub fn active_repo(cx: &App) -> Option<String> {
    let w = Workspace::get(cx);
    let in_session = |path: &str| w.session_repos().iter().any(|r| r.path == path);
    let dock_visible = hooks::active_view(cx).is_none_or(|v| v == HostView::Session);
    if dock_visible {
        let focused = focused_doc_tab(cx);
        if let Some(repo) = focused
            .as_ref()
            .and_then(|tab| tab.read(cx).repo(cx))
            .filter(|path| in_session(path))
        {
            return Some(repo);
        }
        if let Some(repo) = w
            .shown()
            .and_then(Doc::repo)
            .filter(|path| in_session(path))
            .map(String::from)
        {
            return Some(repo);
        }
        if w.shown().is_none()
            && let Some(repo) = focused
                .as_ref()
                .and_then(|tab| tab.read(cx).doc.repo().map(String::from))
                .filter(|path| in_session(path))
        {
            return Some(repo);
        }
    }
    (page_repo(cx).flatten())
        .filter(|path| w.repos_at_hand().iter().any(|r| r.path == *path))
        .or_else(|| w.session_current().map(String::from))
}

/// Runs `f` on the focused view's repo, or asks via `choose_checkout` when focus is on
/// Overview or an "All repos" view in a multi-repo session.
pub(crate) fn with_active_repo(
    title: &'static str,
    f: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    match (!repo_ambiguous(cx)).then(|| active_repo(cx)).flatten() {
        Some(repo) => f(repo, window, cx),
        None => hooks::choose_checkout(title, Box::new(f), window, cx),
    }
}

/// Opens it in the panel's other half when there are two, else as a tab.
pub(crate) fn open_beside(doc: Doc, keep: bool, w: &mut Window, cx: &mut App) {
    if matches!(doc, Doc::Chat { .. } | Doc::Terminal { .. }) || file_tabs::is_file(&doc) {
        return open_doc(doc, keep, w, cx);
    }
    hooks::enter_session(w, cx);
    panes::open_beside(doc, keep, w, cx);
}

pub(crate) fn open_history(doc: Doc, w: &mut Window, cx: &mut App) {
    if matches!(doc, Doc::Chat { .. } | Doc::Terminal { .. }) || file_tabs::is_file(&doc) {
        return open_doc(doc, false, w, cx);
    }
    hooks::enter_session(w, cx);
    with(cx, |a, cx| panes::open_history(a, doc, w, cx));
}

/// The strip that the keys for the next tab go along, and which of its tabs is in sight.
pub(crate) fn tabs_at_hand(window: &mut Window, cx: &mut App) -> (Vec<(PanelId, String)>, usize) {
    let on_mission = pages::is_open(pages::MISSION, window, cx);
    if pages::is_floating(window, cx) {
        return Default::default();
    }
    let shells = (on_mission && terminals::focused(cx)).then(|| terminals::tabs(cx));
    let strip = shells
        .map(|(tabs, at, _)| (tabs, at))
        .filter(|s| s.0.len() > 1);
    let strip = strip.or_else(|| file_tabs::at_hand(window, cx).filter(|s| s.0.len() > 1));
    match strip {
        Some((tabs, at)) => {
            let named = |t: &Entity<DocTab>| (t.panel_id(cx), t.read(cx).title(cx).to_string());
            (tabs.iter().map(named).collect(), at)
        }
        None if on_mission => focused_tabs(cx),
        None => Default::default(),
    }
}

pub(crate) fn focused_tabs(cx: &App) -> (Vec<(PanelId, String)>, usize) {
    current_area(cx).map_or_else(Default::default, |area| {
        panes::focused_tabs(area.read(cx), cx)
    })
}
