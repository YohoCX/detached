use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::dock::{
    DockArea, DockPlacement, InsertTarget, NodeId, PaneNode, PaneRef, PanelId, PanelView,
};
use gpui_kit::base::{PANEL_MIN_SIZE, Placement};
use gpui_kit::{
    AnyView, App, AppContext, Bounds, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, SharedString, Styled, Window, div,
};
use kernel::{doc::Doc, workspace::Workspace};
use kit::basis::Icon;
use kit::controls::{Menu, icon_button, item, menu, menu_button};

use super::{DocKind, DocTab, hooks};
use crate::actions::{self, Registration};

mod close;
mod split;

use close::{close, close_half};
pub(super) use close::{close_panels, confirm_close, confirm_live, confirm_unsaved};
pub(crate) use split::open_companion;
pub(super) use split::{adjust_split, open_beside, stack};
use split::{other_half, split};

#[derive(Default)]
struct Panes {
    focus: HashMap<String, NodeId>,
    bounds: HashMap<NodeId, Bounds<Pixels>>,
    history: HashMap<String, Vec<(Doc, NodeId)>>,
}

impl Global for Panes {}

/// Whether the window waits for an answer to one of the questions here.
#[derive(Default)]
struct Asking(bool);

fn tree(area: &DockArea) -> Option<&PaneNode> {
    area.layout(DockPlacement::Center).map(|l| l.root())
}

pub(super) fn count(area: &DockArea) -> usize {
    groups(area).len()
}

pub(super) fn is_first(area: &DockArea, node: NodeId) -> bool {
    groups(area).first().is_some_and(|g| g.0 == node)
}

pub(super) fn groups(area: &DockArea) -> Vec<(NodeId, Vec<PanelId>, usize)> {
    let mut out = Vec::new();
    if let Some(root) = tree(area) {
        root.walk(&mut |n| {
            if let PaneRef::Tabs { panels, active_ix } = n.kind() {
                out.push((n.id(), panels.to_vec(), active_ix));
            }
        });
    }
    out
}

fn focused(area: &DockArea, cx: &App) -> Option<NodeId> {
    let groups = groups(area);
    let key = super::layout_key(cx);
    cx.try_global::<Panes>()
        .and_then(|p| p.focus.get(&key).copied())
        .filter(|node| groups.iter().any(|g| g.0 == *node))
        .or_else(|| {
            let ix = super::saved_focus(cx);
            groups.get(ix).or_else(|| groups.first()).map(|g| g.0)
        })
}

pub(super) fn is_focused(area: &DockArea, node: NodeId, cx: &App) -> bool {
    focused(area, cx) == Some(node)
}

pub(super) fn focus_index(area: &DockArea, cx: &App) -> usize {
    groups(area)
        .iter()
        .position(|g| is_focused(area, g.0, cx))
        .unwrap_or_default()
}

fn mark(node: NodeId, cx: &mut Context<DockArea>) {
    super::chats::leave(cx);
    super::terminals::leave(cx);
    let key = super::layout_key(cx);
    if cx.default_global::<Panes>().focus.insert(key, node) != Some(node) {
        cx.emit(gpui_kit::base::dock::DockEvent::LayoutChanged);
    }
}

pub(super) fn focused_tab(area: &DockArea, cx: &App) -> Option<Entity<DocTab>> {
    let (_, tabs, ix) = groups(area)
        .into_iter()
        .find(|g| is_focused(area, g.0, cx))?;
    tabs.get(ix)
        .and_then(|id| area.panel(*id))
        .and_then(|p| p.view().downcast::<DocTab>().ok())
}

pub(super) fn changed(area: &gpui_kit::Entity<DockArea>, cx: &mut App) {
    if super::current_area(cx).as_ref() != Some(area) {
        return;
    }
    let tab = super::focused_tab(cx);
    let doc = tab.as_ref().map(|t| t.read(cx).doc.clone());
    if doc.as_ref() != Workspace::get(cx).shown() {
        if let Some(tab) = tab {
            tab.update(cx, super::visit);
        }
        Workspace::global(cx).update(cx, |w, cx| w.set_shown(doc, cx));
    }
    super::sync_chat_visibility(cx);
}

