//! What other verticals call on `sessions`.

use detached_core::sessions::{MAIN, Workset};
use gpui_kit::{AnyView, App, AppContext, Window};
use kernel::workspace::Workspace;

use crate::dock;

pub(crate) fn archive_view(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| super::archive::Archive::new(window, cx)).into()
}

pub(crate) fn open_archive(window: &mut Window, cx: &mut App) {
    super::archive::open(false, window, cx);
}

pub(crate) fn open_usage(window: &mut Window, cx: &mut App) {
    super::archive::open(true, window, cx);
}

pub(crate) fn expanded(cx: &App) -> Vec<String> {
    let key = Workspace::get(cx).scope().id().ui_key("sidebar.open", &[]);
    kernel::ui_state::get::<Vec<String>>(&key, cx).unwrap_or_else(|| {
        kernel::ui_state::get::<String>(&key, cx)
            .filter(|id| !id.is_empty())
            .into_iter()
            .collect()
    })
}

pub(crate) fn set_expanded(id: &str, open: bool, cx: &mut App) {
    let key = Workspace::get(cx).scope().id().ui_key("sidebar.open", &[]);
    let mut list = expanded(cx);
    if open {
        if !list.iter().any(|s| s == id) {
            list.push(id.to_owned());
        }
    } else {
        list.retain(|s| s != id);
    }
    kernel::ui_state::set(&key, list, cx);
}

pub(crate) fn select(id: &str, window: &mut Window, cx: &mut App) {
    set_expanded(id, true, cx);
    crate::window::enter_session(window, cx);
    Workspace::global(cx).update(cx, |w, cx| w.switch_session(id, cx));
}

pub(crate) fn open_finish(id: &str, window: &mut Window, cx: &mut App) {
    super::finish::open(Some(id.into()), window, cx);
}

/// Asks before the mission is deleted.
pub(crate) fn ask_delete(set: &Workset, cx: &mut App) {
    super::delete::ask(set, cx);
}

/// Opens a mission on its chat and the tools it had.
pub(crate) fn resume(id: &str, window: &mut Window, cx: &mut App) {
    select(id, window, cx);
    open_bare(id, window, cx);
}

/// Opens the chat of the mission `id` if it is the current one and has none open.
pub(super) fn open_bare(id: &str, window: &mut Window, cx: &mut App) {
    if id == MAIN {
        return;
    }
    let scope = Workspace::get(cx).scope().id().clone();
    let id = id.to_owned();
    window.defer(cx, move |window, cx| {
        let w = Workspace::get(cx);
        if *w.scope().id() != scope || w.session_id() != id {
            return;
        }
        // The area restores the tabs the mission had, its chat among them.
        dock::area(window, cx);
        if dock::chat(cx).is_none() {
            open_chat(&id, cx);
        }
    });
}

/// Opens the chat the current mission already has, when its tabs came back without it.
pub(crate) fn reopen_chat(cx: &mut App) {
    let w = Workspace::get(cx);
    if w.session_id() == MAIN || dock::chat(cx).is_some() {
        return;
    }
    let chats = crate::chat::chats_of(w.scope().id(), w.session_id(), cx);
    if let Some(chat) = chats.into_iter().find(|c| c.conductor) {
        chat.open(cx);
    }
}

fn open_chat(id: &str, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    let chats = crate::chat::chats_of(&scope, id, cx);
    match chats.into_iter().find(|c| c.conductor) {
        Some(chat) => chat.open(cx),
        None => crate::chat::new_session_chat(cx),
    }
}

pub(crate) fn shared_branch(set: &Workset) -> Option<&str> {
    let branch = set.members.first()?.branch.as_deref()?;
    set.members
        .iter()
        .all(|m| m.branch.as_deref() == Some(branch))
        .then_some(branch)
}
