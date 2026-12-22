use detached_core::error::{Error, Result};
use gpui_kit::{App, Entity, PromptLevel, Task, Window};
use kernel::calls::{AskAnswer, ChatAction, OpenChat, Scope, ScopeId, WriteOutcome};
use kernel::chat::{self as model, Chat};
use kernel::doc::Doc;
use kernel::session::{PromptState, Session};
use kernel::workspace::Workspace;

use super::projected;
use crate::chat::tabs::find;

pub(in crate::chat) fn active_stoppable(cx: &App) -> Option<Entity<Chat>> {
    let Doc::Chat { repo, n } = Workspace::get(cx).shown()? else {
        return None;
    };
    let chat = find(repo, *n, cx)?;
    let c = chat.read(cx);
    (c.can_stop(cx) && connected(c, cx)).then_some(chat)
}

pub(crate) fn send_to_host_session(
    scope: Scope,
    workset: String,
    chat: Option<Entity<Chat>>,
    receipt: String,
    text: String,
    cx: &App,
) -> Task<Result<(Entity<Chat>, PromptState)>> {
    let prompt = text.into();
    let start = if let Some(chat) = chat {
        let id = chat.read(cx).id().to_owned();
        let done = scope.chat_action(
            cx,
            id.clone(),
            ChatAction::Prompt {
                receipt: receipt.clone(),
                prompt,
                waits: false,
            },
        );
        cx.spawn(async move |_| match done.await {
            WriteOutcome::Confirmed(()) => Ok(id),
            WriteOutcome::Refused(e) => Err(e),
            WriteOutcome::Unknown => {
                Err(Error::Other("The host did not confirm the prompt".into()))
            }
        })
    } else {
        let done = scope.open_chat(
            cx,
            OpenChat::New {
                workset,
                repo: None,
                prompt: Some((receipt.clone(), prompt)),
            },
        );
        cx.spawn(async move |_| done.await.map(|opened| opened.id))
    };
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let id = start.await?;
            let wait = cx.update(|cx| projected(scope.id().clone(), id, cx));
            let chat = wait
                .await
                .ok_or_else(|| Error::Other("Waiting for the host chat".into()))?;
            let (read, _watch) = cx.update(|cx| {
                let (tx, rx) = futures::channel::oneshot::channel();
                let state = move |chat: &Chat, cx: &App| {
                    if model::by_id(chat.scope(), chat.id(), cx).is_none() {
                        return Some(PromptState::Returned);
                    }
                    chat.prompt_state(&receipt, cx)
                        .filter(|state| *state != PromptState::Queued)
                };
                if let Some(state) = state(chat.read(cx), cx) {
                    let _ = tx.send(state);
                    return (rx, None);
                }
                let mut tx = Some(tx);
                let watch = cx.observe(&chat, move |chat, cx| {
                    if let Some(state) = state(chat.read(cx), cx)
                        && let Some(tx) = tx.take()
                    {
                        let _ = tx.send(state);
                    }
                });
                (rx, Some(watch))
            });
            read.await
                .map(|state| (chat, state))
                .map_err(|_| Error::Other("Waiting for the host prompt".into()))
        },
    )
}

pub(crate) fn route(id: &ScopeId, cx: &App) -> Option<Scope> {
    if id.is_local() {
        Some(Scope::local(id.workspace.clone()))
    } else {
        Workspace::get(cx).scope_in(id).cloned()
    }
}

pub(crate) fn connected(chat: &Chat, cx: &App) -> bool {
    route(chat.scope(), cx).is_some_and(|scope| scope.is_connected())
}

pub(crate) fn command(chat: &Entity<Chat>, action: ChatAction, cx: &mut App) {
    let chat = chat.read(cx);
    let Some(scope) = route(chat.scope(), cx) else {
        return kernel::activity::say("Host workspace is unavailable", true, cx);
    };
    let save_defaults = matches!(action, ChatAction::SaveDefaults);
    let done = scope.chat_action(cx, chat.id().into(), action);
    kernel::spawn(cx, async move |cx| match done.await {
        WriteOutcome::Confirmed(()) if save_defaults => {
            cx.update(|cx| kernel::activity::say("Chat defaults saved", false, cx))
        }
        WriteOutcome::Confirmed(()) => {}
        WriteOutcome::Refused(e) => cx.update(|cx| kernel::activity::say(e.to_string(), true, cx)),
        WriteOutcome::Unknown => {
            cx.update(|cx| kernel::activity::say("The host did not confirm the outcome", true, cx))
        }
    })
    .detach();
}

pub(crate) fn answer(run: &Entity<Session>, id: String, answer: AskAnswer, cx: &mut App) {
    let s = run.read(cx);
    let Some(scope) = route(s.workspace(), cx) else {
        return kernel::activity::say("Host workspace is unavailable", true, cx);
    };
    let done = scope.answer_ask(cx, s.entry_id().into(), id, answer);
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}

pub(crate) fn stop(chat: &Entity<Chat>, window: &mut Window, cx: &mut App) {
    let Some(session) = chat.read(cx).current().cloned() else {
        return;
    };
    let entry = session.read(cx).entry_id().to_string();
    let chat = chat.clone();
    confirm_stop(session, window, cx, move |cx| {
        command(&chat, ChatAction::Stop { entry }, cx);
    });
}

pub(crate) fn confirm_stop(
    session: Entity<Session>,
    window: &mut Window,
    cx: &mut App,
    stop: impl FnOnce(&mut App) + 'static,
) {
    let affected = kernel::inbox::stop_preview(cx, session.read(cx));
    if affected.is_empty() {
        stop(cx);
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        "Stop this group?",
        Some(&affected.join("\n")),
        &["Cancel", "Stop group"],
        cx,
    );
    crate::spawn_window(window, cx, async move |cx| {
        if matches!(answer.await, Ok(1)) {
            let _ = cx.update(|_, cx| {
                if kernel::inbox::stop_preview(cx, session.read(cx)) == affected {
                    stop(cx);
                } else {
                    kernel::activity::say(
                        "The group changed. Open Stop to review its current workers and steps.",
                        true,
                        cx,
                    );
                }
            });
        }
    })
    .detach();
}
