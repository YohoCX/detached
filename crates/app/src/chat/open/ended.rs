//! Ending a chat: what was said in it goes to History, and Undo takes it back.

use detached_core::sessions::MAIN;
use gpui_kit::{App, Task, Window};
use kernel::activity::{self, Notice, ToastAction};
use kernel::calls::{HistoryEdit, ScopeId};
use kernel::chat::provider;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::history::SessionChat;
use crate::chat::tabs::Tab;
use crate::dock;

impl SessionChat {
    pub fn end(&self, window: &mut Window, cx: &mut App) {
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
        // Close a remote tab before ending so dropping the mirror cannot mount Late and reopen it.
        if !scope.id().is_local() {
            close_tab(scope.id(), owner.as_ref(), &doc, window, cx);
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
                    if !scope.id().is_local()
                        && let Some(chat) = &chat
                    {
                        super::show_chat(chat, cx);
                    }
                    return activity::say(e.to_string(), true, cx);
                }
                // A draft over another machine's chat is kept here.
                if let (Some(chat), Some(said)) = (chat, &said) {
                    chat.update(cx, |chat, cx| chat.put_by(&said.id, cx));
                }
                if scope.id().is_local() {
                    close_tab(scope.id(), owner.as_ref(), &doc, window, cx);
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

pub(super) fn close_tab(
    scope: &ScopeId,
    owner: Option<&(String, String)>,
    doc: &Doc,
    window: &mut Window,
    cx: &mut App,
) {
    dock::close_chat_in(scope, owner, doc, window, cx);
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
    let Some(scope) = Workspace::get(cx).scope_in(id).cloned() else {
        return activity::say("That machine is no longer connected.", true, cx);
    };
    edit.archived = Some(false);
    let done = scope.edit_chat_history(cx, edit.clone());
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        _ = cx.update(|_, cx| {
            if let Err(e) = done {
                return activity::say(e.to_string(), true, cx);
            }
            if Workspace::get(cx).scope().id() != scope.id() {
                return;
            }
            let Some(owner) = owner else {
                return activity::say("The conversation is back.", false, cx);
            };
            let chat = SessionChat {
                past: Some((provider(&edit.provider), edit.id, None)),
                tab: Tab {
                    owner: Some(owner),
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
