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
mod tools;

use chats::all_tabs;
pub(crate) use chats::{
    beside_first, chat, chat_focused, click as click_chat, focus as focus_chat, show_first,
};
pub(crate) use closing::{close_chat, close_chat_later, close_docs_where, remove_doc, running};
pub use closing::{close_doc, close_docs, confirm_restart, confirm_window_close, quit};
pub use doc::{DocKind, DocTab, ViewPosition, doc_kind, register_doc};
pub(crate) use drafts::pending_drafts;
use drafts::save_drafts;
pub(crate) use file_tabs::{close_other_files, file, files, select_file};
use held::Held;
pub(crate) use hooks::*;
pub(crate) use panes::open_companion;
pub(crate) use place::{Fill, columns, hide_panel, place, set_place, show_panel, toggle_fill};
use place::{Place, widen};
pub use saved::save_current;
use saved::{SavedLayout, persist, persist_key, saved_focus};
pub(crate) use saved::{has_files, session_chats};
pub(crate) use tabs::tabs_in;
pub use tabs::tabs_of;
pub(crate) use tabs::{close_terminal, unmount_where};

use tools::{Missing, Tab, ToolDocs, ToolStub, missing};

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use gpui_kit::base::dock::{
    DockArea, DockEvent, DockPlacement, NodeId, PaneNode, PaneRef, PanelId, PanelView,
    register_panel,
};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EntityId, Global, IntoElement, ParentElement,
    Render, SharedString, Styled, Window, WindowId, div,
};

use crate::actions::{self, Group, Registration};
use crate::panel;
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::{self, space};

const VERSION: usize = 2;

/// Pane and tab actions, and categories for the archive.
pub fn register(cx: &mut App) -> Vec<Registration> {
    register_doc(cx, "tool", ToolDocs);
    let doc = |doc, w: &mut Window, cx: &mut App| open_doc(doc, true, w, cx);
    panel::set_opener(cx, panel::Opener { tool: open, doc });
    let mut all = tabs::register(cx);
    all.extend(panes::register(cx).into_iter().chain([skin::register(cx)]));
    cx.on_window_closed(|cx, id| {
        if cx.try_global::<Layouts>().and_then(|z| z.window) == Some(id) {
            save_current(cx);
            set_visible(false, cx);
        }
        if cx.windows().is_empty() {
            panes::reset_asking(cx);
            let _ = save_drafts(cx);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        save_current(cx);
        let done = save_drafts(cx);
        async move {
            if let Some(done) = done {
                let _ = done.await;
            }
        }
    })
    .detach();
    all.push(actions::register(
        cx,
        "app.quit",
        "Quit",
        Group::View,
        |_, cx| quit(cx),
    ));
    all
}

/// Closes workspace `id`'s tabs.
pub fn forget_workspace(id: &str, window: &mut Window, cx: &mut App) {
    tabs::forget(id, window, cx);
}

pub(crate) fn forget_workspace_in(id: &kernel::calls::ScopeId, window: &mut Window, cx: &mut App) {
    if id.is_local() {
        forget_workspace(&id.workspace, window, cx);
    } else {
        for tab in tabs_in(id, cx) {
            remove_doc(tab, window, cx);
        }
    }
}

#[derive(Default)]
struct Layouts {
    current: String,
    window: Option<WindowId>,
    visible: bool,
    /// Whether the window is on a mission's page.
    on_mission: bool,
    areas: HashMap<String, Entity<DockArea>>,
    chats: HashMap<String, Held>,
    files: HashMap<String, Held>,
    places: HashMap<String, Place>,
    saved_chats: RefCell<HashMap<String, Vec<(String, u32)>>>,
    visits: u64,
}

impl Global for Layouts {}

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
    cx.try_global::<Layouts>()
        .map_or_else(Vec::new, |z| z.areas.values().cloned().collect())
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
    cx.try_global::<Layouts>()?
        .areas
        .get(&layout_key(cx))
        .cloned()
}

