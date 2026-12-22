//! What is done to a chat as a whole, for the `…` menu of the head over it.

use gpui_kit::{App, Entity};
use kernel::calls::ChatAction;
use kernel::chat::Chat;
use kit::controls::{Item, item};

/// Starts the agent again after it stopped on an error.
pub(crate) fn restart(chat: &Entity<Chat>, cx: &mut App) {
    let run = chat.read(cx).current();
    let entry = run.map(|s| s.read(cx).entry_id().to_owned());
    if let Some(entry) = entry {
        super::command(chat, ChatAction::Restart { entry }, cx);
    }
}

pub(crate) fn chat_items(chat: &Entity<Chat>, cx: &App) -> Vec<Item> {
    let c = chat.read(cx);
    let again = c.can_restart(cx).then(|| {
        let chat = chat.clone();
        item("chat.again", "Restart").on_click(move |_, cx| restart(&chat, cx))
    });
    let terminal = c.can_continue_in_terminal(cx).then(|| {
        let chat = chat.clone();
        item("chat.terminal", "Continue in terminal")
            .on_click(move |w, cx| super::session::continue_in_terminal(&chat, w, cx))
    });
    let chat = chat.clone();
    let defaults = item("chat.defaults", "Save as default")
        .tip("New chats start with this model, effort and way to work")
        .on_click(move |_, cx| super::command(&chat, ChatAction::SaveDefaults, cx));
    [again, terminal, Some(defaults)]
        .into_iter()
        .flatten()
        .collect()
}
