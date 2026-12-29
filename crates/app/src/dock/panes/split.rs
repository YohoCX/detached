//! The panel's two halves, one under the other.

use gpui_kit::base::dock::{
    DockArea, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId, PanelView,
};
use gpui_kit::base::{PANEL_MIN_SIZE, Placement};
use gpui_kit::{App, Axis, Context, Entity, Window, px};
use kernel::doc::Doc;

use super::{Open, focused, groups, room, select, show_doc, tree};
use crate::dock::{self, DocTab, hooks, place};

/// A second tool under the first; the lower half gets the keys when there is one already.
pub(super) fn split(w: &mut Window, cx: &mut App) {
    hooks::enter_session(w, cx);
    place::uncover(w, cx);
    dock::with(cx, |a, cx| {
        let all = groups(a);
        if let [_, (node, tabs, ix)] = all.as_slice() {
            if let Some(id) = tabs.get(*ix) {
                select(a, *node, *id, true, w, cx);
            }
            return;
        }
        if let Some(kind) = dock::doc_kind("new-tab", cx) {
            let tab = DocTab::new(Doc::NewTab, kind, Open::Keep, cx);
            put_below(a, tab, true, w, cx);
        }
    });
}

/// Under the only half, which keeps its tab; false without room for two.
fn put_below(
    a: &mut DockArea,
    tab: Entity<DocTab>,
    focus: bool,
    w: &mut Window,
    cx: &mut Context<DockArea>,
) -> bool {
    let Some((node, tabs, ix)) = groups(a).into_iter().next().filter(|g| room(g.0, cx)) else {
        return false;
    };
    let id = tab.panel_id(cx);
    a.add_panel(tab, DockPlacement::Center, None, w, cx);
    let target = InsertTarget::Split {
        node,
        placement: Placement::Bottom,
        size: None,
    };
    a.move_panel(id, target, w, cx);
    // The new tab passed through the first half and left a neighbor active.
    if let Some(shown) = tabs.get(ix) {
        a.select_panel(*shown, w, cx);
    }
    let tree = a.layout(DockPlacement::Center);
    if let Some(at) = tree.and_then(|t| t.find_panel_node(id)) {
        select(a, at, id, focus, w, cx);
    }
    true
}

/// Opens it in the other half and makes one when there is room, so that its list stays in sight.
pub(crate) fn open_companion(doc: Doc, focus: bool, w: &mut Window, cx: &mut App) {
    hooks::enter_session(w, cx);
    place::uncover(w, cx);
    let area = dock::area(w, cx);
    let alone = groups(area.read(cx)).len() == 1;
    let kind = dock::doc_kind(doc.kind(), cx).filter(|_| alone);
    let split = kind.is_some_and(|kind| {
        let tab = DocTab::new(doc.clone(), kind, Open::live(focus), cx);
        area.update(cx, |a, cx| put_below(a, tab, focus, w, cx))
    });
    if !split {
        open_beside(doc, focus, w, cx);
    }
}

/// The half of the two that is not `node`.
pub(super) fn other_half(a: &DockArea, node: NodeId) -> Option<(NodeId, Vec<PanelId>, usize)> {
    groups(a).into_iter().find(|g| g.0 != node)
}

pub(in crate::dock) fn open_beside(doc: Doc, keep: bool, w: &mut Window, cx: &mut App) {
    let area = dock::area(w, cx);
    let a = area.read(cx);
    // A shown document marks its half without taking the keys, which stay in the list.
    let typed = groups(a).into_iter().find(|(_, tabs, ix)| {
        tabs.get(*ix)
            .and_then(|id| a.panel(*id))
            .is_some_and(|p| p.focus_handle(cx).contains_focused(w, cx))
    });
    let from = typed.map(|g| g.0).or_else(|| focused(a, cx));
    let other = from.and_then(|node| other_half(a, node));
    if let Some(kind) = dock::doc_kind(doc.kind(), cx) {
        area.update(cx, |a, cx| {
            let at = other.map(|g| g.0);
            show_doc(a, doc, kind, Open::live(keep), at, w, cx);
        });
    }
}

/// Brings a layout of free splits to at most two halves.
pub(in crate::dock) fn stack(a: &mut DockArea, w: &mut Window, cx: &mut Context<DockArea>) {
    let mut columns = false;
    if let Some(root) = tree(a) {
        root.walk(&mut |n| {
            columns |= matches!(n.kind(), PaneRef::Split { axis: Axis::Horizontal, children, .. }
                if children.len() > 1);
        });
    }
    let all = groups(a);
    let keep = if columns { 1 } else { 2 };
    let Some(&(node, ..)) = all.get(keep - 1) else {
        return;
    };
    for (_, tabs, _) in &all[keep..] {
        for id in tabs {
            let target = InsertTarget::Tabs {
                node,
                ix: None,
                activate: false,
            };
            a.move_panel(*id, target, w, cx);
        }
    }
}

/// Moves the line between the halves by `delta`, or to the middle.
pub(in crate::dock) fn adjust_split(delta: Option<f32>, w: &mut Window, cx: &mut App) -> bool {
    let mut moved = false;
    dock::with(cx, |a, cx| {
        let halves: Vec<_> = groups(a)
            .iter()
            .filter_map(|g| super::bounds(g.0, cx))
            .map(|b| b.size.height.as_f32())
            .collect();
        let (Some(root), &[upper, lower]) = (tree(a).map(|root| root.id()), halves.as_slice())
        else {
            return;
        };
        let whole = upper + lower;
        let least = PANEL_MIN_SIZE.as_f32();
        if whole < least * 2. {
            return;
        }
        let upper = delta.map_or(whole / 2., |by| upper + by);
        let upper = upper.clamp(least, whole - least);
        a.set_split_sizes(root, vec![px(upper), px(whole - upper)], w, cx);
        moved = true;
    });
    moved
}
