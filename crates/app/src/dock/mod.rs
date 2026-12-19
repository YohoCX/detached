//! The live session's tabs and panes on the kit's dock.

mod doc;
mod panes;
mod skin;
mod tabs;

pub use doc::{DocKind, DocTab, ViewPosition, doc_kind, register_doc};
pub(crate) use tabs::tabs_in;
pub use tabs::tabs_of;
pub(crate) use tabs::{CATEGORIES, close_terminal, unmount_where};

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::Shared;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::dock::{
    DockArea, DockAreaState, DockEvent, DockPlacement, NodeId, PaneNode, PaneRef, Panel,
    PanelEvent, PanelId, PanelInfo, PanelState, PanelView, register_panel,
};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable,
    Global, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Task, WeakEntity, Window, WindowId, div,
    prelude::FluentBuilder, px,
};

use crate::actions::{self, Group, Registration};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, space, theme};

const VERSION: usize = 2;

/// An app in the dock, as its feature registers it.
#[derive(Clone, Copy)]
pub struct AppSpec {
    /// What a saved layout knows it by.
    pub name: &'static str,
    /// The tab's element id.
    pub id: &'static str,
    pub title: &'static str,
    pub action: Option<&'static str>,
    pub view: fn(&mut Window, &mut App) -> AnyView,
    /// What it does each time its tab comes on screen.
    pub shown: Option<fn(&mut Window, &mut App)>,
    /// The single repo the mounted app view targets, if it has its own repo picker.
    pub repo: Option<fn(&AnyView, &App) -> Option<String>>,
}

#[derive(Default)]
struct Apps {
    apps: Vec<AppSpec>,
    toggles: Vec<Registration>,
}

impl Global for Apps {}

/// Adds an app and registers its action; its feature calls this before the window opens.
pub fn register_app(cx: &mut App, app: AppSpec) {
    if let Some(id) = app.action {
        let title = actions::find(id).map_or(app.title, |a| a.title);
        let show = move |window: &mut Window, cx: &mut App| open(app.name, window, cx);
        let reg = actions::register(cx, id, title, Group::View, show);
        cx.default_global::<Apps>().toggles.push(reg);
    }
    cx.default_global::<Apps>().apps.push(app);
}

/// Every app, in the order registered.
pub fn apps(cx: &App) -> Vec<AppSpec> {
    cx.try_global::<Apps>().map_or(vec![], |a| a.apps.clone())
}

/// Pane and tab actions, and categories for the archive.
pub fn register(cx: &mut App) -> Vec<Registration> {
    register_doc(cx, "tool", ToolDocs);
    let mut all = tabs::register(cx);
    all.extend(panes::register(cx));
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

struct Tab {
    app: AppSpec,
    /// Built when first on screen: a hidden view would load and fetch for nobody.
    view: Option<AnyView>,
}

impl Tab {
    pub fn new(app: AppSpec, cx: &mut App) -> Entity<Tab> {
        cx.new(|_| Tab { app, view: None })
    }

    fn mount(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(view) = &self.view {
            return view.clone();
        }
        let view = (self.app.view)(window, cx);
        self.view = Some(view.clone());
        view
    }
}

struct ToolDocs;

fn tool(doc: &Doc, cx: &App) -> Option<AppSpec> {
    let Doc::Tool { name, .. } = doc else {
        return None;
    };
    apps(cx).into_iter().find(|a| a.name == name)
}

impl DocKind for ToolDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::Tool { tab, .. } => tab.clone().into(),
            _ => "doc.tool".into(),
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        tool(doc, cx).map_or_else(
            || match doc {
                Doc::Tool { name, .. } => name.clone().into(),
                _ => "Unavailable tool".into(),
            },
            |app| app.title.into(),
        )
    }

    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let app = tool(doc, cx)?;
        Some(crate::keymap::tip(app.title, app.action?, cx).into())
    }

    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let app = tool(doc, cx);
        if !read_only && let Some(app) = app {
            return Tab::new(app, cx).into();
        }
        let name = self.title(doc, None, cx);
        cx.new(|_| ToolStub {
            name,
            app,
            owner: None,
        })
        .into()
    }
    fn activated(&self, view: &AnyView, w: &mut Window, cx: &mut App) {
        if let Ok(tab) = view.clone().downcast::<Tab>()
            && let Some(shown) = tab.read(cx).app.shown
        {
            shown(w, cx);
        }
    }
    fn repo(&self, view: &AnyView, cx: &App) -> Option<String> {
        let tab = view.clone().downcast::<Tab>().ok()?;
        let tab = tab.read(cx);
        (tab.app.repo?)(tab.view.as_ref()?, cx)
    }
    fn all_repos(&self, view: &AnyView, cx: &App) -> bool {
        let Ok(tab) = view.clone().downcast::<Tab>() else {
            return false;
        };
        let tab = tab.read(cx);
        let (Some(repo), Some(view)) = (tab.app.repo, tab.view.as_ref()) else {
            return false;
        };
        repo(view, cx).is_none()
    }
}

