//! A message to the mission's agent from outside of its chat.

use detached_core::sessions::MAIN;
use gpui_kit::App;
use kernel::activity;
use kernel::workspace::Workspace;

use crate::chat;

/// Sends `prompt` in the mission's chat, which is made when there is none, and shows it.
pub(super) fn tell(prompt: String, cx: &mut App) -> bool {
    let w = Workspace::get(cx);
    let (Some(workspace), session) = (w.id().map(String::from), w.session_id().to_owned()) else {
        return false;
    };
    if w.switching() {
        return false;
    }
    let chat = chat::ensure_session_chat(cx).map(|(.., chat)| chat);
    let mine = chat.filter(|chat| session == MAIN || chat.read(cx).owned_by(&workspace, &session));
    let sent = mine.filter(|chat| chat.update(cx, |chat, cx| chat.send(prompt, cx)));
    match &sent {
        Some(chat) => chat::show_chat(chat, cx),
        None => activity::say("The chat could not take the message", true, cx),
    }
    sent.is_some()
}
