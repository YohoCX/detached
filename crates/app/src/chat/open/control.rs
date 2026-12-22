use gpui_kit::{App, Entity, PromptLevel, Window};
use kernel::calls::{AskAnswer, ChatAction, Scope, ScopeId, WriteOutcome};
use kernel::chat::Chat;
use kernel::doc::Doc;
use kernel::session::Session;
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
