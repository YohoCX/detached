use std::collections::HashMap;

use detached_core::adapters;
use detached_core::backend::{Model, Prompt};
use detached_core::chat_settings::Preset;
use gpui_kit::{App, Entity, EntityId, Global, Window};
use kernel::blocking;
use kernel::chat::{Chat, Returned, State};
use kernel::session::Session;

#[derive(Default)]
struct Composer {
    returned: Option<Prompt>,
    has_draft: bool,
    unseen: bool,
}

#[derive(Default)]
struct Composers(HashMap<EntityId, Composer>);

impl Global for Composers {}

pub(super) fn track(chat: &Entity<Chat>, cx: &mut App) {
    let id = chat.entity_id();
    if cx.default_global::<Composers>().0.contains_key(&id) {
        return;
    }
    cx.global_mut::<Composers>().0.insert(id, Composer::default());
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
        was = state;
        if state == State::Idle && mark_seen(&chat, cx) {
            cx.defer(crate::shell::popups::waiting_hud::refresh);
        }
        if !completed {
            return;
        }
        let focused = crate::shell::main_active(cx);
        if (!focused || !chat.read(cx).visible())
            && let Some(composer) = cx.global_mut::<Composers>().0.get_mut(&id)
        {
            composer.unseen = true;
            cx.defer(crate::shell::popups::waiting_hud::refresh);
            if !focused {
                super::alert_completion(&chat, cx);
            }
        }
    })
    .detach();
    cx.observe_release(chat, move |_, cx| {
        if let Some(composer) = cx.global_mut::<Composers>().0.remove(&id)
            && composer.unseen
        {
            cx.defer(crate::shell::popups::waiting_hud::refresh);
        }
    })
    .detach();
}

pub(super) fn has_draft(chat: &Entity<Chat>, cx: &App) -> bool {
    cx.try_global::<Composers>()
        .and_then(|all| all.0.get(&chat.entity_id()))
        .is_some_and(|c| c.has_draft)
}

pub(super) fn set_has_draft(chat: &Entity<Chat>, has_draft: bool, cx: &mut App) {
    if let Some(composer) = cx.default_global::<Composers>().0.get_mut(&chat.entity_id()) {
        composer.has_draft = has_draft;
    }
}

pub(super) fn returned(chat: &Entity<Chat>, cx: &mut App) -> Option<Prompt> {
    cx.default_global::<Composers>()
        .0
        .get_mut(&chat.entity_id())?
        .returned
        .take()
}

pub(super) fn mark_seen(chat: &Entity<Chat>, cx: &mut App) -> bool {
    cx.default_global::<Composers>()
        .0
        .get_mut(&chat.entity_id())
        .is_some_and(|c| std::mem::take(&mut c.unseen))
}

#[cfg(target_os = "macos")]
pub(super) fn unseen_count(cx: &App) -> usize {
    cx.try_global::<Composers>()
        .into_iter()
        .flat_map(|all| all.0.values())
        .filter(|c| c.unseen)
        .count()
}

pub(super) fn continue_in_terminal(chat: &Entity<Chat>, window: &Window, cx: &mut App) {
    let Some((session, id, ready)) = chat.update(cx, |chat, cx| chat.reserve_terminal(cx)) else {
        return;
    };
    let (provider, cwd) = (chat.read(cx).provider, chat.read(cx).repo.clone());
    let window = window.window_handle();
    let (core, conversation) = (kernel::core(cx).clone(), id.clone());
    let command = blocking::run(cx, move || adapters::resume_command(&core, provider, &conversation));
    let chat = chat.downgrade();
    cx.spawn(async move |cx| {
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

pub(super) fn save_defaults(chat: &Chat, cx: &App) {
    let p = chat.provider.id;
    let session = chat.current().map(|s| s.read(cx));
    let opened = session.filter(|s| s.version.is_some());
    let choice = |key, fallback: &Option<String>| {
        match opened {
            Some(s) => s.option(key).map(String::from),
            _ => fallback.clone(),
        }
        .filter(|v| !v.is_empty())
    };
    let mode = session
        .and_then(Session::configured_mode)
        .map_or_else(|| chat.mode().to_string(), String::from);
    let model = choice("model", &chat.model).filter(|m| m != "default");
    let effort = choice("effort", &chat.effort);
    let opened = opened.is_some();
    super::settings::save(cx, move |preset| {
        let effort = effort.filter(|e| {
            opened || cached_efforts(preset, p, model.as_deref()).is_none_or(|v| v.contains(e))
        });
        preset.provider = p.into();
        let choices = preset.choices(p);
        (choices.model, choices.effort, choices.mode) = (model, effort, Some(mode));
    })
    .detach();
}

pub(super) fn cached_efforts<'a>(
    preset: &'a Preset,
    provider: &str,
    model: Option<&str>,
) -> Option<&'a [String]> {
    let models = preset.models(provider);
    let efforts = preset.efforts(provider);
    if !efforts.is_empty() && models.iter().all(|m| m.efforts.is_empty()) {
        Some(efforts)
    } else {
        Model::find(models, model.unwrap_or("default")).map(|m| m.efforts.as_slice())
    }
}
