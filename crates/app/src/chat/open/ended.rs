//! Ending a chat: what was said in it goes to History, and Undo takes it back.

use detached_core::sessions::MAIN;
use gpui_kit::{App, Task, Window};
use kernel::activity::{self, Notice, ToastAction};
use kernel::calls::{HistoryEdit, ScopeId, UNARCHIVE_GONE};
use kernel::chat::provider;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::history::SessionChat;
use crate::chat::tabs::Tab;
use crate::chat::view::ChatView;
use crate::dock::{close_chat, close_chat_there};

impl SessionChat {
    pub fn end(&self, window: &mut Window, cx: &mut App) {
        if self.end_off(cx).is_some() {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let said = self.history(cx).map(|h| h.edit);
        let title = self.title(cx);
        let Tab {
            owner,
            repo,
            n,
            chat,
            ..
        } = self.tab.clone();
        let doc = Doc::Chat { repo, n };
        let local = scope.id().is_local();
        if !local {
            // A tab whose chat has gone from the machine asks for it again.
            let session = owner.as_ref().map_or(MAIN, |(_, id)| id);
            close_chat_there(scope.id(), session, &doc, window, cx);
        }
        let done = match (&chat, &said) {
            (Some(chat), _) => scope.end_chat(cx, chat.read(cx).id().into(), said.clone()),
            (None, Some(said)) => scope.edit_chat_history(cx, said.clone()),
            (None, None) => Task::ready(Ok(())),
        };
        crate::spawn_window(window, cx, async move |cx| {
            let done = done.await;
            _ = cx.update(|window, cx| {
                if let Err(e) = done {
                    if let Some(chat) = chat.filter(|_| !local) {
                        super::show_chat(&chat, cx);
                    }
                    return activity::say(e.to_string(), true, cx);
                }
                if let Some(chat) = chat.filter(|chat| chat.read(cx).is_mirror()) {
                    let said = said.as_ref().map(|said| said.id.as_str());
                    ChatView::leave(&chat, said, window, cx);
                }
                if local {
                    close_chat(owner.as_ref(), &doc, window, cx);
                }
                if let Some(edit) = said {
                    let loose = owner.as_ref().is_none_or(|(_, id)| id == MAIN);
                    let title = format!("{title} is in History");
                    let body = loose.then(|| "Under Chats without a mission".into());
                    told(title, body, scope.id().clone(), owner, edit, cx);
                }
            });
        })
        .detach();
    }
}

/// Tells that the chat of `edit` was put away, with a way back.
pub(super) fn told(
    title: String,
    body: Option<String>,
    scope: ScopeId,
    owner: Option<(String, String)>,
    edit: HistoryEdit,
    cx: &mut App,
) {
    let back = ToastAction::BringBackChat { scope, owner, edit };
    let notice = Notice {
        title,
        body,
        action: Some(("Undo".into(), back)),
        duration_ms: Some(10_000),
        ..Default::default()
    };
    activity::notify(notice, cx);
}

/// Takes the chat of `edit` back out of History and shows it.
pub(in crate::chat) fn bring_back(
    id: &ScopeId,
    owner: Option<(String, String)>,
    mut edit: HistoryEdit,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(scope) = super::route(id, cx).filter(|scope| scope.is_connected()) else {
        return activity::say("The mission's machine cannot be reached", true, cx);
    };
    crate::settings::close_in(window, cx);
    edit.archived = Some(false);
    let done = scope.edit_chat_history(cx, edit.clone());
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        _ = cx.update(|_, cx| {
            let session = owner.as_ref().map_or_else(
                || Workspace::get(cx).session_id_in(scope.id()).to_owned(),
                |(_, id)| id.clone(),
            );
            if let Err(e) = done {
                if e.to_string() != UNARCHIVE_GONE {
                    activity::say(e.to_string(), true, cx);
                } else if Workspace::get(cx).scope().id() == scope.id() {
                    super::open_gone_in_archive(
                        (scope.id().clone(), session),
                        edit.repo,
                        provider(&edit.provider),
                        edit.id,
                        None,
                        cx,
                    );
                } else {
                    activity::say("The chat's folder is gone", true, cx);
                }
                return;
            }
            if Workspace::get(cx).scope().id() != scope.id() {
                let open = ToastAction::Place {
                    scope: scope.id().clone(),
                    session: Some(session),
                };
                let notice = Notice {
                    title: "The chat is back".into(),
                    action: Some(("Open".into(), open)),
                    duration_ms: Some(10_000),
                    ..Default::default()
                };
                activity::notify(notice, cx);
                return;
            }
            let chat = SessionChat {
                past: Some((provider(&edit.provider), edit.id, None)),
                tab: Tab {
                    owner,
                    repo: edit.repo,
                    n: 0,
                    place: String::new(),
                    chat: None,
                },
                past_only: true,
                worker: None,
                conductor: false,
            };
            chat.open(cx);
        });
    })
    .detach();
}
