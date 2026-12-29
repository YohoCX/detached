//! The chats with the agent in the main area, any number per repo or folder, each on its own
//! sessions.

mod api;
pub mod board;
pub(crate) mod menu;
mod open;
mod session;
mod settings;
mod state;
mod tabs;
mod view;

pub use api::*;

use gpui_kit::App;
use kernel::chat::{self as model, Chats};
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::dock::{
    self, close_docs_where, focus_blocked, open_views, register_chat_visibility, unmount_where,
};
use crate::shell::popups::alerts;

fn register_dock(cx: &mut App) {
    dock::register_doc(cx, "chat", tabs::ChatDocs);
    dock::register_live_work(cx, "chat", tabs::live_in);
    register_chat_visibility(cx, visibility);
    cx.set_global(crate::notices::ChatBack(open::bring_back));
}

/// Closes the places of chats that ended on their machine, or stand in another tab.
fn close_late(cx: &mut App) {
    close_docs_where(view::is_settled, cx);
}

/// Makes room for chats of other machines that have come, or come again.
fn unmount_outdated(cx: &mut App) {
    view::hand_on_outdated(cx);
    unmount_where(view::outdated, cx);
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    crate::settings::register_page_after(cx, "agents", "chat", "New missions", settings::page);
    register_dock(cx);
    // A chat that ended closes its tab, but in an archived session, whose tabs reopen on Resume.
    cx.observe_global::<Chats>(|cx| {
        let redirects: Vec<_> = model::locals(cx)
            .filter(|c| c.read(cx).has_archived_redirect())
            .cloned()
            .collect();
        let mut open_after = Vec::new();
        let kept = redirects.iter().any(|c| session::has_draft(c, cx));
        for chat in redirects {
            let scope = chat.read(cx).scope().clone();
            let session = chat
                .read(cx)
                .owner()
                .map_or(detached_core::sessions::MAIN, |(_, id)| id)
                .to_owned();
            let redirect = chat.update(cx, |c, _| c.take_archived_redirect());
            model::close(&chat, cx);
            if let Some(r) = redirect {
                open_after.push((scope, session, r));
            }
        }
        unmount_where(
            |v, cx| {
                view::ended(v, cx)
                    .is_some_and(|c| !c.read(cx).was_redirected() && tabs::archived(&c, cx))
            },
            cx,
        );
        close_docs_where(|v, cx| view::ended(v, cx).is_some(), cx);
        if !open_after.is_empty() {
            cx.defer(move |cx| {
                for (scope, session, r) in open_after {
                    let w = Workspace::get(cx);
                    if *w.scope().id() == scope && w.session_id() == session {
                        open::open_gone_in_archive(
                            (scope, session),
                            r.repo,
                            r.provider,
                            r.id,
                            Some(r.title),
                            cx,
                        );
                    }
                }
                if kept {
                    let kept = "What you wrote is kept with the chat until its folder is back.";
                    kernel::activity::say(kept, false, cx);
                }
            });
        }
    })
    .detach();
    // A mission of another machine tells its end too; what it is when it first comes is no news.
    cx.observe_global::<Chats>(|cx| {
        unmount_outdated(cx);
        for chat in model::mirrors(cx).cloned().collect::<Vec<_>>() {
            session::track(&chat, cx);
        }
    })
    .detach();
    cx.on_system_notification_response(notification_response);
    vec![
        // A mission has one chat; a second one only stands in All repositories.
        actions::register_when(
            cx,
            "agent.chat",
            |cx| {
                Workspace::get(cx).session_id() == detached_core::sessions::MAIN
                    || dock::chat(cx).is_none()
            },
            |_, cx| new_session_chat(cx),
        ),
        actions::register(cx, "agent.chatInRepo", open::new_mission_here),
        actions::register_when(
            cx,
            "chat.stop",
            |cx| open::active_stoppable(cx).is_some(),
            |window, cx| {
                if let Some(chat) = open::active_stoppable(cx) {
                    stop(&chat, window, cx);
                }
            },
        ),
    ]
}

/// Shows the chat a clicked system notification names.
fn notification_response(r: gpui_kit::SystemNotificationResponse, cx: &mut App) {
    if alerts::notification_response(&r.tag, cx) {
        return;
    }
    let Some(target) = r
        .tag
        .strip_prefix("chat:")
        .or_else(|| r.tag.strip_prefix("waiting-chat:"))
    else {
        return;
    };
    let Ok((host, id)) = serde_json::from_str::<(Option<String>, String)>(target) else {
        return;
    };
    let find = move |cx: &App| match &host {
        Some(host) => model::by_host_id(host, &id, cx),
        None => model::locals(cx)
            .find(|chat| chat.read(cx).id() == id)
            .cloned(),
    };
    let scope = find(cx).map(|chat| chat.read(cx).scope().clone());
    let show = move |cx: &mut App| {
        if let Some(chat) = find(cx) {
            show_chat(&chat, cx);
        }
    };
    alerts::come_forward(scope.as_ref(), show, cx);
}
