//! What other verticals and tests call on `chat`.

pub(crate) use super::open::history::{
    ConversationHistory, SessionChat, chats_of, history_menu, history_places, rename,
    session_history, worker_reports,
};
pub(crate) use super::open::{
    answer, choose_repo_chat, command, confirm_stop, connected, foreground_worker,
    fresh_session_chat, new_mission, new_mission_with, new_session_chat, new_worktree_chat,
    open_chat, open_in_host, route, say, send_to_host_session, show_chat, show_owned, show_scoped,
    stop, tab_session, worktree_repo,
};
pub use super::open::{ask, compose, new_chat, resume, session, show};
#[cfg(target_os = "macos")]
pub(crate) use super::tabs::unseen_count;
pub(crate) use super::tabs::{
    Tab, alert_waiting, attach_external_doc, chat_place, ensure_session_chat, observe_open,
    session_primary, session_tabs, state_icon, tab_title, tabs, title_with_topic, visibility,
    with_untabbed,
};
pub use super::tabs::{find, forget, label, live, name_of, open};
pub(crate) use super::view::{
    ChatView, ask_diff_in, ask_input, diff_text, render_diff, tool_summary_in, tool_title_in,
};
pub(crate) use kernel::chat::provider_config;
pub use kernel::chat::{Chat, State, done, provider, providers};
