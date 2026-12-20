//! The chats with the agent in the main area, any number per repo or folder, each on its own
//! sessions.

mod api;
pub mod board;
mod list;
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

use crate::actions::{self, Registration};
use crate::dock::{self, AppSpec};

pub fn register(cx: &mut App) -> Vec<Registration> {
    crate::settings::register_page_after(cx, "agents", "chat", "Chat", settings::page);
    // Saved layouts still resolve the Chats tool by name.
    let chats = AppSpec {
        name: "chats",
        id: "tab.chats",
        title: "Chats",
        action: None,
        view: |w, cx| cx.new(|cx| list::ChatList::new(w, cx)).into(),
        shown: None,
        repo: None,
    };
    dock::register_app(cx, chats);
    dock::register_doc(cx, "chat", tabs::ChatDocs);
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
            title: "Chat composer",
            steps: vec![crate::tour::Step {
                target: "chat.composer",
                title: "Chat composer & controls",
                body: "Write prompts here. Use the controls below the prompt to switch model, reasoning effort, and permissions.",
                chord: Some(crate::tour::Chord::Action("agent.chat")),
                prepare: Some(prepare_chat),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "main-chat",
            since: "0.9.3",
            welcome: false,
            order: 40,
            title: "Main session chat",
            steps: vec![
                crate::tour::Step {
                    target: "sessions.row.main",
                    title: "Chat without picking a repo",
                    body: "In Main checkouts, New chat starts right away at your workspace root—no repo picker first. The agent reads your workspace and picks repos itself.",
                    chord: Some(crate::tour::Chord::Action("agent.chat")),
                    prepare: Some(crate::tour::prepare_overview),
                },
                crate::tour::Step {
                    target: "chat.composer",
                    title: "New chat in a repo…",
                    body: "When you want a chat tied to one checkout, right-click Main checkouts or run \"New chat in a repo…\" from Find Action.",
                    chord: Some(crate::tour::Chord::Action("action.find")),
                    prepare: Some(prepare_chat),
                },
            ],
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
        actions::register(
            cx,
            "agent.chat",
            "New chat",
            actions::Group::View,
            |_, cx| new_session_chat(cx),
        ),
        actions::register(
            cx,
            "agent.chatInRepo",
            "New chat in a repo…",
            actions::Group::View,
            choose_repo_chat,
        ),
        actions::register(
            cx,
            "panel.chats",
            "Find chats",
            actions::Group::View,
            |w, cx| {
                actions::dispatch(w, cx, "session.switch");
            },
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
    if crate::shell::popups::waiting_hud::notification_response(&r.tag, cx) {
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
