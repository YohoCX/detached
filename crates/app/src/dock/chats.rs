//! The chats of a mission, beside its panel: one is on screen, the others wait behind it.

use gpui_kit::{App, Entity, Focusable, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::held::{self, Held};
use super::{DocTab, Layouts, areas, doc_kind, docs, layout_key, panes};

fn current(cx: &App) -> Option<&Held> {
    cx.try_global::<Layouts>()?.chats.get(&layout_key(cx))
}

/// Every tab of every session: chats, files, terminals and panel tabs.
pub(super) fn all_tabs(cx: &App) -> Vec<Entity<DocTab>> {
    let held = cx.try_global::<Layouts>().into_iter();
    let held = held.flat_map(|l| {
        l.chats
            .values()
            .chain(l.files.values())
            .flat_map(|h| h.tabs.iter().cloned())
            .chain(l.terminals.values().flat_map(|s| s.tabs.iter().cloned()))
    });
    let panel = areas(cx).into_iter().flat_map(|a| docs(a.read(cx)));
    held.chain(panel.map(|(_, tab)| tab)).collect()
}

/// The chat on screen in the current session.
pub(crate) fn chat(cx: &App) -> Option<Entity<DocTab>> {
    current(cx)?.shown().cloned()
}

/// Whether another chat than the session's first is on screen.
pub(crate) fn beside_first(cx: &App) -> bool {
    current(cx).is_some_and(|c| c.shown > 0 && c.shown < c.tabs.len())
}

pub(crate) fn chat_focused(cx: &App) -> bool {
    current(cx).is_some_and(|c| c.focused && !c.tabs.is_empty())
}

pub(super) fn leave(cx: &mut App) {
    let key = layout_key(cx);
    if let Some(chats) = cx.global_mut::<Layouts>().chats.get_mut(&key) {
        chats.focused = false;
    }
}

/// Puts `doc` on screen in the chat's place.
pub(super) fn show(doc: Doc, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let kind = doc_kind(doc.kind(), cx)?;
    let key = layout_key(cx);
    let tabs = current(cx).map_or(vec![], |c| c.tabs.clone());
    let found = tabs.iter().position(|t| kind.same(&t.read(cx).doc, &doc));
    let new = found
        .is_none()
        .then(|| DocTab::new(doc.clone(), kind.clone(), panes::Open::Keep, cx));
    let chats = cx
        .global_mut::<Layouts>()
        .chats
        .entry(key.clone())
        .or_default();
    chats.tabs.extend(new);
    chats.shown = found.unwrap_or(chats.tabs.len() - 1);
    let tab = chats.shown()?.clone();
    if found.is_some() {
        tab.update(cx, |t, cx| t.set_doc(doc, kind, window, cx));
    }
    if let Some(place) = cx.global_mut::<Layouts>().places.get_mut(&key) {
        place.fill = super::Fill::Beside;
    }
    focus(window, cx);
    Some(tab)
}

/// Keeps `doc` ready in the chat's place, without the keyboard and the page in front.
pub(crate) fn add(doc: Doc, cx: &mut App) {
    let Some(kind) = doc_kind(doc.kind(), cx) else {
        return;
    };
    let mut tabs = current(cx).into_iter().flat_map(|c| &c.tabs);
    if tabs.any(|t| kind.same(&t.read(cx).doc, &doc)) {
        return;
    }
    let tab = DocTab::new(doc, kind, panes::Open::Keep, cx);
    let key = layout_key(cx);
    let chats = cx.global_mut::<Layouts>().chats.entry(key).or_default();
    chats.tabs.push(tab);
    chats.shown = chats.tabs.len() - 1;
    super::save_current(cx);
}

/// Puts the session's first chat back on screen.
pub(crate) fn show_first(window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some(chats) = cx.global_mut::<Layouts>().chats.get_mut(&key) {
        chats.shown = 0;
    }
    focus(window, cx);
}

/// Moves the keyboard to the chat; false when the session has none.
pub(crate) fn focus(window: &mut Window, cx: &mut App) -> bool {
    let Some(tab) = chat(cx) else {
        return false;
    };
    let key = layout_key(cx);
    if let Some(chats) = cx.global_mut::<Layouts>().chats.get_mut(&key) {
        chats.focused = true;
    }
    super::terminals::leave(cx);
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
    window.focus(&tab.read(cx).focus_handle(cx), cx);
    tab.update(cx, |tab, cx| tab.take_focus(window, cx));
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
    true
}

/// The mouse went down in the chat: it is what the keys are for from now on.
pub(crate) fn click(cx: &mut App) {
    if chat_focused(cx) && !super::terminals::focused(cx) {
        return;
    }
    let (key, Some(tab)) = (layout_key(cx), chat(cx)) else {
        return;
    };
    if let Some(chats) = cx.global_mut::<Layouts>().chats.get_mut(&key) {
        chats.focused = true;
    }
    super::terminals::leave(cx);
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
}

/// Drops the tab when it is a chat; false when it is not.
pub(super) fn remove(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let Some(key) = held::remove(cx.global_mut::<Layouts>().chats.iter_mut(), tab) else {
        return false;
    };
    let focused = held::closed(tab, window, cx);
    super::persist_key(&key, cx);
    if key == layout_key(cx) {
        if focused {
            focus(window, cx);
        }
        super::sync_chat_visibility(cx);
        window.refresh();
    }
    true
}