struct ToolStub {
    name: SharedString,
    app: Option<AppSpec>,
    owner: Option<WeakEntity<DocTab>>,
}

impl ToolStub {
    fn live_tool(&self, cx: &App) -> Option<&'static str> {
        let app = self.app?;
        let tab = self.owner.as_ref()?.upgrade()?;
        let w = Workspace::get(cx);
        (tab.read(cx).machine == w.scope().id().machine
            && tab.read(cx).workspace.as_deref() == w.id()
            && !w.session_tab_only()
            && w.scope().is_connected())
        .then_some(app.name)
    }
}

impl Render for ToolStub {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reason = if self.app.is_some() {
            "This tool is read-only in a saved session."
        } else {
            "This tool is unavailable in this build."
        };
        div()
            .id("dock.toolUnavailable")
            .test_support()
            .aria_label(format!("{}: {reason}", self.name))
            .p(space::XL)
            .flex()
            .flex_col()
            .items_start()
            .gap(space::MD)
            .child(self.name.clone())
            .child(div().text_color(theme(cx).muted).child(reason))
            .when_some(self.live_tool(cx), |d, name| {
                d.child(
                    ui::button("dock.tool.openLive", "Open in live session", cx)
                        .role(Role::Button)
                        .aria_label("Open in live session")
                        .test_support()
                        .tab_index(0)
                        .on_hint_click(cx.listener(move |this, _, w, cx| {
                            if this.live_tool(cx) == Some(name) {
                                open(name, w, cx);
                            }
                        })),
                )
            })
            .child(
                ui::quiet_button("dock.tool.close", "Close saved tab", cx)
                    .role(Role::Button)
                    .aria_label("Close saved tab")
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(cx.listener(|this, _, w, cx| {
                        if let Some(tab) = this.owner.as_ref().and_then(WeakEntity::upgrade) {
                            close_doc(tab, w, cx);
                        }
                    })),
            )
    }
}

impl Render for Tab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.mount(window, cx);
        div().flex().flex_col().size_full().min_h_0().child(view)
    }
}

/// A saved panel this build does not have; it saves back what it was given.
pub(super) struct Missing {
    state: PanelState,
    name: &'static str,
    focus: FocusHandle,
}

impl Missing {
    fn title(&self) -> SharedString {
        if self.name == doc::NAME
            && let PanelInfo::Panel(v) = &self.state.info
            && let Some(doc) = v.get("doc").and_then(serde_json::Value::as_object)
            && let Some((kind, data)) = doc.iter().next()
        {
            return data
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(kind)
                .to_string()
                .into();
        }
        self.name.into()
    }
}

impl EventEmitter<PanelEvent> for Missing {}

