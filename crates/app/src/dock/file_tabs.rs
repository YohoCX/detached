//! The files open in a session, beside the tree of the tool that has them.

use gpui_kit::base::dock::PanelView;
use gpui_kit::{App, Entity, Focusable, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::held::{self, Held};
use super::{DocTab, Layouts, doc_kind, hooks, layout_key, panes, tool_doc};

const TOOL: &str = "project";

pub(super) fn is_file(doc: &Doc) -> bool {
    matches!(doc, Doc::File(_) | Doc::Loose(_))
}

pub(super) fn is_tool(doc: &Doc) -> bool {
    matches!(doc, Doc::Tool { name, .. } if name == TOOL)
}

fn current(cx: &App) -> Option<&Held> {
    cx.try_global::<Layouts>()?.files.get(&layout_key(cx))
}

/// The open files of the current session and which of them is in sight.
pub(crate) fn files(cx: &App) -> (Vec<Entity<DocTab>>, usize) {
    current(cx).map_or_else(Default::default, |held| {
        let last = held.tabs.len().saturating_sub(1);
        (held.tabs.clone(), held.shown.min(last))
    })
}

/// The file in sight.
pub(crate) fn file(cx: &App) -> Option<Entity<DocTab>> {
    current(cx)?.shown().cloned()
}

/// Opens it where the files are: on the page in sight when that shows them, else in the panel.
pub(super) fn open(
    doc: Doc,
    keep: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<DocTab>> {
    if hooks::on_file_page(&doc, window, cx) {
        super::area(window, cx);
    } else {
        hooks::enter_session(window, cx);
        let area = super::area(window, cx);
        if super::place(cx).hidden {
            super::set_place(|place| place.hidden = false, window, cx);
        }
        let tool = tool_doc(TOOL, cx)?;
        area.update(cx, |a, cx| panes::bring(a, tool, window, cx));
    }
    let tab = show(doc, keep, window, cx)?;
    if keep {
        focus_file(window, cx);
    }
    Some(tab)
}

/// Its tab when it is open, else the one that only looks, else a new one.
fn show(doc: Doc, keep: bool, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let kind = doc_kind(doc.kind(), cx)?;
    let (tabs, _) = files(cx);
    let same = |t: &Entity<DocTab>| {
        let old = &t.read(cx).doc;
        old.kind() == doc.kind() && kind.same(old, &doc)
    };
    let found = tabs.iter().position(same);
    let looks = |t: &Entity<DocTab>| {
        let t = t.read(cx);
        !keep && kind.preview() && t.doc.kind() == doc.kind() && !t.keep && !t.unsaved(cx)
    };
    let at = found.or_else(|| tabs.iter().position(looks));
    let at = match at {
        Some(at) => {
            tabs[at].update(cx, |t, cx| {
                t.set_doc(doc, kind.clone(), window, cx);
                if keep || !kind.preview() {
                    t.keep(cx);
                }
            });
            at
        }
        None => {
            let tab = DocTab::new(doc, kind, panes::Open::live(keep), cx);
            let key = layout_key(cx);
            let held = cx.global_mut::<Layouts>().files.entry(key).or_default();
            held.tabs.push(tab);
            held.tabs.len() - 1
        }
    };
    select(at, window, cx)
}

fn select(at: usize, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let key = layout_key(cx);
    cx.global_mut::<Layouts>().files.get_mut(&key)?.shown = at;
    super::chats::leave(cx);
    super::terminals::leave(cx);
    let tab = file(cx)?;
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
    Some(tab)
}

/// Brings an open file into sight with the keyboard in it.
pub(crate) fn select_file(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if let Some(at) = files(cx).0.iter().position(|t| t == tab) {
        select(at, window, cx);
        focus_file(window, cx);
    }
}

/// Moves the keyboard to the file in sight.
fn focus_file(window: &mut Window, cx: &mut App) {
    if let Some(tab) = file(cx) {
        window.focus(&tab.read(cx).focus_handle(cx), cx);
        tab.update(cx, |tab, cx| tab.take_focus(window, cx));
    }
}

/// Goes to a file next to the one in sight; false when the files do not have the keyboard.
pub(super) fn step(by: isize, window: &mut Window, cx: &mut App) -> bool {
    let (tabs, at) = files(cx);
    let shown = Workspace::get(cx).shown().is_some_and(is_file);
    if tabs.len() < 2 || !shown || super::chat_focused(cx) {
        return false;
    }
    let at = (at as isize + by).rem_euclid(tabs.len() as isize) as usize;
    select_file(&tabs[at], window, cx);
    true
}

pub(crate) fn close_other_files(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    let others = files(cx).0.into_iter().filter(|t| t != tab);
    let others = others.map(|t| t.panel_id(cx)).collect();
    panes::close_panels(others, window, cx);
}

/// Drops the tab when it is an open file; false when it is not.
pub(super) fn remove(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let Some(key) = held::remove(cx.global_mut::<Layouts>().files.iter_mut(), tab) else {
        return false;
    };
    let was_shown = Workspace::get(cx).shown() == Some(&tab.read(cx).doc);
    let focused = held::closed(tab, window, cx);
    super::persist_key(&key, cx);
    if key == layout_key(cx) {
        if was_shown && let Some(area) = super::current_area(cx) {
            panes::changed(&area, cx);
        }
        if focused {
            focus_file(window, cx);
        }
        window.refresh();
    }
    true
}