pub(super) fn new_window(window: &mut Window, cx: &mut App) {
    panes::reset_asking(cx);
    if cx.try_global::<Layouts>().is_some() {
        cx.remove_global::<Layouts>();
    }
    restore(window, cx);
    cx.global_mut::<Layouts>().window = Some(window.window_handle().window_id());
    set_visible(window.is_visible(), cx);
}

pub fn area(window: &mut Window, cx: &mut App) -> Entity<DockArea> {
    if let Some(area) = current_area(cx) {
        return area;
    }
    if cx.try_global::<Layouts>().is_none() {
        register_panel(cx, doc::NAME, |b, _, cx| {
            doc::load(b.state(), cx).unwrap_or_else(|| missing(b.state(), cx))
        });
        cx.set_global(Layouts::default());
    }
    let key = layout_key(cx);
    build_area(key, window, cx)
}

fn build_area(key: String, window: &mut Window, cx: &mut App) -> Entity<DockArea> {
    let saved = ui_state::get::<SavedLayout>(&key, cx)
        .filter(|layout| layout.dock.version == Some(VERSION));
    let w = Workspace::get(cx);
    let (workspace, session) = (w.scope().id().workspace.clone(), w.session_id().to_owned());
    let (saved, chats, files, place) = saved.map_or_else(Default::default, |mut layout| {
        layout.gather(&workspace, &session);
        (Some(layout.dock), layout.chats, layout.files, layout.place)
    });
    let (chats, files) = (Held::load(chats, cx), Held::load(files, cx));
    let layouts = cx.global_mut::<Layouts>();
    layouts.chats.insert(key.clone(), chats);
    layouts.files.insert(key.clone(), files);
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
    let layouts = cx.global_mut::<Layouts>();
    layouts.saved_chats.get_mut().remove(&key);
    layouts.areas.insert(key.clone(), area.clone());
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
    let mut zoom = area.read(cx).zoomed_group();
    cx.observe(&area, move |area, cx| {
        let now = area.read(cx).zoomed_group();
        if zoom != now {
            zoom = now;
            sync_chat_visibility(cx);
        }
    })
    .detach();
    area
}

