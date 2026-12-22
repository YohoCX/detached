use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::Placement;
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::dock::{
    DockArea, DockPlacement, InsertTarget, NodeId, PaneNode, PaneRef, PanelId, PanelView,
};
use gpui_kit::{
    AnyView, App, AppContext, Bounds, Context, Entity, Global, IntoElement, ParentElement, Pixels,
    Point, PromptLevel, Render, SharedString, Styled, Window, div, px,
};
use kernel::{doc::Doc, workspace::Workspace};
use ui::{self, DrawnMenu, theme};

use super::{DocKind, DocTab, hooks};
use crate::actions::{self, Group, Registration};

mod split;

pub(super) use split::{adjust_split, open_beside, stack};
use split::{other_half, split};

#[derive(Default)]
struct Panes {
    focus: HashMap<String, NodeId>,
    bounds: HashMap<NodeId, Bounds<Pixels>>,
    asking: bool,
    history: HashMap<String, Vec<(Doc, NodeId)>>,
}

impl Global for Panes {}

pub(super) fn reset_asking(cx: &mut App) {
    if cx.try_global::<Panes>().is_some() {
        cx.global_mut::<Panes>().asking = false;
    }
}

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
    if area.zoomed_group().is_some_and(|n| n != node) {
        area.set_zoomed_out(w, cx);
    }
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

/// Whether half of `node` is still a tool one can use; says so when it is not.
fn room(node: NodeId, cx: &mut App) -> bool {
    let fits = bounds(node, cx).is_none_or(|b| b.size.height >= px(321.));
    if !fits {
        kernel::activity::say("The window is too low for a second tool", false, cx);
    }
    fits
}

pub(super) fn step_tab(by: isize, w: &mut Window, cx: &mut App) {
    if super::file_tabs::step(by, w, cx) {
        return;
    }
    super::with(cx, |a, cx| {
        if let Some((node, tabs, ix)) = groups(a).into_iter().find(|g| is_focused(a, g.0, cx))
            && !tabs.is_empty()
        {
            let at = (ix as isize + by).rem_euclid(tabs.len() as isize) as usize;
            focus(a, node, tabs[at], w, cx);
        }
    });
}

/// The chat, the panel and its lower half, in turn.
fn next(by: isize, w: &mut Window, cx: &mut App) {
    let Some(area) = super::current_area(cx) else {
        return;
    };
    let a = area.read(cx);
    let halves = groups(a);
    let chat = usize::from(super::chat(cx).is_some());
    let at = if super::chat_focused(cx) {
        0
    } else {
        chat + focus_index(a, cx)
    };
    let to = (at as isize + by).rem_euclid((chat + halves.len()).max(1) as isize) as usize;
    if to < chat {
        super::focus_chat(w, cx);
    } else {
        focus_half(to - chat, w, cx);
    }
}

