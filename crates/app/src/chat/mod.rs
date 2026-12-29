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
use crate::dock::{self, close_docs_where, focus_blocked, register_chat_visibility, unmount_where};

fn register_dock(cx: &mut App) {
    dock::register_doc(cx, "chat", tabs::ChatDocs);
    dock::register_live_work(cx, "chat", live);
    register_chat_visibility(cx, visibility);
    cx.set_global(crate::notices::ChatBack(open::bring_back));
}

/// Closes the places of chats that ended on their machine, or stand in another tab.
fn close_late(cx: &mut App) {
    close_docs_where(view::is_settled, cx);
}

fn track_all(cx: &mut App) {
    let chats: Vec<_> = model::locals(cx)
        .chain(model::mirrors(cx))
        .cloned()
        .collect();
    for chat in chats {
        session::track(&chat, cx);
    }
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
        for chat in redirects {
            let redirect = chat.update(cx, |c, _| c.take_archived_redirect());
            model::close(&chat, cx);
            if let Some(r) = redirect {
                open_after.push(r);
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
                for r in open_after {
                    open::open_gone_in_archive(r.repo, r.provider, r.id, Some(r.title), cx);
                }
            });
        }
    })
    .detach();
    track_all(cx);
    // Every chat tells its end; what it is when it first comes is no news.
    cx.observe_global::<Chats>(|cx| {
        unmount_where(view::outdated, cx);
        track_all(cx);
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
    if crate::shell::popups::alerts::notification_response(&r.tag, cx) {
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
    crate::shell::popups::alerts::come_forward(scope.as_ref(), show, cx);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::TestAppContext;
    use kernel::ui_state;

    use super::*;

    #[gpui_kit::test]
    fn kernel_created_local_chats_are_tracked(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        let repo = dir.path().display().to_string();
        cx.executor().allow_parking();
        let before = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            model::local("ws".into(), "m1".into(), repo.clone(), 0, vec![], cx)
        });
        cx.update(crate::register);
        let after = cx.update(|cx| model::local("ws".into(), "m1".into(), repo, 1, vec![], cx));
        cx.run_until_parked();
        assert!(before.read_with(cx, |c, _| c.has_box));
        assert!(after.read_with(cx, |c, _| c.has_box));
        cx.update(kernel::end);
        cx.run_until_parked();
    }
}
