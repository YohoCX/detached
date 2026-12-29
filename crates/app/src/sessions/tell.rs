//! A message to the mission's agent from outside of its chat.

use detached_core::sessions::MAIN;
use gpui_kit::{App, Entity, Task};
use kernel::activity;
use kernel::calls::ChatAction;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::chat::{self, Chat, State};

/// Sends `prompt` in the mission's chat, which is made when there is none, and shows it; true
/// once the machine of the chat has it.
pub(super) fn tell(prompt: String, cx: &mut App) -> Task<bool> {
    let Some((workspace, session, local)) = ready_place(cx) else {
        return Task::ready(false);
    };
    if !local {
        return tell_there(prompt, cx);
    }
    let chat = chat::ensure_session_chat(cx).map(|(.., chat)| chat);
    let mine = chat.filter(|chat| session == MAIN || chat.read(cx).owned_by(&workspace, &session));
    send_here(mine, prompt, cx)
}

/// Sends `prompt` to a chat of `MAIN` that has all repositories or `repo`, else opens one on `repo`.
pub(super) fn tell_repo(repo: String, prompt: String, cx: &mut App) -> Task<bool> {
    let Some((workspace, _, local)) = ready_place(cx) else {
        return Task::ready(false);
    };
    let target = repo_chat(&workspace, &repo, cx);
    if !local {
        return match target {
            Some(chat) => send_there(&chat, prompt, cx),
            None => chat::open_there(Some(repo), Some(prompt), cx),
        };
    }
    match target {
        Some(chat) => send_here(Some(chat), prompt, cx),
        None => {
            chat::ask(repo, prompt, cx);
            Task::ready(true)
        }
    }
}

fn ready_place(cx: &mut App) -> Option<(String, String, bool)> {
    let w = Workspace::get(cx);
    let Some(workspace) = w.id().map(String::from) else {
        activity::say("Nothing was sent: no workspace is open", false, cx);
        return None;
    };
    if w.switching() {
        activity::say("Nothing was sent while switching workspaces", false, cx);
        return None;
    }
    Some((
        workspace,
        w.session_id().to_owned(),
        w.scope().id().is_local(),
    ))
}

fn repo_chat(workspace: &str, repo: &str, cx: &App) -> Option<Entity<Chat>> {
    let w = Workspace::get(cx);
    let key = w.path_key(repo);
    let fits =
        |c: &Chat| c.owned_by(workspace, MAIN) && (c.all_repos || w.path_key(&c.repo) == key);
    if let Some(Doc::Chat { repo: at, n }) = w.shown()
        && let Some(c) = chat::find(at, *n, cx)
        && fits(c.read(cx))
    {
        return Some(c);
    }
    let mine: Vec<_> = chat::open(cx)
        .into_iter()
        .filter(|(.., c)| fits(c.read(cx)))
        .map(|(.., c)| c)
        .collect();
    mine.iter()
        .find(|c| matches!(c.read(cx).state(cx), State::Waiting | State::Working))
        .or_else(|| mine.first())
        .cloned()
}

fn send_here(chat: Option<Entity<Chat>>, prompt: String, cx: &mut App) -> Task<bool> {
    let sent = chat.filter(|chat| chat.update(cx, |chat, cx| chat.send(prompt, cx)));
    match &sent {
        Some(chat) => chat::show_chat(chat, cx),
        None => activity::say("The chat could not take the message", true, cx),
    }
    Task::ready(sent.is_some())
}

/// `tell`, with the mission on another machine.
fn tell_there(prompt: String, cx: &mut App) -> Task<bool> {
    let Some((.., chat)) = chat::session_primary(cx) else {
        return chat::open_there(None, Some(prompt), cx);
    };
    send_there(&chat, prompt, cx)
}

fn send_there(chat: &Entity<Chat>, prompt: String, cx: &mut App) -> Task<bool> {
    let action = ChatAction::Prompt {
        receipt: detached_core::backend::random(),
        prompt: prompt.into(),
        waits: false,
    };
    let told = chat::try_command(chat, action, cx);
    if chat::connected(chat.read(cx), cx) {
        chat::show_chat(chat, cx);
    }
    told
}
