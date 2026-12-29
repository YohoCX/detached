use std::collections::HashMap;

use detached_core::adapters;
use gpui_kit::{App, Entity, EntityId, Global, Window};
use kernel::blocking;
use kernel::chat::{Chat, State};

use crate::settings::{Tell, tell};

/// Whether something is written in the box of a chat.
#[derive(Default)]
struct Composers(HashMap<EntityId, bool>);

impl Global for Composers {}

pub(super) fn track(chat: &Entity<Chat>, cx: &mut App) {
    let id = chat.entity_id();
    if cx.default_global::<Composers>().0.contains_key(&id) {
        return;
    }
    cx.global_mut::<Composers>().0.insert(id, false);
    chat.update(cx, |chat, _| chat.has_box = true);
    let mut was = chat.read(cx).state(cx);
    cx.observe(chat, move |chat, cx| {
        let state = chat.read(cx).state(cx);
        let completed = matches!(was, State::Working | State::Waiting) && state == State::Done;
        let fails = (was == State::Failed) != (state == State::Failed);
        was = state;
        if fails {
            cx.defer(crate::shell::popups::alerts::refresh);
        }
        if completed {
            keep_words(&chat, cx);
            if !crate::shell::main_active(cx) && tell(cx) == Tell::Done {
                super::tabs::alert_ended(&chat, "is done", None, cx);
            }
        }
    })
    .detach();
    cx.observe_release(chat, move |_, cx| {
        cx.global_mut::<Composers>().0.remove(&id);
    })
    .detach();
}

fn keep_words(chat: &Entity<Chat>, cx: &mut App) {
    let chat = chat.read(cx);
    let Some((_, mission)) = chat.owner() else {
        return;
    };
    if let Some(words) = super::last_words(chat, cx) {
        let (scope, mission) = (chat.scope().clone(), mission.to_owned());
        kernel::chat::keep_said(&scope, &mission, &words, cx);
    }
}

pub(super) fn has_draft(chat: &Entity<Chat>, cx: &App) -> bool {
    let all = cx.try_global::<Composers>();
    chat.read(cx).has_returned()
        || all.is_some_and(|all| all.0.get(&chat.entity_id()) == Some(&true))
}

pub(super) fn set_has_draft(chat: &Entity<Chat>, has_draft: bool, cx: &mut App) {
    let all = &mut cx.default_global::<Composers>().0;
    all.entry(chat.entity_id())
        .and_modify(|has| *has = has_draft);
}

pub(super) fn seed_draft(chat: &Entity<Chat>, text: String, cx: &mut App) {
    track(chat, cx);
    chat.update(cx, |chat, cx| chat.give_to_box(text.into(), cx));
}

pub(crate) fn continue_in_terminal(chat: &Entity<Chat>, window: &Window, cx: &mut App) {
    let since = crate::window::Since::now(window, cx);
    let Some((session, id, ready)) = chat.update(cx, |chat, cx| chat.reserve_terminal(cx)) else {
        return;
    };
    let (provider, cwd) = (chat.read(cx).provider, chat.read(cx).repo.clone());
    let window = window.window_handle();
    let (core, conversation) = (kernel::core(cx).clone(), id.clone());
    let command = blocking::run(cx, move || {
        adapters::resume_command(&core, provider, &conversation)
    });
    let chat = chat.downgrade();
    kernel::spawn(cx, async move |cx| {
        let result = async {
            let command = command.await.map_err(|e| e.to_string())?;
            ready.await.map_err(|e| e.to_string())?;
            let before = cx
                .update(|cx| {
                    kernel::session::transcript(
                        provider, cwd.clone(), id.clone(), |rows| rows, cx,
                    )
                })
                .await
                .map_err(|e| e.to_string())?;
            crate::terminal::run_command(command, cwd.clone(), window, since, cx).await?;
            cx.update(|cx| {
                kernel::session::transcript(
                    provider,
                    cwd,
                    id.clone(),
                    move |mut rows| {
                        rows.starts_with(&before)
                            .then(|| rows.split_off(before.len()))
                            .ok_or_else(|| {
                                "The provider rewrote its transcript. Close this tab and reopen the conversation from Chats."
                                    .to_string()
                            })
                    },
                    cx,
                )
            })
            .await
            .map_err(|e| e.to_string())?
        }
        .await;
        cx.update(|cx| kernel::session::release_terminal(&id, cx));
        chat.update(cx, |chat, cx| chat.finish_terminal(&session, result, cx))
            .ok();
    })
    .detach();
}
