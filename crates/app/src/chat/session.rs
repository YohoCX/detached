use std::collections::HashMap;

use detached_core::adapters;
use detached_core::backend::Prompt;
use gpui_kit::{App, Entity, EntityId, Global, Window};
use kernel::blocking;
use kernel::chat::{Chat, Returned, State};

use crate::settings::{Tell, tell};

#[derive(Default)]
struct Composer {
    returned: Option<Prompt>,
    has_draft: bool,
}

#[derive(Default)]
struct Composers(HashMap<EntityId, Composer>);

impl Global for Composers {}

pub(super) fn track(chat: &Entity<Chat>, cx: &mut App) {
    let id = chat.entity_id();
    if cx.default_global::<Composers>().0.contains_key(&id) {
        return;
    }
    cx.global_mut::<Composers>()
        .0
        .insert(id, Composer::default());
    chat.update(cx, |chat, _| chat.has_box = true);
    cx.subscribe(chat, move |chat, returned: &Returned, cx| {
        if let Some(composer) = cx.global_mut::<Composers>().0.get_mut(&id) {
            composer.has_draft = true;
            composer.returned = Some(returned.0.clone());
            chat.update(cx, |_, cx| cx.notify());
        }
    })
    .detach();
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
                super::tabs::alert_ended(&chat, "is done", cx);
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
    cx.try_global::<Composers>()
        .and_then(|all| all.0.get(&chat.entity_id()))
        .is_some_and(|c| c.has_draft)
}

pub(super) fn set_has_draft(chat: &Entity<Chat>, has_draft: bool, cx: &mut App) {
    if let Some(composer) = cx
        .default_global::<Composers>()
        .0
        .get_mut(&chat.entity_id())
    {
        composer.has_draft = has_draft;
    }
}

pub(super) fn seed_draft(chat: &Entity<Chat>, text: String, cx: &mut App) {
    track(chat, cx);
    if let Some(composer) = cx
        .default_global::<Composers>()
        .0
        .get_mut(&chat.entity_id())
    {
        composer.has_draft = true;
        composer.returned = Some(text.into());
        chat.update(cx, |_, cx| cx.notify());
    }
}

pub(super) fn returned(chat: &Entity<Chat>, cx: &mut App) -> Option<Prompt> {
    cx.default_global::<Composers>()
        .0
        .get_mut(&chat.entity_id())?
        .returned
        .take()
}

pub(crate) fn continue_in_terminal(chat: &Entity<Chat>, window: &Window, cx: &mut App) {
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
                .await;
            crate::terminal::run_command(command, cwd.clone(), window, cx).await?;
            let before = before.map_err(|e| e.to_string())?;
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
