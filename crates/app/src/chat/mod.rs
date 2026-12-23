//! The chats with the agent in the main area, any number per repo or folder, each on its own
//! sessions.

mod api;
pub mod board;
mod list;
pub(crate) mod menu;
mod open;
mod session;
mod settings;
mod state;
mod tabs;
mod view;

pub use api::*;

use gpui_kit::{App, AppContext, Window};
use kernel::chat::{self as model, Chats};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::dock;
use crate::panel::{self, Shelf, ToolSpec};

fn chat_new_tab_items(menu: ui::DrawnMenu, target: dock::PaneTarget, cx: &App) -> ui::DrawnMenu {
    let w = kernel::workspace::Workspace::get(cx);
    let named = w.session_id() != detached_core::sessions::MAIN;
    let has_writable = w.session_repos().iter().any(|r| !r.read_only);
    menu.item_if(named || has_writable, "New chat", move |w, cx| {
        target.focus(w, cx);
        new_session_chat(cx);
    })
    .item_if(has_writable, "New chat in a repo…", move |w, cx| {
        target.choose_checkout(
            "Choose checkout for new chat",
            true,
            |repo, _, cx| {
                new_chat(repo, cx);
            },
            w,
            cx,
        );
    })
}

fn register_dock(cx: &mut App) {
    // Saved layouts still resolve the Chats tool by name.
    let chats = ToolSpec {
        name: "chats",
        id: "tab.chats",
        title: "Chats",
        icon: kit::basis::Icon::Chat,
        shelf: Shelf::Hidden,
        action: None,
        badge: None,
        view: |w, cx| cx.new(|cx| list::ChatList::new(w, cx)).into(),
        shown: None,
        repo: None,
    };
    panel::register_tool(cx, chats);
    dock::register_doc(cx, "chat", tabs::ChatDocs);
    dock::register_live_work(cx, "chat", live);
    dock::register_chat_visibility(cx, visibility);
    dock::register_new_tab(cx, "chat.session", 30, chat_new_tab_items);
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    crate::settings::register_page_after(cx, "agents", "chat", "New missions", settings::page);
    register_dock(cx);
    let prepare_chat = |window: &mut Window, cx: &mut App| {
        crate::tour::prepare_session(window, cx);
        if let Some((repo, n, _)) = ensure_session_chat(cx) {
            dock::open_doc(Doc::Chat { repo, n }, false, window, cx);
        }
    };
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "chat",
            since: "0.9.0",
            welcome: true,
            order: 40,
            title: "The message box",
            steps: vec![crate::tour::Step {
                target: "chat.composer",
                title: "The message box",
                body: "Say here what to do next. Below the text stand the model with its effort and how the agent works.",
                chord: Some(crate::tour::Chord::Action("agent.chat")),
                prepare: Some(prepare_chat),
            }],
        },
    );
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
        dock::unmount_where(
            |v, cx| {
                view::ended(v, cx)
                    .is_some_and(|c| !c.read(cx).was_redirected() && tabs::archived(&c, cx))
            },
            cx,
        );
        dock::close_docs_where(|v, cx| view::ended(v, cx).is_some(), cx);
        if !open_after.is_empty() {
            cx.defer(move |cx| {
                for r in open_after {
                    open::open_gone_in_archive(r.repo, r.provider, r.id, Some(r.title), cx);
                }
            });
        }
    })
    .detach();
    cx.on_system_notification_response(notification_response);
    vec![
        // A mission has one chat; a second one only stands among the main checkouts.
        actions::register_when(
            cx,
            "agent.chat",
            "New Chat in Main Checkouts",
            actions::Group::View,
            |cx| {
                Workspace::get(cx).session_id() == detached_core::sessions::MAIN
                    || dock::chat(cx).is_none()
            },
            |_, cx| new_session_chat(cx),
        ),
        actions::register(
            cx,
            "agent.chatInRepo",
            "New Mission Here",
            actions::Group::View,
            open::new_mission_here,
        ),
        actions::register_when(
            cx,
            "chat.stop",
            "Stop Agent",
            actions::Group::View,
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
    let shown = crate::owner::show(crate::owner::current_display(), cx);
    kernel::spawn(cx, async move |cx| {
        let result = shown.await;
        cx.update(|cx| {
            if let Err(err) = result {
                kernel::activity::say(err.to_string(), true, cx);
                return;
            }
            let chat = match host {
                Some(host) => model::by_host_id(&host, &id, cx),
                None => model::locals(cx)
                    .find(|chat| chat.read(cx).id() == id)
                    .cloned(),
            };
            if let Some(chat) = chat {
                show_chat(&chat, cx);
            }
        });
    })
    .detach();
}