pub(super) fn focus(
    area: &mut DockArea,
    node: NodeId,
    id: PanelId,
    w: &mut Window,
    cx: &mut Context<DockArea>,
) {
    select(area, node, id, true, w, cx);
}

fn select(
    area: &mut DockArea,
    node: NodeId,
    id: PanelId,
    keyboard: bool,
    w: &mut Window,
    cx: &mut Context<DockArea>,
) {
    mark(node, cx);
    area.select_panel(id, w, cx);
    if let Some(panel) = area.panel(id) {
        if let Ok(tab) = panel.view().downcast::<DocTab>() {
            let tab = super::inner(&tab, cx);
            tab.update(cx, super::visit);
            let doc = tab.read(cx).doc.clone();
            Workspace::global(cx).update(cx, |work, cx| work.set_shown(Some(doc), cx));
            if keyboard {
                w.focus(&tab.focus_handle(cx), cx);
                tab.update(cx, |tab, cx| tab.take_focus(w, cx));
            }
        } else if keyboard {
            w.focus(&panel.focus_handle(cx), cx);
        }
    }
    cx.notify();
}

pub(super) fn click(node: NodeId, w: &mut Window, cx: &mut App) {
    super::with(cx, |a, cx| {
        if let Some((_, tabs, ix)) = groups(a).into_iter().find(|g| g.0 == node)
            && let Some(id) = tabs.get(ix)
        {
            mark(node, cx);
            if let Some(tab) = a
                .panel(*id)
                .and_then(|p| p.view().downcast::<DocTab>().ok())
            {
                let tab = super::inner(&tab, cx);
                tab.update(cx, super::visit);
                let doc = tab.read(cx).doc.clone();
                Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
            }
            cx.notify();
        }
    });
    w.refresh();
}

pub(super) fn measure(node: NodeId, bounds: Bounds<Pixels>, cx: &mut App) {
    cx.default_global::<Panes>().bounds.insert(node, bounds);
}

fn bounds(node: NodeId, cx: &App) -> Option<Bounds<Pixels>> {
    cx.try_global::<Panes>()?.bounds.get(&node).copied()
}

/// Puts `doc` in front of its half; the keyboard stays where it is.
pub(super) fn bring(a: &mut DockArea, doc: Doc, w: &mut Window, cx: &mut Context<DockArea>) {
    let held = super::docs(a).into_iter();
    let mut held = held.filter(|(_, tab)| tab.read(cx).doc == doc);
    let id = held.next().map(|(id, _)| id);
    let tree = a.layout(DockPlacement::Center);
    if let Some((node, id)) = id.and_then(|id| Some((tree?.find_panel_node(id)?, id))) {
        select(a, node, id, false, w, cx);
    } else if let Some(kind) = super::doc_kind(doc.kind(), cx) {
        show_doc(a, doc, kind, Open::Keep, None, w, cx);
    }
}