pub(super) fn focus_half(at: usize, w: &mut Window, cx: &mut App) {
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
        if tree.find_panel_node(drag.id) != Some(drag.node)
            || tree.find_node(node).is_none()
            || (drag.node == node && ix.is_none() && side.is_none())
        {
            return;
        }
        let target = if let Some(side) = side.filter(|_| groups(a).len() < 2) {
            if !room(node, cx) {
                return;
            }
            InsertTarget::Split {
                node,
                placement: side,
                size: None,
            }
        } else {
            InsertTarget::Tabs {
                node,
                ix,
                activate: true,
            }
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

pub(super) fn confirm_close(
    area: gpui_kit::Entity<DockArea>,
    ids: Vec<PanelId>,
    pane: Option<NodeId>,
    w: &mut Window,
    cx: &mut App,
) {
    let tabs: Vec<_> = super::all_tabs(cx)
        .into_iter()
        .filter(|tab| ids.contains(&tab.panel_id(cx)))
        .collect();
    let held = tabs.clone();
    let busy: Vec<_> = tabs.iter().filter_map(|t| t.read(cx).running(cx)).collect();
    let changed: Vec<_> = tabs
        .into_iter()
        .filter(|t| t.read(cx).unsaved(cx))
        .collect();
    let close = move |w: &mut Window, cx: &mut App| {
        for tab in held {
            _ = super::chats::remove(&tab, w, cx) || super::file_tabs::remove(&tab, w, cx);
        }
        area.update(cx, |a, cx| {
            if let Some(pane) = pane {
                let all = groups(a);
                let Some((other, ..)) = other_half(a, pane) else {
                    return;
                };
                let tabs = all.into_iter().filter(|g| g.0 == pane).flat_map(|g| g.1);
                let pinned: Vec<_> = tabs
                    .filter(|id| a.panel(*id).is_some_and(|p| !p.closable(cx)))
                    .collect();
                for id in pinned {
                    let target = InsertTarget::Tabs {
                        node: other,
                        ix: None,
                        activate: false,
                    };
                    a.move_panel(id, target, w, cx);
                }
            }
            for id in ids {
                if let Some(panel) = a.panel(id).filter(|p| p.closable(cx)) {
                    let view = panel.view();
                    match view.downcast::<DocTab>() {
                        Ok(tab) => a.remove_panel(tab, w, cx),
                        Err(view) => {
                            if let Ok(missing) = view.downcast::<super::Missing>() {
                                a.remove_panel(missing, w, cx);
                            }
                        }
                    }
                }
            }
        });
        if super::current_area(cx).as_ref() == Some(&area)
            && Workspace::get(cx).session_tab_only()
            && area
                .read(cx)
                .layout(DockPlacement::Center)
                .is_none_or(|tree| tree.panels().next().is_none())
        {
            Workspace::global(cx).update(cx, |w, cx| {
                w.switch_session(detached_core::sessions::MAIN, cx);
            });
        }
    };
    let stop = move |w: &mut Window, cx: &mut App| {
        if busy.is_empty() {
            return close(w, cx);
        }
        let title = if pane.is_some() {
            "Close pane and stop its running work?"
        } else {
            "Close tab and stop its running work?"
        };
        let prompt = w.prompt(
            PromptLevel::Warning,
            title,
            Some(&busy.join("\n")),
            &["Close", "Cancel"],
            cx,
        );
        crate::spawn_window(w, cx, async move |cx| {
            if matches!(prompt.await, Ok(0)) {
                let _ = cx.update(close);
            }
        })
        .detach();
    };
    confirm_unsaved(changed, |_, w, cx| stop(w, cx), w, cx);
}

pub(super) fn confirm_live(
    live: Vec<String>,
    title: &str,
    buttons: &[&str],
    then: impl FnOnce(usize, &mut Window, &mut App) + 'static,
    w: &mut Window,
    cx: &mut App,
) {
    if live.is_empty() {
        return then(0, w, cx);
    }
    if cx.default_global::<Panes>().asking {
        return;
    }
    cx.default_global::<Panes>().asking = true;
    let cancel = buttons.len() - 1;
    let prompt = w.prompt(
        PromptLevel::Warning,
        title,
        Some(&live.join("\n")),
        buttons,
        cx,
    );
    crate::spawn_window(w, cx, async move |cx| {
        let choice = prompt.await;
        let _ = cx.update(|w, cx| {
            cx.default_global::<Panes>().asking = false;
            if let Ok(i) = choice
                && i < cancel
            {
                then(i, w, cx);
            }
        });
    })
    .detach();
}

/// Asks to save or discard the changes of `tabs`, then runs `then(discarded)`;
/// Cancel or a failed save stops.
pub(super) fn confirm_unsaved(
    tabs: Vec<gpui_kit::Entity<DocTab>>,
    then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    w: &mut Window,
    cx: &mut App,
) {
    if tabs.is_empty() {
        return then(false, w, cx);
    }
    if cx.default_global::<Panes>().asking {
        return;
    }
    cx.default_global::<Panes>().asking = true;
    let destinations: Vec<_> = tabs
        .iter()
        .map(|tab| {
            let tab = tab.read(cx);
            let path = match &tab.doc {
                Doc::File(loc) => loc.path.as_str(),
                Doc::Loose(path) => path.as_str(),
                _ => "",
            };
            let repo = tab.doc.repo().unwrap_or_default();
            (tab.title(cx), path, repo)
        })
        .collect();
    let names: Vec<_> = destinations
        .iter()
        .enumerate()
        .map(|(i, (name, path, repo))| {
            let similar: Vec<_> = destinations
                .iter()
                .enumerate()
                .filter(|(j, (other, _, _))| *j != i && other == name)
                .map(|(_, (_, path, repo))| (*path, *repo))
                .collect();
            if similar.is_empty() || path.is_empty() {
                return name.to_string();
            }
            let parts: Vec<_> = path.split('/').collect();
            let suffix = (0..parts.len())
                .rev()
                .map(|i| parts[i..].join("/"))
                .find(|suffix| {
                    similar.iter().all(|(other, same_repo)| {
                        repo != same_repo || !std::path::Path::new(other).ends_with(suffix)
                    })
                })
                .unwrap_or_else(|| path.to_string());
            if repo.is_empty() {
                suffix
            } else {
                let basename = crate::util::folder_name(repo);
                let label = if similar
                    .iter()
                    .any(|(_, other)| other != repo && crate::util::folder_name(other) == basename)
                {
                    *repo
                } else {
                    basename
                };
                format!("{label} · {suffix}")
            }
        })
        .collect();
    let discard = match tabs.len() {
        1 => "Discard".into(),
        count => format!("Discard {count} files"),
    };
    let prompt = w.prompt(
        PromptLevel::Warning,
        "Save changes before closing?",
        Some(&names.join(
            "
",
        )),
        &["Save", &discard, "Cancel"],
        cx,
    );
    crate::spawn_window(w, cx, async move |cx| match prompt.await {
        Ok(0) => {
            let save = |w: &mut Window, cx: &mut App| {
                let saves = tabs.iter().map(|t| t.update(cx, |t, cx| t.save(w, cx)));
                saves.collect::<Vec<_>>()
            };
            let saves = cx.update(save).unwrap_or_default();
            let ok = futures::future::join_all(saves)
                .await
                .into_iter()
                .all(|ok| ok);
            let _ = cx.update(|w, cx| {
                cx.default_global::<Panes>().asking = false;
                if ok {
                    then(false, w, cx);
                }
            });
        }
        Ok(1) => {
            let _ = cx.update(|w, cx| {
                cx.default_global::<Panes>().asking = false;
                then(true, w, cx);
            });
        }
        _ => {
            let _ = cx.update(|_, cx| cx.default_global::<Panes>().asking = false);
        }
    })
    .detach();
}

pub(super) fn close_panels(ids: Vec<PanelId>, w: &mut Window, cx: &mut App) {
    if !ids.is_empty()
        && let Some(area) = super::current_area(cx)
    {
        confirm_close(area, ids, None, w, cx);
    }
}

fn close(w: &mut Window, cx: &mut App) {
    if let Some(tab) = super::focused_tab(cx) {
        super::close_doc(tab, w, cx);
    }
}

/// Closes the panel's lower half; the panel itself when it has one.
fn close_half(w: &mut Window, cx: &mut App) {
    let Some(area) = super::current_area(cx) else {
        return;
    };
    match groups(area.read(cx)).as_slice() {
        [_, (node, tabs, _)] => confirm_close(area, tabs.clone(), Some(*node), w, cx),
        _ => super::hide_panel(w, cx),
    }
}

pub(super) fn menu_items(menu: DrawnMenu, node: NodeId, cx: &App) -> DrawnMenu {
    [
        ("Second tool under this one", "pane.splitDown"),
        ("Over the whole window", "pane.maximize"),
        ("Close", "pane.close"),
    ]
    .into_iter()
    .fold(menu, |menu, (title, id)| {
        menu.item(title, move |w, cx| {
            click(node, w, cx);
            actions::dispatch(w, cx, id);
        })
        .hint_text(crate::keymap::chord_for(id, cx))
    })
}

pub(super) fn menu(node: NodeId, w: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let trigger = ui::titled(
        ui::icon_button("pane.menu", ui::Icon::PanelRight, cx)
            .h(theme::segment::height())
            .min_w(theme::segment::height())
            .px(ui::space::XS),
        "Pane actions",
    )
    .test_support();
    menu_items(DrawnMenu::default(), node, cx).button(
        ("pane.menu", node.as_u64() as usize),
        trigger,
        w,
        cx,
    )
}

type OpenCheckout = fn(String, &mut Window, &mut App);

pub(super) fn choose_for_pane(
    node: NodeId,
    title: &'static str,
    writable: bool,
    open: OpenCheckout,
    w: &mut Window,
    cx: &mut App,
) {
    let layout = super::layout_key(cx);
    let run = move |repo, w: &mut Window, cx: &mut App| {
        if super::layout_key(cx) == layout
            && super::current_area(cx).is_some_and(|area| {
                area.read(cx)
                    .layout(DockPlacement::Center)
                    .is_some_and(|tree| tree.find_node(node).is_some())
            })
        {
            click(node, w, cx);
            open(repo, w, cx);
        }
    };
    hooks::choose_checkout(title, writable, Box::new(run), w, cx);
}

fn repo_doc_items(mut menu: DrawnMenu, target: hooks::PaneTarget, cx: &App) -> DrawnMenu {
    if Workspace::get(cx).session_repos().is_empty() {
        return menu;
    }
    let actions: [(_, _, OpenCheckout); 2] = [
        ("Log", "Choose checkout for log", |repo, w, cx| {
            super::open_doc(Doc::Log { repo }, true, w, cx);
        }),
        (
            "Processes",
            "Choose checkout for processes",
            |repo, w, cx| {
                super::open_doc(Doc::Process { repo }, true, w, cx);
            },
        ),
    ];
    for (label, title, open) in actions {
        menu = menu.item(label, move |w, cx| {
            target.choose_checkout(title, false, open, w, cx);
        });
    }
    menu
}

pub(super) fn new_menu(node: NodeId, w: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let open = move |menu: DrawnMenu, label: &'static str, name: &'static str| {
        menu.item(label, move |w, cx| {
            click(node, w, cx);
            super::open(name, w, cx);
        })
    };
    let run = move |menu: DrawnMenu, label: &'static str, action: &'static str| {
        menu.item(label, move |w, cx| {
            click(node, w, cx);
            actions::dispatch(w, cx, action);
        })
    };
    let mut menu = hooks::build_new_tab_menu(DrawnMenu::default(), node, cx).section("Review");
    menu = open(menu, "Council", "council");
    menu = open(menu, "Compare changes", "changes");
    menu = open(menu, "Merge requests", "mrs");
    menu = run(menu, "Create merge request…", "mr.create");
    menu = open(menu, "Pipelines", "pipelines").section("Browse");
    menu = run(menu, "Find in session", "find.inFiles");
    menu = open(menu, "Project", "project");
    menu = open(menu, "Docs", "docs");
    menu = run(menu, "Repositories", "panel.repositories");
    menu = menu_items(open(menu, "Events", "events").separator(), node, cx);
    let trigger = ui::titled(
        ui::icon_button("pane.new", ui::Icon::Plus, cx)
            .h(theme::segment::height())
            .min_w(theme::segment::height())
            .px(ui::space::XS),
        "New tab",
    )
    .test_support();
    menu.button(("pane.new", node.as_u64() as usize), trigger, w, cx)
}

type Run = fn(&mut Window, &mut App);

const ACTIONS: [(&str, &str, Run); 16] = [
    ("pane.splitDown", "Second Tool Under This One", |w, cx| {
        split(w, cx)
    }),
    ("pane.next", "Next Part of the Page", |w, cx| next(1, w, cx)),
    ("pane.prev", "Previous Part of the Page", |w, cx| {
        next(-1, w, cx)
    }),
    ("pane.focusLeft", "Focus the Chat", |w, cx| {
        super::focus_chat(w, cx);
    }),
    ("pane.focusRight", "Focus the Panel", |w, cx| {
        focus_half(0, w, cx)
    }),
    ("pane.focusUp", "Focus the Panel's Upper Half", |w, cx| {
        focus_half(0, w, cx)
    }),
    ("pane.focusDown", "Focus the Panel's Lower Half", |w, cx| {
        focus_half(1, w, cx)
    }),
    ("tab.moveLeft", "Move Tab Left", |w, cx| {
        shift_tab(-1, w, cx)
    }),
    ("tab.moveRight", "Move Tab Right", |w, cx| {
        shift_tab(1, w, cx)
    }),
    ("pane.maximize", "Panel Over the Whole Window", |w, cx| {
        super::toggle_fill(super::Fill::Window, w, cx)
    }),
    (
        "pane.close",
        "Close the Lower Half or the Panel",
        close_half,
    ),
    ("tab.close", "Close Tab", close),
    ("pane.resizeLeft", "Wider Panel", |w, cx| {
        super::widen(1., w, cx)
    }),
    ("pane.resizeRight", "Narrower Panel", |w, cx| {
        super::widen(-1., w, cx)
    }),
    ("pane.resizeUp", "Higher Lower Half", |w, cx| {
        adjust_split(Some(-40.), w, cx);
    }),
    ("pane.resizeDown", "Shorter Lower Half", |w, cx| {
        adjust_split(Some(40.), w, cx);
    }),
];

pub(super) fn register(cx: &mut App) -> Vec<Registration> {
    super::register_doc(cx, "new-tab", EmptyDoc);
    hooks::register_new_tab(cx, "dock.repo-docs", 50, repo_doc_items);
    let register = |(id, title, run)| actions::register(cx, id, title, Group::View, run);
    ACTIONS.into_iter().map(register).collect()
}

struct EmptyDoc;

impl DocKind for EmptyDoc {
    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|_| EmptyPane).into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        format!("doc.{}", doc.kind()).into()
    }
    fn category(&self, _: &Doc) -> &'static str {
        "code"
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
            .child(
                div()
                    .text_color(theme(cx).muted)
                    .child("Open something here"),
            )
            .child(super::skin::hints(cx))
    }
}