impl Focusable for Missing {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Missing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = SharedString::from(format!("“{}” is not in this build", self.title()));
        let missing = cx.weak_entity();
        div()
            .id("dock.missing")
            .test_support()
            .aria_label(text.clone())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(space::MD)
            .p(space::XL)
            .text_color(theme(cx).muted)
            .child(text)
            .child(
                ui::quiet_button("dock.missing.close", "Close saved tab", cx)
                    .role(Role::Button)
                    .aria_label("Close saved tab")
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(move |_, window, cx| {
                        if let Some(area) = current_area(cx)
                            && let Some(missing) = missing.upgrade()
                        {
                            let id = missing.panel_id(cx);
                            panes::confirm_close(area, vec![id], None, window, cx);
                        }
                    }),
            )
    }
}

impl Panel for Missing {
    fn panel_name(&self) -> &'static str {
        self.name
    }

    fn dump(&self, _: &App) -> PanelState {
        self.state.clone()
    }
}

fn missing(state: &PanelState, cx: &mut App) -> Arc<dyn PanelView> {
    // Leaked once per unknown name in a saved layout: `panel_name` is `&'static`.
    let name = Box::leak(state.panel_name.clone().into_boxed_str());
    let state = state.clone();
    Arc::new(cx.new(|cx| Missing {
        state,
        name,
        focus: cx.focus_handle(),
    }))
}

#[derive(Default, PartialEq, Eq)]
pub(crate) enum ChatVisibility {
    #[default]
    Hidden,
    Dock,
    Single((String, u32)),
}