/// Puts the tools every mission's panel has first in its strip; the tab in front stays.
pub(super) fn add_pinned(
    a: &mut DockArea,
    pinned: Vec<Doc>,
    w: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let shown = groups(a).first().and_then(|g| g.1.get(g.2).copied());
    for (ix, doc) in pinned.into_iter().enumerate() {
        let held = super::docs(a).iter().any(|(_, t)| t.read(cx).doc == doc);
        let Some(kind) = super::doc_kind(doc.kind(), cx).filter(|_| !held) else {
            continue;
        };
        let tab = DocTab::new(doc, kind, Open::Keep, cx);
        let id = tab.panel_id(cx);
        a.add_panel(tab, DockPlacement::Center, None, w, cx);
        if let Some((node, ..)) = groups(a).into_iter().next() {
            let target = InsertTarget::Tabs {
                node,
                ix: Some(ix),
                activate: false,
            };
            a.move_panel(id, target, w, cx);
        }
    }
    let first = groups(a).first().and_then(|g| g.1.first().copied());
    if let Some(id) = shown.or(first) {
        a.select_panel(id, w, cx);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Open {
    Preview,
    Keep,
    Archived,
}

impl Open {
    pub(super) fn live(keep: bool) -> Self {
        if keep { Self::Keep } else { Self::Preview }
    }
}

pub(super) fn show_doc(
    a: &mut DockArea,
    doc: Doc,
    kind: Rc<dyn DocKind>,
    open: Open,
    target: Option<NodeId>,
    w: &mut Window,
    cx: &mut Context<DockArea>,
) -> Option<Entity<DocTab>> {
    let keep = open != Open::Preview;
    let archived = open == Open::Archived;
    let node = target
        .filter(|node| {
            a.layout(DockPlacement::Center)
                .is_some_and(|t| t.find_node(*node).is_some())
        })
        .or_else(|| focused(a, cx));
    let tabs: Vec<_> = super::docs(a)
        .into_iter()
        .filter(|(_, tab)| {
            super::tabs::mine(tab.read(cx), cx) && tab.read(cx).archived() == archived
        })
        .collect();
    let in_pane = |id| {
        a.layout(DockPlacement::Center)
            .and_then(|t| t.find_panel_node(id))
            == node
    };
    let matching = tabs.iter().find(|(id, tab)| {
        (archived || !kind.preview() || in_pane(*id)) && kind.same(&tab.read(cx).doc, &doc)
    });
    let preview = tabs.iter().find(|(id, tab)| {
        let t = tab.read(cx);
        in_pane(*id)
            && (t.doc == Doc::NewTab || (!keep && kind.preview() && !t.keep && !t.unsaved(cx)))
    });
    let id = if let Some((id, tab)) = matching.or(preview) {
        tab.update(cx, |t, cx| {
            t.set_doc(doc, kind.clone(), w, cx);
            if keep || !kind.preview() {
                t.keep(cx);
            } else if matching.is_none() {
                t.preview(cx);
            }
        });
        *id
    } else {
        let tab = DocTab::new(doc, kind.clone(), open, cx);
        let id = tab.panel_id(cx);
        a.add_panel(tab, DockPlacement::Center, None, w, cx);
        if let Some(node) = node {
            a.move_panel(
                id,
                InsertTarget::Tabs {
                    node,
                    ix: None,
                    activate: true,
                },
                w,
                cx,
            );
        }
        id
    };
    if let Some(node) = a
        .layout(DockPlacement::Center)
        .and_then(|tree| tree.find_panel_node(id))
    {
        select(a, node, id, keep || !kind.preview(), w, cx);
        if let Some(tab) = a.panel(id).and_then(|p| p.view().downcast::<DocTab>().ok()) {
            remember(tab.read(cx).doc.clone(), node, cx);
        }
    }
    cx.emit(gpui_kit::base::dock::DockEvent::LayoutChanged);
    a.panel(id)?.view().downcast().ok()
}

fn remember(doc: Doc, node: NodeId, cx: &mut App) {
    let key = super::layout_key(cx);
    let visits = cx.default_global::<Panes>().history.entry(key).or_default();
    visits.retain(|(d, _)| *d != doc);
    visits.push((doc, node));
    if visits.len() > 100 {
        visits.remove(0);
    }
}

pub(super) fn open_history(a: &mut DockArea, doc: Doc, w: &mut Window, cx: &mut Context<DockArea>) {
    let Some(kind) = super::doc_kind(doc.kind(), cx) else {
        return;
    };
    let at = cx
        .try_global::<Panes>()
        .and_then(|p| p.history.get(&super::layout_key(cx)))
        .and_then(|visits| {
            visits
                .iter()
                .rfind(|(d, _)| *d == doc)
                .or_else(|| {
                    visits
                        .iter()
                        .rfind(|(d, _)| d.kind() == doc.kind() && kind.same(d, &doc))
                })
                .map(|(_, node)| *node)
        });
    show_doc(a, doc, kind, Open::Preview, at, w, cx);
}

/// Whether half of `node` is still a tool one can use.
fn fits(node: NodeId, cx: &App) -> bool {
    bounds(node, cx).is_none_or(|b| b.size.height > PANEL_MIN_SIZE * 2.)
}

/// Whether a tab dropped on an edge of `node` splits the panel.
pub(super) fn splits(a: &DockArea, node: NodeId, cx: &App) -> bool {
    groups(a).len() < 2 && fits(node, cx)
}

/// `fits`, and says so when it does not.
fn room(node: NodeId, cx: &mut App) -> bool {
    let fits = fits(node, cx);
    if !fits {
        kernel::activity::say("The window is too low for a second tool", false, cx);
    }
    fits
}

pub(super) fn step_tab(by: isize, w: &mut Window, cx: &mut App) {
    let (tabs, at) = super::tabs_at_hand(w, cx);
    if tabs.len() > 1 {
        let at = (at as isize + by).rem_euclid(tabs.len() as isize) as usize;
        super::select_tab(tabs[at].0, w, cx);
    }
}

/// The chat, the terminal strip, the panel and its lower half, in turn.
fn next(by: isize, w: &mut Window, cx: &mut App) {
    let Some(area) = super::current_area(cx) else {
        return;
    };
    let a = area.read(cx);
    let cols = super::place::shown(cx);
    let chat = usize::from(cols.chat && super::chat(cx).is_some());
    let term = usize::from(super::terminal_open(cx));
    let halves = if cols.panel.is_some() {
        groups(a).len()
    } else {
        0
    };
    let total = chat + term + halves;
    if total == 0 {
        return;
    }
    let at = if term > 0 && super::terminals::focused(cx) {
        chat
    } else if chat > 0 && super::chat_focused(cx) {
        0
    } else if halves > 0 {
        chat + term + focus_index(a, cx)
    } else {
        0
    };
    let to = (at as isize + by).rem_euclid(total as isize) as usize;
    if to < chat {
        super::focus_chat(w, cx);
    } else if to < chat + term {
        super::focus_terminal(w, cx);
    } else {
        focus_half(to - chat - term, w, cx);
    }
}

pub(super) fn focus_half(at: usize, w: &mut Window, cx: &mut App) {
    if super::place(cx).hidden && super::place::shown(cx).panel.is_none() {
        return;
    }
    super::with(cx, |a, cx| {
        if let Some((node, tabs, ix)) = groups(a).get(at)
            && let Some(id) = tabs.get(*ix)
        {
            focus(a, *node, *id, w, cx);
        }
    });
}

pub(super) fn focused_tabs(a: &DockArea, cx: &App) -> (Vec<(PanelId, String)>, usize) {
    let Some((_, tabs, active)) = groups(a).into_iter().find(|g| is_focused(a, g.0, cx)) else {
        return (Vec::new(), 0);
    };
    let selected = tabs.get(active).copied();
    let tabs: Vec<_> = tabs
        .into_iter()
        .filter_map(|id| {
            let title = match a.panel(id)?.view().downcast::<DocTab>() {
                Ok(tab) => tab.read(cx).title(cx),
                Err(view) => view.downcast::<super::Missing>().ok()?.read(cx).title(),
            };
            Some((id, title.to_string()))
        })
        .collect();
    let active = tabs
        .iter()
        .position(|(id, _)| Some(*id) == selected)
        .unwrap_or_default();
    (tabs, active)
}

/// Moves the tab in front one place along its strip.
fn shift_tab(by: isize, w: &mut Window, cx: &mut App) {
    if !crate::pages::is_open(crate::pages::MISSION, w, cx) {
        if crate::actions::on_file_tabs(w, cx) {
            super::file_tabs::shift(by, w, cx);
        }
        return;
    }
    if super::terminals::shift(by, w, cx) || super::file_tabs::shift(by, w, cx) {
        return;
    }
    super::with(cx, |a, cx| {
        let Some((node, tabs, ix)) = groups(a).into_iter().find(|g| is_focused(a, g.0, cx)) else {
            return;
        };
        let to = ix.checked_add_signed(by).filter(|to| *to < tabs.len());
        if let (Some(id), Some(ix)) = (tabs.get(ix), to) {
            let target = InsertTarget::Tabs {
                node,
                ix: Some(ix),
                activate: true,
            };
            a.move_panel(*id, target, w, cx);
        }
    });
}

#[derive(Clone)]
pub(super) struct Drag {
    pub id: PanelId,
    pub node: NodeId,
}

pub(super) fn zone(b: Bounds<Pixels>, at: Point<Pixels>) -> Option<Placement> {
    let p = at - b.origin;
    if p.y < b.size.height * 0.35 {
        Some(Placement::Top)
    } else if p.y > b.size.height * 0.65 {
        Some(Placement::Bottom)
    } else {
        None
    }
}

pub(super) fn drop_tab(
    drag: &Drag,
    node: NodeId,
    ix: Option<usize>,
    side: Option<Placement>,
    w: &mut Window,
    cx: &mut App,
) {
    super::with(cx, |a, cx| {
        let Some(tree) = a.layout(DockPlacement::Center) else {
            return;
        };
        let side = side.filter(|_| splits(a, node, cx));
        if tree.find_panel_node(drag.id) != Some(drag.node)
            || tree.find_node(node).is_none()
            || (drag.node == node && ix.is_none() && side.is_none())
        {
            return;
        }
        let target = match side {
            Some(placement) => InsertTarget::Split {
                node,
                placement,
                size: None,
            },
            None => InsertTarget::Tabs {
                node,
                ix,
                activate: true,
            },
        };
        keep(a, drag.id, cx);
        a.move_panel(drag.id, target, w, cx);
        finish_move(a, drag.id, w, cx);
    });
}

fn finish_move(a: &mut DockArea, id: PanelId, w: &mut Window, cx: &mut Context<DockArea>) {
    let pane = a
        .layout(DockPlacement::Center)
        .and_then(|t| t.find_panel_node(id));
    if let Some((_, tabs, _)) = groups(a).into_iter().find(|g| Some(g.0) == pane) {
        let placeholder = tabs
            .into_iter()
            .filter(|other| *other != id)
            .filter_map(|other| a.panel(other)?.view().downcast::<DocTab>().ok())
            .find(|other| other.read(cx).doc == Doc::NewTab);
        if let Some(placeholder) = placeholder {
            a.remove_panel(placeholder, w, cx);
        }
    }
    super::reveal(a, id, w, cx);
    if let Some(pane) = pane
        && let Some(tab) = a.panel(id).and_then(|p| p.view().downcast::<DocTab>().ok())
    {
        remember(tab.read(cx).doc.clone(), pane, cx);
    }
}

fn keep(a: &DockArea, id: PanelId, cx: &mut App) {
    if let Some(tab) = a.panel(id).and_then(|p| p.view().downcast::<DocTab>().ok()) {
        tab.update(cx, |tab, cx| tab.keep(cx));
    }
}

fn can_close_half(cx: &App) -> bool {
    super::can_hide_panel(cx)
        || super::current_area(cx).is_some_and(|a| groups(a.read(cx)).len() > 1)
}

pub(super) fn split_blocked(cx: &App) -> Option<&'static str> {
    let two = super::current_area(cx).is_some_and(|a| groups(a.read(cx)).len() >= 2);
    two.then_some("there are two already")
}

fn menu_items(menu: Menu, node: NodeId, cx: &App) -> Menu {
    let close = item("pane.close", "Close")
        .keys(crate::keymap::keys_for("pane.close", cx))
        .grey((!can_close_half(cx)).then_some("no chat to show instead"))
        .on_click(move |w, cx| close_half(Some(node), w, cx));
    [
        (
            "Second tool under this one",
            "pane.splitDown",
            split_blocked(cx),
        ),
        ("Over the whole window", "pane.maximize", None),
    ]
    .into_iter()
    .fold(menu, |menu, (title, id, blocked)| {
        let act = item(id, title).grey(blocked).on_click(move |w, cx| {
            click(node, w, cx);
            actions::dispatch(w, cx, id);
        });
        menu.item(act.keys(crate::keymap::keys_for(id, cx)))
    })
    .item(close)
}

/// What stands at the right of a half's tabs, under an id of its own.
fn at_strip(id: &'static str, node: NodeId, button: impl IntoElement) -> impl IntoElement {
    div()
        .id((id, node.as_u64() as usize))
        .flex_none()
        .child(button)
}

pub(super) fn pane_menu(node: NodeId) -> impl IntoElement {
    let button = icon_button("pane.menu", Icon::More, "This half");
    let items = move |cx: &mut App| menu_items(menu(), node, cx);
    at_strip("pane.menu", node, menu_button(button, items))
}

/// The tools that are not in the panel yet, each named as its tab.
fn tool_items(menu: Menu, target: hooks::PaneTarget, cx: &mut App) -> Menu {
    let held = super::current_area(cx).map_or(vec![], |area| super::docs(area.read(cx)));
    let is_held = |name: &str| {
        let doc = super::tool_doc(name, cx);
        held.iter()
            .any(|(_, tab)| Some(&tab.read(cx).doc) == doc.as_ref())
    };
    let mut tools: Vec<_> = crate::panel::tools(cx)
        .into_iter()
        .filter(|tool| !is_held(tool.name))
        .collect();
    tools.sort_by_key(|tool| tool.shelf);
    tools.into_iter().fold(menu, |menu, tool| {
        let open = item(tool.name, tool.title).on_click(move |w, cx| {
            target.focus(w, cx);
            super::open(tool.name, w, cx);
        });
        let keys = tool.action.map(|id| crate::keymap::keys_for(id, cx));
        let open = open.icon(tool.icon);
        menu.item(match keys.filter(|keys| !keys.is_empty()) {
            Some(keys) => open.keys(keys),
            None => open,
        })
    })
}

pub(super) fn new_menu(node: NodeId) -> impl IntoElement {
    let button = icon_button("pane.new", Icon::Plus, "Add a tool");
    let items = move |cx: &mut App| {
        let tools = hooks::build_new_tab_menu(menu(), node, cx);
        menu_items(tools.line(), node, cx)
    };
    at_strip("pane.new", node, menu_button(button, items))
}

type Run = fn(&mut Window, &mut App);

const ACTIONS: [(&str, Run); 15] = [
    ("pane.splitDown", |w, cx| split(w, cx)),
    ("pane.next", |w, cx| next(1, w, cx)),
    ("pane.prev", |w, cx| next(-1, w, cx)),
    ("pane.focusLeft", |w, cx| {
        if super::chat(cx).is_some() {
            super::to_chat(w, cx);
        }
    }),
    ("pane.focusRight", |w, cx| focus_half(0, w, cx)),
    ("pane.focusUp", |w, cx| focus_half(0, w, cx)),
    ("pane.focusDown", |w, cx| focus_half(1, w, cx)),
    ("tab.moveLeft", |w, cx| shift_tab(-1, w, cx)),
    ("tab.moveRight", |w, cx| shift_tab(1, w, cx)),
    ("pane.maximize", |w, cx| {
        super::toggle_fill(super::Fill::Window, w, cx)
    }),
    ("tab.close", close),
    ("pane.resizeLeft", |w, cx| super::widen(1., w, cx)),
    ("pane.resizeRight", |w, cx| super::widen(-1., w, cx)),
    ("pane.resizeUp", |w, cx| {
        adjust_split(Some(-40.), w, cx);
    }),
    ("pane.resizeDown", |w, cx| {
        adjust_split(Some(40.), w, cx);
    }),
];

pub(super) fn register(cx: &mut App) -> Vec<Registration> {
    super::register_doc(cx, "new-tab", EmptyDoc);
    hooks::register_new_tab(cx, "dock.tools", 20, tool_items);
    let mut all: Vec<_> = ACTIONS
        .into_iter()
        .map(|(id, run)| actions::register(cx, id, run))
        .collect();
    all.push(actions::register_when(
        cx,
        "pane.close",
        can_close_half,
        |w, cx| close_half(None, w, cx),
    ));
    all
}

struct EmptyDoc;

impl DocKind for EmptyDoc {
    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|_| EmptyPane).into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        format!("doc.{}", doc.kind()).into()
    }
    fn title(&self, _: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        "New tab".into()
    }
}

struct EmptyPane;
impl Render for EmptyPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(kit::tokens::space::SM)
            .child(kit::basis::small("Open something here").dim())
            .child(super::skin::hints(cx))
    }
}
