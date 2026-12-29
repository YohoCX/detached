//! Async chat and mission creation, waiting for a host chat to arrive without stealing focus.

use std::time::Duration;

use detached_core::sessions::MAIN;
use futures::future::{Either, select};
use gpui_kit::{App, Entity, Task};
use kernel::calls::{GONE, OpenChat, Scope, ScopeId};
use kernel::chat::{self as model, Chat, Chats};
use kernel::workspace::Workspace;

use super::{add_doc, chat_doc, open_gone_in_archive, panel_alone, show_chat};
use crate::chat::session::{seed_draft, track};
use crate::chat::state::CreatingMission;
use crate::window::{Since, main_window};

const LATE: Duration = Duration::from_secs(12);

fn come(chat: &Entity<Chat>, shows: bool, since: Option<&Since>, cx: &mut App) {
    if shows && !panel_alone(cx) {
        return show_chat(chat, cx);
    }
    let w = Workspace::get(cx);
    let win = main_window(cx).map(|w| w.window_id());
    let same_win = since.is_none_or(|s| s.window() == win);
    if same_win
        && chat.read(cx).scope() == w.scope().id()
        && chat
            .read(cx)
            .owned_by(&w.scope().id().workspace, w.session_id())
    {
        add_doc(chat_doc(chat, cx), cx);
    }
}

pub(super) fn open_quiet(scope: Scope, open: OpenChat, cx: &mut App) {
    open_task(scope, open, None, None, cx).detach();
}

pub(in crate::chat) fn opening(
    scope: Scope,
    open: OpenChat,
    draft: Option<String>,
    cx: &mut App,
) -> Task<bool> {
    let task = open_task(scope, open, draft, Some(Since::in_app(cx)), cx);
    cx.spawn(async move |_| task.await.0)
}

pub(in crate::chat) fn opening_chat(
    scope: Scope,
    open: OpenChat,
    draft: Option<String>,
    cx: &mut App,
) -> Task<Option<Entity<Chat>>> {
    let task = open_task(scope, open, draft, Some(Since::in_app(cx)), cx);
    cx.spawn(async move |_| task.await.1)
}

fn come_local(
    target: &ScopeId,
    id: &str,
    draft: Option<String>,
    since: Option<&Since>,
    cx: &mut App,
) -> Option<Entity<Chat>> {
    let chat = model::by_id(target, id, cx)?;
    track(&chat, cx);
    if let Some(draft) = draft {
        seed_draft(&chat, draft, cx);
    }
    let shows = since.is_some_and(|s| {
        let c = chat.read(cx);
        let session = c.owner().map_or(MAIN, |(_, id)| id);
        s.quiet_entered(c.scope(), session, cx)
    });
    come(&chat, shows, since, cx);
    Some(chat)
}

pub(super) fn open_task(
    scope: Scope,
    open: OpenChat,
    draft: Option<String>,
    since: Option<Since>,
    cx: &mut App,
) -> Task<(bool, Option<Entity<Chat>>)> {
    let mission = matches!(open, OpenChat::GoOn(_));
    let past = match &open {
        OpenChat::Resume {
            workset,
            repo,
            provider,
            id,
        } => Some((
            workset.clone(),
            repo.clone(),
            model::provider(provider),
            id.clone(),
        )),
        _ => None,
    };
    let what = match open {
        OpenChat::GoOn(_) | OpenChat::Start(_) => "The mission",
        _ => "The chat",
    };
    let done = scope.open_chat(cx, open);
    let open = async move |cx: &mut gpui_kit::AsyncApp| {
        let done = done.await;
        let opened = cx.update(|cx| {
            if mission {
                cx.remove_global::<CreatingMission>();
            }
            match done {
                Ok(opened) => Some(opened),
                Err(e) => {
                    match past.filter(|_| e.to_string() == GONE) {
                        Some((ws, repo, p, id))
                            if since.as_ref().is_some_and(|s| s.here_in(cx)) =>
                        {
                            open_gone_in_archive((scope.id().clone(), ws), repo, p, id, None, cx);
                        }
                        Some(_) => {}
                        None => kernel::activity::say(e.to_string(), true, cx),
                    }
                    None
                }
            }
        });
        let Some(opened) = opened else {
            return (false, None);
        };
        let target = ScopeId {
            workspace: opened.workspace,
            ..scope.id().clone()
        };
        if scope.id().is_local() {
            let chat = cx.update(|cx| come_local(&target, &opened.id, draft, since.as_ref(), cx));
            return (true, chat);
        }
        let (coming, late) = cx.update(|cx| {
            let coming = comes(target.clone(), opened.id, cx);
            (coming, cx.background_executor().timer(LATE))
        });
        let shows = move |chat: Option<Entity<Chat>>, cx: &mut App| {
            let Some(chat) = chat else { return };
            if let Some(draft) = draft {
                seed_draft(&chat, draft, cx);
            }
            let quiet = since.as_ref().is_some_and(|s| s.quiet_in(cx));
            come(&chat, quiet, since.as_ref(), cx);
        };
        match select(coming, late).await {
            Either::Left((chat, _)) => {
                cx.update(|cx| shows(chat.clone(), cx));
                (true, chat)
            }
            Either::Right((_, coming)) => {
                cx.update(|cx| {
                    let there = crate::remote::machine_name(&target.machine, cx);
                    let text =
                        format!("{what} has started on {there}. It opens here once it comes.");
                    kernel::activity::say(text, false, cx);
                    kernel::spawn(cx, async move |cx| {
                        let chat = coming.await;
                        cx.update(|cx| shows(chat, cx));
                    })
                    .detach();
                });
                (true, None)
            }
        }
    };
    kernel::spawn_or(cx, || (false, None), open)
}

/// The chat `id`, once its machine has sent it.
fn comes(scope: ScopeId, id: String, cx: &mut App) -> Task<Option<Entity<Chat>>> {
    if let Some(chat) = model::by_id(&scope, &id, cx) {
        return Task::ready(Some(chat));
    }
    let (tx, rx) = futures::channel::oneshot::channel();
    let mut tx = Some(tx);
    let watch = cx.observe_global::<Chats>(move |cx| {
        if let Some(chat) = model::by_id(&scope, &id, cx)
            && let Some(tx) = tx.take()
        {
            let _ = tx.send(chat);
        }
    });
    kernel::spawn_or(
        cx,
        || None,
        async move |_| {
            let _watch = watch;
            rx.await.ok()
        },
    )
}

/// `comes`, but no longer than a person waits.
pub(in crate::chat) fn projected(
    scope: ScopeId,
    id: String,
    cx: &mut App,
) -> Task<Option<Entity<Chat>>> {
    let coming = comes(scope, id, cx);
    let late = cx.background_executor().timer(LATE);
    kernel::spawn_or(
        cx,
        || None,
        async move |_| match select(coming, late).await {
            Either::Left((chat, _)) => chat,
            Either::Right(_) => None,
        },
    )
}
