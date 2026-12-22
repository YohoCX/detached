//! What other verticals and tests call on `chat`.

pub(crate) use super::menu::{chat_items, restart};
pub(crate) use super::open::history::{
    SessionChat, chats_of, history_menu, history_places, rename, session_history, worker_reports,
};
pub(crate) use super::open::{
    answer, choose_repo_chat, command, confirm_stop, connected, foreground_worker,
    fresh_session_chat, go_on, new_mission, new_mission_with, new_session_chat, new_worktree_chat,
    route, send_to_host_session, show_chat, show_owned, show_scoped, stop, tab_session,
    worktree_repo,
};
pub use super::open::{ask, compose, new_chat, resume, session, show};
pub(crate) use super::session::continue_in_terminal;
#[cfg(target_os = "macos")]
pub(crate) use super::tabs::unseen_count;
pub(crate) use super::tabs::{
    Tab, alert_waiting, attach_external_doc, chat_place, ensure_session_chat, observe_open,
    session_primary, session_tabs, state_icon, tabs, visibility, with_untabbed,
};
pub use super::tabs::{find, forget, label, live, name_of, open};
pub(crate) use super::view::{
    ask_diff_in, ask_input, diff_text, render_diff, tool_summary_in, tool_title_in,
};
pub(crate) use kernel::chat::provider_config;
pub use kernel::chat::{Chat, State, done, provider, providers};