#[derive(Default)]
struct Layouts {
    current: String,
    window: Option<WindowId>,
    visible: bool,
    chat_visibility: ChatVisibility,
    areas: HashMap<String, Entity<DockArea>>,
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
    areas(cx)
        .into_iter()
        .flat_map(|area| docs(area.read(cx)))
        .filter_map(|(_, tab)| {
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

#[derive(Deserialize, Serialize)]
struct SavedLayout {
    dock: DockAreaState,
    focus: usize,
}

fn persist(key: &str, area: &Entity<DockArea>, cx: &mut App) {
    let dock = area.read(cx).dump(cx);
    let focus = if layout_key(cx) == key {
        panes::focus_index(area.read(cx), cx)
    } else {
        ui_state::get::<SavedLayout>(key, cx).map_or(0, |s| s.focus)
    };
    ui_state::set(key, SavedLayout { dock, focus }, cx);
}

pub fn save_current(cx: &mut App) {
    if let Some(area) = current_area(cx) {
        persist(&layout_key(cx), &area, cx);
    }
}

fn saved_focus(cx: &App) -> usize {
    ui_state::get::<SavedLayout>(&layout_key(cx), cx).map_or(0, |layout| layout.focus)
}

fn session_layout(workspace: &str, session: &str, cx: &App) -> Option<SavedLayout> {
    ui_state::get::<SavedLayout>(&session_key(workspace, session), cx)
        .filter(|layout| layout.dock.version == Some(VERSION))
}

fn saved_chat(panel: &PanelState, workspace: &str, session: &str) -> Option<Doc> {
    if panel.panel_name == doc::NAME
        && let PanelInfo::Panel(value) = &panel.info
        && let Ok(saved) = doc::Saved::deserialize(value)
        && saved.workspace.as_deref() == Some(workspace)
        && !saved.archived
        && saved.session.as_deref() == Some(session)
        && matches!(saved.doc, Doc::Chat { .. })
    {
        return Some(saved.doc);
    }
    None
}

pub(crate) fn session_chats(workspace: &str, session: &str, cx: &App) -> Vec<(String, u32)> {
    let key = session_key(workspace, session);
    let Some(layouts) = cx.try_global::<Layouts>() else {
        return vec![];
    };
    if let Some(area) = layouts.areas.get(&key) {
        return docs(area.read(cx))
            .into_iter()
            .filter_map(|(_, tab)| {
                let tab = tab.read(cx);
                match &tab.doc {
                    Doc::Chat { repo, n }
                        if !tab.archived()
                            && tab.workspace.as_deref() == Some(workspace)
                            && tab.session.as_deref() == Some(session) =>
                    {
                        Some((repo.clone(), *n))
                    }
                    _ => None,
                }
            })
            .collect();
    }
    fn collect(panel: &PanelState, workspace: &str, session: &str, chats: &mut Vec<(String, u32)>) {
        if let Some(Doc::Chat { repo, n }) = saved_chat(panel, workspace, session) {
            chats.push((repo, n));
        }
        for child in &panel.children {
            collect(child, workspace, session, chats);
        }
    }
    layouts
        .saved_chats
        .borrow_mut()
        .entry(key)
        .or_insert_with(|| {
            let mut chats = vec![];
            if let Some(layout) = session_layout(workspace, session, cx) {
                collect(&layout.dock.center, workspace, session, &mut chats);
            }
            chats
        })
        .clone()
}

fn build_area(key: String, window: &mut Window, cx: &mut App) -> Entity<DockArea> {
    let saved = ui_state::get::<SavedLayout>(&key, cx)
        .filter(|layout| layout.dock.version == Some(VERSION));
    let area = cx.new(|cx| {
        let mut area =
            DockArea::new("dock", Some(VERSION), window, cx).with_renderer(skin::Skin::new(cx));
        if let Some(SavedLayout { mut dock, .. }) = saved {
            dock.left_dock = None;
            dock.right_dock = None;
            dock.bottom_dock = None;
            let _ = area.load(dock, window, cx);
        }
        if needs_overview(&area, cx) {
            initialize_overview(&mut area, window, cx);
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

fn needs_overview(area: &DockArea, cx: &App) -> bool {
    !Workspace::get(cx).session_tab_only()
        && !docs(area)
            .iter()
            .any(|(_, t)| t.read(cx).doc == Doc::SessionOverview)
}

fn initialize_overview(area: &mut DockArea, window: &mut Window, cx: &mut Context<DockArea>) {
    let shown = active(area);
    panes::initialize(area, window, cx);
    if let Some(id) = shown.first() {
        area.select_panel(*id, window, cx);
    }
}

pub(crate) fn ensure_overview(window: &mut Window, cx: &mut App) {
    if let Some(area) = current_area(cx)
        && needs_overview(area.read(cx), cx)
    {
        area.update(cx, |a, cx| initialize_overview(a, window, cx));
    }
}

fn with(cx: &mut App, f: impl FnOnce(&mut DockArea, &mut Context<DockArea>)) {
    if let Some(area) = current_area(cx) {
        area.update(cx, f);
    }
}

/// Opens the app in the focused pane.
pub fn open(name: &str, window: &mut Window, cx: &mut App) {
    crate::shell::enter_session(window, cx);
    if name == "terminal" {
        crate::terminal::open_current(None, window, cx);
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
    apps(cx)
        .into_iter()
        .find(|a| a.name == name)
        .map(|tool| Doc::Tool {
            name: tool.name.into(),
            tab: tool.id.into(),
        })
}

pub(crate) fn can_focus_doc_view(view: EntityId, window: &Window, cx: &App) -> bool {
    if crate::search::overlay_open(cx)
        || crate::shell::overlay_active(window, cx).is_some()
        || ui::menu_open(window, cx)
    {
        return false;
    }
    let (Some(area), Some(doc)) = (current_area(cx), Workspace::get(cx).shown()) else {
        return false;
    };
    let area = area.read(cx);
    docs(area).into_iter().any(|(id, tab)| {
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

pub(crate) fn minimum_width(cx: &App) -> gpui_kit::Pixels {
    current_area(cx).map_or(px(320.), |area| panes::minimum_width(area.read(cx)))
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
    if let Some(node) = node
        && !current_area(cx).is_some_and(|a| {
            a.read(cx)
                .layout(DockPlacement::Center)
                .is_some_and(|t| t.find_node(node).is_some())
        })
    {
        return;
    }
    crate::shell::enter_session(window, cx);
    kind.adopt(&doc, cx);
    with(cx, |a, cx| {
        panes::show_doc(a, doc, kind, panes::Open::Keep, node, window, cx);
    });
}

pub fn close_doc(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if tab.read(cx).closable(cx)
        && let Some(area) = current_area(cx)
    {
        panes::confirm_close(area, vec![tab.panel_id(cx)], None, window, cx);
    }
}

fn unsaved_tabs(cx: &App) -> Vec<Entity<DocTab>> {
    let tabs = areas(cx).into_iter().flat_map(|a| docs(a.read(cx)));
    tabs.map(|(_, t)| t)
        .filter(|t| t.read(cx).unsaved(cx))
        .collect()
}

type DraftBatch = (
    PathBuf,
    Vec<(detached_core::drafts::Key, detached_core::drafts::Draft)>,
    oneshot::Sender<()>,
);

#[derive(Default)]
struct DraftQueue {
    running: bool,
    batches: VecDeque<DraftBatch>,
}

#[derive(Default)]
struct PendingDrafts {
    queue: Arc<Mutex<DraftQueue>>,
    last: Option<Shared<oneshot::Receiver<()>>>,
}

impl Global for PendingDrafts {}

pub(crate) fn pending_drafts(cx: &App) -> Option<Shared<oneshot::Receiver<()>>> {
    cx.try_global::<PendingDrafts>()?.last.clone()
}

fn save_drafts(cx: &mut App) -> Option<Shared<oneshot::Receiver<()>>> {
    let drafts: Vec<_> = unsaved_tabs(cx)
        .into_iter()
        .filter_map(|tab| tab.read(cx).draft(cx))
        .collect();
    if drafts.is_empty() {
        return pending_drafts(cx);
    }
    let data_dir = kernel::core(cx).data_dir.clone();
    let (done, wait) = oneshot::channel();
    let wait = wait.shared();
    let queue = {
        let state = cx.default_global::<PendingDrafts>();
        state.last = Some(wait.clone());
        let mut q = state.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.batches.push_back((data_dir, drafts, done));
        if q.running {
            None
        } else {
            q.running = true;
            Some(state.queue.clone())
        }
    };
    if let Some(queue) = queue {
        kernel::blocking::run(cx, move || {
            loop {
                let batch = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    match q.batches.pop_front() {
                        Some(batch) => batch,
                        None => {
                            q.running = false;
                            return;
                        }
                    }
                };
                let (data_dir, drafts, done) = batch;
                for (key, draft) in drafts {
                    let _ = key.save(&data_dir, &draft);
                }
                let _ = done.send(());
            }
        })
        .detach();
    }
    Some(wait)
}

fn discard_tabs(tabs: &[Entity<DocTab>], cx: &mut App) -> Vec<Task<()>> {
    tabs.iter()
        .map(|t| t.update(cx, |t, cx| t.discard(cx)))
        .collect()
}

fn confirm_and_discard(
    tabs: Vec<Entity<DocTab>>,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let discard = tabs.clone();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            if !discarded {
                return then(w, cx);
            }
            let tasks = discard_tabs(&discard, cx);
            crate::spawn_window(w, cx, async move |cx| {
                futures::future::join_all(tasks).await;
                let _ = cx.update(then);
            })
            .detach();
        },
        window,
        cx,
    );
}

pub(crate) fn running(cx: &App) -> Vec<String> {
    let mut live = crate::chat::live(cx);
    live.extend(kernel::workset::running_work(cx));
    let local = Workspace::get(cx).local_id();
    live.extend(
        kernel::proc::all_in(cx, local)
            .iter()
            .map(|process| process.read(cx))
            .filter(|process| process.running())
            .map(|process| format!("Process: {} · {}", process.name, process.repo)),
    );
    live
}

pub fn confirm_window_close(window: &mut Window, cx: &mut App) -> bool {
    let tabs = unsaved_tabs(cx);
    let other_shell = cx
        .windows()
        .into_iter()
        .any(|w| w != window.window_handle() && w.downcast::<gpui_kit::base::Root>().is_some());
    if !other_shell && crate::owner::quits_on_close(cx) {
        let work = running(cx);
        if !work.is_empty() {
            panes::confirm_live(
                work,
                "Close the last window with work in progress?",
                &["Keep running in the background", "Stop and quit", "Cancel"],
                move |choice, w, cx| {
                    confirm_and_discard(
                        tabs,
                        move |w, cx| {
                            if choice == 0 {
                                crate::owner::stay_on_close(cx);
                            }
                            w.remove_window();
                        },
                        w,
                        cx,
                    )
                },
                window,
                cx,
            );
            return false;
        }
    }
    if tabs.is_empty() {
        return true;
    }
    confirm_and_discard(tabs, |w, _| w.remove_window(), window, cx);
    false
}

pub fn quit(cx: &mut App) {
    let tabs = unsaved_tabs(cx);
    let live = running(cx);
    let window = crate::shell::main_window(cx);
    match window.filter(|_| !tabs.is_empty() || !live.is_empty()) {
        Some(window) => cx.defer(move |cx| {
            window
                .update(cx, |_, w, cx| {
                    panes::confirm_live(
                        live,
                        "Quit Detached and stop live work?",
                        &["Quit", "Cancel"],
                        move |_, w, cx| confirm_and_discard(tabs, |_, cx| cx.quit(), w, cx),
                        w,
                        cx,
                    )
                })
                .ok();
        }),
        None => cx.quit(),
    }
}

pub fn confirm_restart(
    run: impl FnOnce(&mut Window, &mut App) -> Task<bool> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let tabs = unsaved_tabs(cx);
    let discard = tabs.clone();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            let done = run(w, cx);
            kernel::spawn(cx, async move |cx| {
                if done.await {
                    let tasks = if discarded {
                        cx.update(|cx| discard_tabs(&discard, cx))
                    } else {
                        vec![]
                    };
                    futures::future::join_all(tasks).await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        },
        window,
        cx,
    );
}

pub(crate) fn remove_doc(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    for area in areas(cx) {
        if docs(area.read(cx)).iter().any(|(_, t)| *t == tab) {
            area.update(cx, |a, cx| a.remove_panel(tab.clone(), window, cx));
            break;
        }
    }
}

pub fn close_docs(gone: impl Fn(&Doc) -> bool, window: &mut Window, cx: &mut App) {
    let tabs: Vec<_> = areas(cx)
        .iter()
        .flat_map(|a| docs(a.read(cx)))
        .filter(|(_, t)| {
            let tab = t.read(cx);
            tab.machine.is_local() && !tab.archived() && gone(&tab.doc)
        })
        .map(|(_, t)| t)
        .collect();
    for tab in tabs {
        remove_doc(tab, window, cx);
    }
}

/// Closes the tabs, in any session, whose built view is `gone`.
pub(crate) fn close_docs_where(gone: fn(&AnyView, &App) -> bool, cx: &mut App) {
    let tabs: Vec<_> = (areas(cx).iter().flat_map(|a| docs(a.read(cx))))
        .map(|(_, t)| t)
        .filter(|t| t.read(cx).view.as_ref().is_some_and(|v| gone(v, cx)))
        .collect();
    let id = cx.try_global::<Layouts>().and_then(|l| l.window);
    if let Some(window) = cx.windows().into_iter().find(|w| Some(w.window_id()) == id)
        && !tabs.is_empty()
    {
        _ = window.update(cx, |_, window, cx| {
            for tab in tabs {
                remove_doc(tab, window, cx);
            }
        });
    }
}

pub(crate) fn close_chat(
    workspace: &str,
    session: &str,
    doc: &Doc,
    window: &mut Window,
    cx: &mut App,
) {
    let key = session_key(workspace, session);
    let Some(layouts) = cx.try_global::<Layouts>() else {
        return;
    };
    if let Some(area) = layouts.areas.get(&key).cloned() {
        let tabs = docs(area.read(cx));
        area.update(cx, |a, cx| {
            for (_, tab) in tabs {
                let t = tab.read(cx);
                if !t.archived()
                    && t.doc == *doc
                    && t.workspace.as_deref() == Some(workspace)
                    && t.session.as_deref() == Some(session)
                {
                    a.remove_panel(tab, window, cx);
                }
            }
        });
        return;
    }
    fn remove(panel: &mut PanelState, workspace: &str, session: &str, doc: &Doc) -> bool {
        if let PanelInfo::Tabs { active_index } = &mut panel.info
            && let Some(i) = panel
                .children
                .iter()
                .position(|p| saved_chat(p, workspace, session).as_ref() == Some(doc))
        {
            panel.children.remove(i);
            *active_index = active_index
                .saturating_sub(usize::from(i < *active_index))
                .min(panel.children.len().saturating_sub(1));
            return true;
        }
        panel
            .children
            .iter_mut()
            .any(|p| remove(p, workspace, session, doc))
    }
    if let Some(mut layout) = session_layout(workspace, session, cx)
        && remove(&mut layout.dock.center, workspace, session, doc)
    {
        layouts.saved_chats.borrow_mut().remove(&key);
        ui_state::set(&key, layout, cx);
        cx.refresh_windows();
    }
}

pub(crate) fn close_chat_later(workspace: String, session: String, doc: Doc, cx: &mut App) {
    cx.defer(move |cx| {
        let id = cx.try_global::<Layouts>().and_then(|l| l.window);
        if let Some(window) = cx.windows().into_iter().find(|w| Some(w.window_id()) == id) {
            _ = window.update(cx, |_, window, cx| {
                close_chat(&workspace, &session, &doc, window, cx);
            });
        }
    });
}

pub(crate) fn show(doc: Doc, window: &mut Window, cx: &mut App) {
    open_doc(doc, false, window, cx);
}

pub(crate) fn open_doc(doc: Doc, keep: bool, window: &mut Window, cx: &mut App) {
    crate::shell::enter_session(window, cx);
    area(window, cx).update(cx, |area, cx| show_doc(area, doc, keep, window, cx));
}

pub(crate) fn open_doc_view(doc: Doc, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    let kind = doc_kind(doc.kind(), cx)?;
    crate::shell::enter_session(window, cx);
    let tab = area(window, cx).update(cx, |a, cx| {
        panes::show_doc(a, doc, kind, panes::Open::Keep, None, window, cx)
    })?;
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
        crate::shell::enter_session(window, cx);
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

pub(crate) fn set_chat_visibility(visibility: ChatVisibility, cx: &mut App) {
    let layouts = cx.default_global::<Layouts>();
    if layouts.chat_visibility != visibility {
        layouts.chat_visibility = visibility;
        sync_chat_visibility(cx);
    }
}

pub(crate) fn sync_chat_visibility(cx: &mut App) {
    let mut shown = vec![];
    let mut visible_tabs = HashSet::new();
    let visibility = cx
        .try_global::<Layouts>()
        .filter(|layouts| layouts.visible)
        .map(|layouts| &layouts.chat_visibility);
    if let Some(ChatVisibility::Single(chat)) = visibility {
        shown.push(chat.clone());
    } else if matches!(visibility, Some(ChatVisibility::Dock))
        && let Some(area) = current_area(cx)
    {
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
                if let Doc::Chat { repo, n } = &tab.read(cx).doc {
                    shown.push((repo.clone(), *n));
                }
            }
        }
    }
    crate::chat::visibility(&shown, cx);
    let mounted: Vec<_> = areas(cx)
        .into_iter()
        .flat_map(|area| docs(area.read(cx)))
        .filter_map(|(_, tab)| {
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
        docs(area.read(cx))
            .into_iter()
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
    let mut tabs: Vec<_> = areas(cx)
        .into_iter()
        .flat_map(|a| docs(a.read(cx)))
        .filter_map(|(panel, tab)| {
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
    crate::shell::enter_session(w, cx);
    with(cx, |a, cx| reveal(a, id, w, cx));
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

fn focused_doc_tab(cx: &App) -> Option<Entity<DocTab>> {
    let w = Workspace::get(cx);
    current_area(cx)
        .and_then(|area| panes::focused_tab(area.read(cx), cx))
        .filter(|tab| w.shown().is_none_or(|doc| *doc == tab.read(cx).doc))
}

/// Whether the current focus is Overview or an "All repos" view in a multi-repo session.
pub fn repo_ambiguous(cx: &App) -> bool {
    let w = Workspace::get(cx);
    if w.session_repos().len() < 2 {
        return false;
    }
    if crate::shell::active_view(cx) == Some(crate::shell::ShellView::Overview) {
        return true;
    }
    if crate::shell::active_view(cx).is_some_and(|v| v != crate::shell::ShellView::Session) {
        return false;
    }
    let focused = focused_doc_tab(cx);
    w.shown() == Some(&Doc::SessionOverview)
        || focused.as_ref().is_some_and(|tab| {
            tab.read(cx).doc == Doc::SessionOverview || tab.read(cx).all_repos(cx)
        })
}

/// The repo for a global action: focused view's picked repo, else shown `Doc::repo()`, else
/// `Workspace::session_current()`.
pub fn active_repo(cx: &App) -> Option<String> {
    let w = Workspace::get(cx);
    let in_session = |path: &str| w.session_repos().iter().any(|r| r.path == path);
    let dock_visible =
        crate::shell::active_view(cx).is_none_or(|v| v == crate::shell::ShellView::Session);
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
    w.session_current().map(String::from)
}

/// Runs `f` on the focused view's repo, or asks via `choose_checkout` when focus is on
/// Overview or an "All repos" view in a multi-repo session.
pub(crate) fn with_active_repo(
    title: &'static str,
    f: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if repo_ambiguous(cx) {
        crate::search::choose_checkout(title, f, window, cx);
    } else if let Some(repo) = active_repo(cx) {
        f(repo, window, cx);
    } else {
        crate::search::choose_checkout(title, f, window, cx);
    }
}

pub(crate) fn open_beside(doc: Doc, split: bool, keep: bool, w: &mut Window, cx: &mut App) {
    crate::shell::enter_session(w, cx);
    panes::open_beside(
        doc,
        split.then_some(gpui_kit::base::Placement::Right),
        keep,
        w,
        cx,
    );
}

pub(crate) fn terminal_below_in(cwd: Option<String>, w: &mut Window, cx: &mut App) {
    crate::shell::enter_session(w, cx);
    if let Some(cwd) = crate::terminal::local_shell_folder(cwd, false, cx) {
        panes::terminal_below(cwd, w, cx);
    }
}

/// In the active repo, else the workspace's first folder; a missing worktree is skipped.
pub(crate) fn terminal_below(w: &mut Window, cx: &mut App) {
    terminal_below_in(active_repo(cx), w, cx);
}

pub(crate) fn show_terminal_below(doc: Doc, w: &mut Window, cx: &mut App) {
    panes::show_terminal_below(doc, w, cx);
}

pub(crate) fn open_history(doc: Doc, w: &mut Window, cx: &mut App) {
    crate::shell::enter_session(w, cx);
    with(cx, |a, cx| panes::open_history(a, doc, w, cx));
}

pub(crate) fn focused_tabs(cx: &App) -> (Vec<(PanelId, String)>, usize) {
    current_area(cx).map_or_else(Default::default, |area| {
        panes::focused_tabs(area.read(cx), cx)
    })
}

pub(crate) fn open_companion(doc: Doc, focus: bool, w: &mut Window, cx: &mut App) {
    crate::shell::enter_session(w, cx);
    panes::open_beside(doc, Some(gpui_kit::base::Placement::Bottom), focus, w, cx);
}