/// The tools that stand in every mission's panel and cannot be closed.
fn pinned(cx: &App) -> Vec<Doc> {
    if Workspace::get(cx).session_tab_only() {
        return vec![];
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

pub(crate) fn can_focus_doc_view(view: EntityId, window: &Window, cx: &App) -> bool {
    if hooks::focus_blocked(cx)
        || ui::overlay::of(window, cx).is_some_and(|o| o.read(cx).active().is_some())
        || ui::menu_open(window, cx)
    {
        return false;
    }
    let (Some(area), Some(doc)) = (current_area(cx), Workspace::get(cx).shown()) else {
        return false;
    };
    let held = [chat(cx), file(cx)].into_iter().flatten().any(|tab| {
        let tab = tab.read(cx);
        tab.view.as_ref().is_some_and(|v| v.entity_id() == view) && &tab.doc == doc
    });
    let area = area.read(cx);
    held || docs(area).into_iter().any(|(id, tab)| {
        let tab = tab.read(cx);
        tab.view.as_ref().is_some_and(|v| v.entity_id() == view)
            && &tab.doc == doc
            && area.zoomed_group().is_none_or(|node| {
                area.layout(DockPlacement::Center)
                    .and_then(|t| t.find_panel_node(id))
                    == Some(node)
            })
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
        ui::glass(div(), cx)
            .px(ui::theme::segment::PAD)
            .py(space::XS)
            .child(self.title.clone())
    }
}

/// Opens a dropped document in the target pane.
pub fn drop_doc(doc: Doc, node: Option<NodeId>, window: &mut Window, cx: &mut App) {
    let Some(kind) = doc_kind(doc.kind(), cx) else {
        return;
    };
    if file_tabs::is_file(&doc) {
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

pub(crate) fn open_doc(doc: Doc, keep: bool, window: &mut Window, cx: &mut App) {
    if file_tabs::is_file(&doc) {
        file_tabs::open(doc, keep, window, cx);
        return;
    }
    hooks::enter_session(window, cx);
    let area = area(window, cx);
    if matches!(doc, Doc::Chat { .. }) {
        chats::show(doc, window, cx);
    } else {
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
    } else {
        area.update(cx, |a, cx| {
            panes::show_doc(a, doc, kind, panes::Open::Keep, None, window, cx)
        })?
    };
    Some(tab.update(cx, |t, cx| t.mount(window, cx)))
}

pub(crate) fn archived_tabs(cx: &App) -> Vec<Doc> {
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        return vec![];
    }
    let workspace = w.id();
    ui_state::archived_tabs(cx)
        .into_iter()
        .filter(|tab| {
            tab.workspace.as_deref() == workspace && doc_kind(tab.doc.kind(), cx).is_some()
        })
        .map(|tab| tab.doc)
        .collect()
}

pub(crate) fn open_archived(doc: Doc, window: &mut Window, cx: &mut App) {
    if let Some(kind) = doc_kind(doc.kind(), cx) {
        hooks::enter_session(window, cx);
        area(window, cx).update(cx, |area, cx| {
            panes::show_doc(area, doc, kind, panes::Open::Archived, None, window, cx);
        });
    }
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
    cx.default_global::<Layouts>().visible = visible;
    sync_chat_visibility(cx);
}

pub(crate) fn set_on_mission(on: bool, cx: &mut App) {
    let layouts = cx.default_global::<Layouts>();
    if std::mem::replace(&mut layouts.on_mission, on) != on {
        sync_chat_visibility(cx);
    }
}

pub(crate) fn sync_chat_visibility(cx: &mut App) {
    let mut shown = vec![];
    let mut visible_tabs = HashSet::new();
    let on_screen = cx
        .try_global::<Layouts>()
        .is_some_and(|layouts| layouts.visible && layouts.on_mission);
    if let Some(area) = current_area(cx).filter(|_| on_screen) {
        if let Some(tab) = chat(cx) {
            visible_tabs.insert(tab.entity_id());
            if let Doc::Chat { repo, n } = &tab.read(cx).doc {
                shown.push((repo.clone(), *n));
            }
        }
        let area = area.read(cx);
        let zoomed = area.zoomed_group();
        for (node, tabs, selected) in panes::groups(area) {
            if zoomed.is_some_and(|zoomed| zoomed != node) {
                continue;
            }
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
    hooks::chat_visibility(&shown, cx);
    let mounted: Vec<_> = all_tabs(cx)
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
}

pub(crate) fn switchable_tabs(cx: &App, skip_recent: bool) -> Vec<(PanelId, String)> {
    current_area(cx).map_or_else(Vec::new, |area| {
        let files = files(cx).0.into_iter().map(|tab| (tab.panel_id(cx), tab));
        docs(area.read(cx))
            .into_iter()
            .chain(files)
            .filter(|(_, tab)| {
                let tab = tab.read(cx);
                tabs::mine(tab, cx)
                    && !matches!(tab.doc, Doc::Chat { .. })
                    && (!skip_recent || recent(tab).is_none())
            })
            .map(|(id, tab)| (id, tab.read(cx).title(cx).to_string()))
            .collect()
    })
}

#[derive(Clone)]
pub(crate) struct RecentTab {
    pub title: String,
    pub doc: Doc,
    pub session: String,
    pub panel: PanelId,
}

fn visit(tab: &mut DocTab, cx: &mut Context<DocTab>) {
    let l = cx.global_mut::<Layouts>();
    l.visits += 1;
    tab.visited = l.visits;
}

fn recent(tab: &DocTab) -> Option<u64> {
    (tab.visited > 0
        && !tab.archived()
        && matches!(tab.doc, Doc::Chat { .. } | Doc::Terminal { .. }))
    .then_some(tab.visited)
}

pub(crate) fn recent_tabs(cx: &App) -> Vec<RecentTab> {
    let w = Workspace::get(cx);
    let mut tabs: Vec<_> = all_tabs(cx)
        .into_iter()
        .filter_map(|tab| {
            let panel = tab.panel_id(cx);
            let tab = tab.read(cx);
            let session = tab.session.as_deref()?;
            if tab.machine != w.scope().id().machine
                || tab.workspace.as_deref() != w.id()
                || (session != detached_core::sessions::MAIN
                    && !w.sessions().iter().any(|s| s.id == session && s.visible()))
            {
                return None;
            }
            Some((
                recent(tab)?,
                RecentTab {
                    title: tab.title(cx).to_string(),
                    doc: tab.doc.clone(),
                    session: session.into(),
                    panel,
                },
            ))
        })
        .collect();
    tabs.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    tabs.into_iter().map(|(_, tab)| tab).collect()
}

pub(crate) fn select_tab(id: PanelId, w: &mut Window, cx: &mut App) {
    hooks::enter_session(w, cx);
    if current_area(cx).is_some_and(|a| a.read(cx).panel(id).is_some()) {
        return with(cx, |a, cx| reveal(a, id, w, cx));
    }
    let tab = all_tabs(cx).into_iter().find(|t| t.panel_id(cx) == id);
    if let Some(doc) = tab.map(|t| t.read(cx).doc.clone()) {
        open_doc(doc, true, w, cx);
    }
}

pub(crate) fn restore(w: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some((old, area)) = cx
        .try_global::<Layouts>()
        .filter(|z| z.current != key)
        .and_then(|z| Some((z.current.clone(), z.areas.get(&z.current)?.clone())))
    {
        persist(&old, &area, cx);
    }
    let area = area(w, cx);
    cx.global_mut::<Layouts>().current = key;
    let work = Workspace::get(cx);
    if work.scope().id().is_local() {
        ui_state::assign_archived_tabs(work.id().map(String::from), cx);
    }
    panes::changed(&area, cx);
}

/// The tab the keys are for: the chat's or the one in the panel's focused half.
fn focused_tab(cx: &App) -> Option<Entity<DocTab>> {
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
    (hooks::active_view(cx)? == HostView::Other).then_some(())?;
    crate::pages::picked_repo(hooks::main_window(cx)?.window_id(), cx)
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
        None => hooks::choose_checkout(title, false, Box::new(f), window, cx),
    }
}

/// Opens it in the panel's other half when there are two, else as a tab.
pub(crate) fn open_beside(doc: Doc, keep: bool, w: &mut Window, cx: &mut App) {
    if matches!(doc, Doc::Chat { .. }) || file_tabs::is_file(&doc) {
        return open_doc(doc, keep, w, cx);
    }
    hooks::enter_session(w, cx);
    panes::open_beside(doc, keep, w, cx);
}

pub(crate) fn terminal_below_in(cwd: Option<String>, w: &mut Window, cx: &mut App) {
    hooks::enter_session(w, cx);
    let Some(cwd) = hooks::local_shell_folder(cwd, cx) else {
        return;
    };
    let area = area(w, cx);
    let open = docs(area.read(cx)).into_iter().find(|(_, tab)| {
        let tab = tab.read(cx);
        tabs::mine(tab, cx) && matches!(&tab.doc, Doc::Terminal { cwd: at, .. } if *at == cwd)
    });
    if let Some((id, _)) = open {
        area.update(cx, |a, cx| reveal(a, id, w, cx));
    } else if kernel::pty::Ptys::get(cx).broker_available() {
        hooks::open_local_below(cwd, w, cx);
    } else {
        open_doc(Doc::terminal(0, cwd), true, w, cx);
    }
}

/// In the active repo, else the workspace's first folder; a missing worktree is skipped.
pub(crate) fn terminal_below(w: &mut Window, cx: &mut App) {
    terminal_below_in(active_repo(cx), w, cx);
}

pub(crate) fn open_history(doc: Doc, w: &mut Window, cx: &mut App) {
    if matches!(doc, Doc::Chat { .. }) || file_tabs::is_file(&doc) {
        return open_doc(doc, false, w, cx);
    }
    hooks::enter_session(w, cx);
    with(cx, |a, cx| panes::open_history(a, doc, w, cx));
}

pub(crate) fn focused_tabs(cx: &App) -> (Vec<(PanelId, String)>, usize) {
    current_area(cx).map_or_else(Default::default, |area| {
        panes::focused_tabs(area.read(cx), cx)
    })
}
