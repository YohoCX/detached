//! Opens a document in a pane beside or below the focused one.

use gpui_kit::base::Placement;
use gpui_kit::base::dock::{DockPlacement, InsertTarget, PanelView};
use gpui_kit::{App, Window};
use kernel::doc::Doc;

use super::{Open, adjacent, focused, groups, room, select, show_doc};
use crate::dock::{self, DocTab, hooks};

pub(super) fn split(
    side: Placement,
    doc: Option<Doc>,
    keyboard: bool,
    w: &mut Window,
    cx: &mut App,
) {
    hooks::enter_session(w, cx);
    dock::with(cx, |a, cx| {
        let Some(node) = focused(a, cx) else { return };
        if !room(a, node, side, w, cx) {
            return;
        }
        a.set_zoomed_out(w, cx);
        let shown = groups(a)
            .into_iter()
            .find(|g| g.0 == node)
            .and_then(|(_, tabs, ix)| tabs.get(ix).copied());
        let current = shown
            .and_then(|id| a.panel(id))
            .and_then(|p| p.view().downcast::<DocTab>().ok())
            .and_then(|tab| {
                let tab = tab.read(cx);
                matches!(tab.doc, Doc::File(_) | Doc::Diff(_)).then(|| {
                    let open = if tab.archived() {
                        Open::Archived
                    } else {
                        Open::Keep
                    };
                    (tab.doc.clone(), open)
                })
            });
        let (doc, open) = doc
            .map(|doc| (doc, Open::live(keyboard)))
            .or(current)
            .unwrap_or((Doc::NewTab, Open::Keep));
        let Some(kind) = dock::doc_kind(doc.kind(), cx) else {
            return;
        };
        let tab = DocTab::new(doc, kind, open, cx);
        let id = tab.panel_id(cx);
        a.add_panel(tab, DockPlacement::Center, None, w, cx);
        a.move_panel(
            id,
            InsertTarget::Split {
                node,
                placement: side,
                size: None,
            },
            w,
            cx,
        );
        // The new tab passed through this group and left a neighbor active.
        if let Some(shown) = shown {
            a.select_panel(shown, w, cx);
        }
        if let Some(at) = a
            .layout(DockPlacement::Center)
            .and_then(|t| t.find_panel_node(id))
        {
            select(a, at, id, keyboard, w, cx);
        }
    });
}

pub(in crate::dock) fn terminal_below(cwd: String, w: &mut Window, cx: &mut App) {
    let area = dock::area(w, cx);
    let existing = dock::docs(area.read(cx)).into_iter().find(|(_, tab)| {
        let tab = tab.read(cx);
        dock::tabs::mine(tab, cx)
            && matches!(&tab.doc, Doc::Terminal { cwd: path, .. } if *path == cwd)
    });
    if let Some((id, _)) = existing {
        return area.update(cx, |a, cx| dock::reveal(a, id, w, cx));
    }
    if kernel::pty::Ptys::get(cx).broker_available() {
        hooks::open_local_below(cwd, w, cx);
    } else {
        show_terminal_below(Doc::terminal(0, cwd), w, cx);
    }
}

pub(in crate::dock) fn show_terminal_below(doc: Doc, w: &mut Window, cx: &mut App) {
    split(Placement::Bottom, Some(doc), true, w, cx);
}

pub(in crate::dock) fn open_beside(
    doc: Doc,
    split_if_alone: Option<Placement>,
    keep: bool,
    w: &mut Window,
    cx: &mut App,
) {
    let Some(area) = dock::current_area(cx) else {
        return;
    };
    let a = area.read(cx);
    let source = groups(a)
        .into_iter()
        .find(|(_, tabs, active)| {
            tabs.get(*active)
                .and_then(|id| a.panel(*id))
                .is_some_and(|p| p.focus_handle(cx).contains_focused(w, cx))
        })
        .map(|g| g.0)
        .or_else(|| focused(a, cx));
    let other = adjacent(area.read(cx), source, cx);
    if other.is_none()
        && let Some(side) = split_if_alone
    {
        return split(side, Some(doc), keep, w, cx);
    }
    if let Some(kind) = dock::doc_kind(doc.kind(), cx) {
        area.update(cx, |a, cx| {
            show_doc(a, doc, kind, Open::live(keep), other, w, cx);
        });
    }
}
