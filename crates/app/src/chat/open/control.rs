use std::collections::HashMap;

use detached_core::error::{Error, Result};
use gpui_kit::{App, Entity, EntityId, Global, Subscription, Task, Window};
use kernel::calls::{AskAnswer, ChatAction, Scope, ScopeId, WriteOutcome};
use kernel::chat::Chat;
use kernel::doc::Doc;
use kernel::session::{Answer, Item, Session};
use kernel::workspace::Workspace;

use crate::chat::tabs::find;

pub(in crate::chat) fn active_stoppable(cx: &App) -> Option<Entity<Chat>> {
    let Doc::Chat { repo, n } = Workspace::get(cx).shown()? else {
        return None;
    };
    let chat = find(repo, *n, cx)?;
    let c = chat.read(cx);
    (c.can_stop(cx) && connected(c, cx)).then_some(chat)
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
    try_command(chat, action, cx).detach();
}

/// `command`, with whether it was done.
pub(crate) fn try_command(chat: &Entity<Chat>, action: ChatAction, cx: &mut App) -> Task<bool> {
    let done = ask_command(chat, action, cx);
    cx.spawn(async move |_| matches!(done.await, WriteOutcome::Confirmed(())))
}

/// `try_command`, which tells a refusal from an answer that did not come.
pub(crate) fn ask_command(
    chat: &Entity<Chat>,
    action: ChatAction,
    cx: &mut App,
) -> Task<WriteOutcome<()>> {
    let of = chat.read(cx);
    let Some(scope) = route(of.scope(), cx) else {
        let away = "Host workspace is unavailable";
        kernel::activity::say(away, true, cx);
        return Task::ready(WriteOutcome::Refused(Error::Other(away.into())));
    };
    let save_defaults = matches!(action, ChatAction::SaveDefaults);
    let done = scope.chat_action(cx, of.id().into(), action);
    if save_defaults && of.is_mirror() {
        chat.update(cx, |chat, cx| chat.show_defaults(cx));
    }
    kernel::spawn_or(
        cx,
        || WriteOutcome::Unknown,
        async move |cx| {
            let done = done.await;
            let (words, failed) = match &done {
                WriteOutcome::Confirmed(()) if save_defaults => {
                    ("Chat defaults saved".into(), false)
                }
                WriteOutcome::Confirmed(()) => return done,
                WriteOutcome::Refused(e) => (e.to_string(), true),
                WriteOutcome::Unknown => ("The host did not confirm the outcome".into(), true),
            };
            cx.update(|cx| kernel::activity::say(words, failed, cx));
            done
        },
    )
}

/// The asks that were answered, by their chat, until they are closed there.
#[derive(Default)]
struct Answered(HashMap<(EntityId, String), Option<Subscription>>);

impl Global for Answered {}

pub(crate) fn is_answered(run: EntityId, id: &str, cx: &App) -> bool {
    cx.try_global::<Answered>()
        .is_some_and(|all| all.0.contains_key(&(run, id.to_owned())))
}

fn asks(run: &Session, id: &str) -> bool {
    let waits = |item: &Item| matches!(item, Item::Ask { id: ask, answer: Answer::Waiting, .. } if ask == id);
    run.items.iter().any(waits)
}

pub(crate) fn answer(run: &Entity<Session>, id: String, answer: AskAnswer, cx: &mut App) {
    let s = run.read(cx);
    let Some(scope) = route(s.workspace(), cx) else {
        return kernel::activity::say("Host workspace is unavailable", true, cx);
    };
    let entry = s.entry_id().to_owned();
    let ask = id.clone();
    answer_once(run, id, cx, move |cx| {
        scope.answer_ask(cx, entry, ask, answer)
    });
}

/// Gives an answer: another one does nothing unless this one fails.
pub(crate) fn answer_once<T: 'static>(
    run: &Entity<Session>,
    id: String,
    cx: &mut App,
    give: impl FnOnce(&mut App) -> Task<Result<T>>,
) {
    let key = (run.entity_id(), id);
    let answered = &mut cx.default_global::<Answered>().0;
    if answered.contains_key(&key) {
        return;
    }
    answered.insert(key.clone(), None);
    cx.refresh_windows();
    let done = give(cx);
    let run = run.clone();
    kernel::spawn(cx, async move |cx| {
        let done = done.await;
        cx.update(|cx| {
            if done.is_ok() && asks(run.read(cx), &key.1) {
                let own = key.clone();
                let closed = cx.observe(&run, move |run, cx| {
                    if !asks(run.read(cx), &own.1) {
                        cx.default_global::<Answered>().0.remove(&own);
                    }
                });
                cx.default_global::<Answered>().0.insert(key, Some(closed));
                return;
            }
            cx.default_global::<Answered>().0.remove(&key);
            cx.refresh_windows();
            if let Err(e) = done {
                kernel::activity::say(e.to_string(), true, cx);
            }
        });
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

/// Asks first when other agents end with `session`.
pub(crate) fn confirm_stop(
    session: Entity<Session>,
    window: &mut Window,
    cx: &mut App,
    stop: impl FnOnce(&mut App) + 'static,
) {
    let with = kernel::inbox::stops_with(cx, session.read(cx));
    if with.is_empty() {
        return stop(cx);
    }
    let names: Vec<_> = (with.iter())
        .map(|id| kernel::workset::agents::called(id, session.read(cx).workspace(), cx))
        .collect();
    let answer = crate::window::confirm(
        "chat.stopGroup",
        "Stop it with the agents under it?",
        names.join("\n"),
        ("Stop all", |_, _| ()),
    )
    .answer(window, cx);
    crate::spawn_window(window, cx, async move |cx| {
        if answer.await.is_ok() {
            let _ = cx.update(|_, cx| {
                let now = kernel::inbox::stops_with(cx, session.read(cx));
                match now.iter().all(|id| with.contains(id)) {
                    true => stop(cx),
                    false => kernel::activity::say(
                        "Others joined meanwhile. Stop it again to see them.",
                        true,
                        cx,
                    ),
                }
            });
        }
    })
    .detach();
}
