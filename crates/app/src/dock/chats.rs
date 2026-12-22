//! The chats of a mission, beside its panel: one is on screen, the others wait behind it.

use gpui_kit::base::dock::{Panel, PanelInfo, PanelState};
use gpui_kit::{App, Entity, Focusable, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use serde::{Deserialize, Serialize};

use super::{DocTab, Layouts, areas, doc, doc_kind, docs, layout_key, panes, saved_chat};

#[derive(Default)]
pub(super) struct Chats {
    pub(super) tabs: Vec<Entity<DocTab>>,
    shown: usize,
    /// Whether the keyboard is in the chat, not in the panel.
    focused: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct SavedChats {
    pub(super) tabs: Vec<PanelState>,
    shown: usize,
    focused: bool,
}

impl Chats {
    pub(super) fn load(saved: SavedChats, cx: &mut App) -> Self {
        let tabs = saved.tabs.iter();
        Chats {
            tabs: tabs
                .filter_map(|state| doc::load(state, cx)?.view().downcast().ok())
                .collect(),
            shown: saved.shown,
            focused: saved.focused,
        }
    }

    pub(super) fn dump(&self, cx: &App) -> SavedChats {
        SavedChats {
            tabs: self.tabs.iter().map(|tab| tab.read(cx).dump(cx)).collect(),
            shown: self.shown,
            focused: self.focused,
        }
    }

    fn shown(&self) -> Option<&Entity<DocTab>> {
        self.tabs.get(self.shown).or_else(|| self.tabs.first())
    }
}

/// Takes the chats out of a layout where they stood among the other tabs.
pub(super) fn take(panel: &mut PanelState, workspace: &str, session: &str) -> Vec<PanelState> {
    let (mut chats, mut rest) = (vec![], vec![]);
    for mut child in std::mem::take(&mut panel.children) {
        if saved_chat(&child, workspace, session).is_some() {
            chats.push(child);
        } else {
            chats.extend(take(&mut child, workspace, session));
            rest.push(child);
        }
    }
    if let PanelInfo::Tabs { active_index } = &mut panel.info {
        *active_index = (*active_index).min(rest.len().saturating_sub(1));
    }
    panel.children = rest;
    chats
}

fn current(cx: &App) -> Option<&Chats> {
    cx.try_global::<Layouts>()?.chats.get(&layout_key(cx))
}

/// Every tab of every session, the chats included.
pub(super) fn all_tabs(cx: &App) -> Vec<Entity<DocTab>> {
    let chats = cx.try_global::<Layouts>().into_iter();
    let chats = chats.flat_map(|l| l.chats.values().flat_map(|c| c.tabs.iter().cloned()));
    let panel = areas(cx).into_iter().flat_map(|a| docs(a.read(cx)));
    chats.chain(panel.map(|(_, tab)| tab)).collect()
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
    let chats = cx.global_mut::<Layouts>().chats.entry(key).or_default();
    chats.tabs.extend(new);
    chats.shown = found.unwrap_or(chats.tabs.len() - 1);
    let tab = chats.shown()?.clone();
    if found.is_some() {
        tab.update(cx, |t, cx| t.set_doc(doc, kind, window, cx));
    }
    focus(window, cx);
    Some(tab)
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
    if chat_focused(cx) {
        return;
    }
    let (key, Some(tab)) = (layout_key(cx), chat(cx)) else {
        return;
    };
    if let Some(chats) = cx.global_mut::<Layouts>().chats.get_mut(&key) {
        chats.focused = true;
    }
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
}

/// Drops the tab when it is a chat; false when it is not.
pub(super) fn remove(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let layouts = cx.global_mut::<Layouts>();
    let Some((key, at)) = layouts.chats.iter().find_map(|(key, chats)| {
        let at = chats.tabs.iter().position(|t| t == tab)?;
        Some((key.clone(), at))
    }) else {
        return false;
    };
    if let Some(chats) = layouts.chats.get_mut(&key) {
        chats.tabs.remove(at);
        if at < chats.shown || chats.shown >= chats.tabs.len() {
            chats.shown = chats.shown.saturating_sub(1);
        }
    }
    let focused = tab.read(cx).focus_handle(cx).contains_focused(window, cx);
    tab.update(cx, |tab, cx| tab.on_removed(window, cx));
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
