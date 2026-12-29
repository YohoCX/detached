use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use detached_core::adapters::default_provider;
use detached_core::chat_settings::Choices;
use detached_core::error::Result;
use detached_core::sessions::MAIN;
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Entity, Global, Subscription, Task};

use super::Chat;
use super::settings::defaults;
use crate::blocking;
use crate::calls::ScopeId;
use crate::session;
use crate::workspace::Workspace;

#[derive(Default)]
pub struct Chats {
    pub(super) chats: HashMap<ScopeId, BTreeMap<String, Entity<Chat>>>,
    numbers: HashMap<(ScopeId, String), u32>,
}

impl Global for Chats {}

#[derive(Default)]
pub(super) struct HostChats;

impl Global for HostChats {}

pub(crate) fn observe_host(cx: &mut App, mut wake: impl FnMut() + 'static) -> Subscription {
    cx.observe_global::<HostChats>(move |_| wake())
}

/// Something moved that only a connected machine must hear of now.
pub(crate) fn wake_host(cx: &mut App) {
    cx.default_global::<HostChats>();
}

pub fn all<'a>(scope: &ScopeId, cx: &'a App) -> impl Iterator<Item = &'a Entity<Chat>> {
    cx.try_global::<Chats>()
        .and_then(|chats| chats.chats.get(scope))
        .into_iter()
        .flat_map(|chats| chats.values())
}

pub fn locals(cx: &App) -> impl Iterator<Item = &Entity<Chat>> {
    cx.try_global::<Chats>()
        .into_iter()
        .flat_map(|chats| &chats.chats)
        .filter(|(scope, _)| scope.is_local())
        .flat_map(|(_, chats)| chats.values())
}

pub fn mirrors(cx: &App) -> impl Iterator<Item = &Entity<Chat>> {
    cx.try_global::<Chats>()
        .into_iter()
        .flat_map(|chats| &chats.chats)
        .filter(|(scope, _)| !scope.is_local())
        .flat_map(|(_, chats)| chats.values())
}

pub fn by_host_id(host: &str, id: &str, cx: &App) -> Option<Entity<Chat>> {
    cx.try_global::<Chats>()?
        .chats
        .iter()
        .filter(|(scope, _)| {
            matches!(&scope.machine, crate::calls::Machine::Host(h) if h == host)
                && Workspace::get(cx).scope_in(scope).is_some()
        })
        .find_map(|(_, chats)| chats.get(id))
        .cloned()
}

/// Session `workset`'s chat on `repo` numbered `n`; a chat without an owner is Main's.
pub fn find(scope: &ScopeId, workset: &str, repo: &str, n: u32, cx: &App) -> Option<Entity<Chat>> {
    all(scope, cx)
        .find(|chat| {
            let chat = chat.read(cx);
            chat.repo == repo
                && chat.number == n
                && chat.owner().map_or(MAIN, |(_, id)| id) == workset
        })
        .cloned()
}

/// Whether no chat in use has the number `n`.
pub(super) fn is_free(scope: &ScopeId, workset: &str, repo: &str, n: u32, cx: &App) -> bool {
    find(scope, workset, repo, n, cx).is_none_or(|chat| chat.read(cx).untouched(cx))
}

pub fn by_id(scope: &ScopeId, id: &str, cx: &App) -> Option<Entity<Chat>> {
    cx.try_global::<Chats>()?.chats.get(scope)?.get(id).cloned()
}

pub(crate) fn next_number(scope: &ScopeId, repo: &str, cx: &App) -> u32 {
    cx.try_global::<Chats>()
        .and_then(|all| all.numbers.get(&(scope.clone(), repo.to_owned())))
        .copied()
        .unwrap_or(0)
}

pub fn local(
    workspace: String,
    workset: String,
    repo: String,
    n: u32,
    checkouts: Vec<RepoInfo>,
    cx: &mut App,
) -> Entity<Chat> {
    let scope = ScopeId::local(workspace.clone());
    if let Some(chat) = find(&scope, &workset, &repo, n, cx) {
        return chat;
    }
    let next = cx
        .default_global::<Chats>()
        .numbers
        .entry((scope.clone(), repo.clone()))
        .or_default();
    *next = (*next).max(n.saturating_add(1));
    let owner = (!workspace.is_empty()).then_some((workspace, workset));
    let (provider, choices) = defaults(cx).unwrap_or((default_provider(), Choices::default()));
    let chat = cx.new(|_| Chat::new(scope.clone(), repo, n, owner, checkouts, provider, choices));
    let mut last = chat.read(cx).summary(cx);
    cx.observe(&chat, move |chat, cx| {
        wake_host(cx);
        let next = chat.read(cx).summary(cx);
        if next != last {
            last = next;
            cx.global_mut::<Chats>();
        }
    })
    .detach();
    insert(scope, chat.clone(), cx);
    chat
}

pub(super) fn insert(scope: ScopeId, chat: Entity<Chat>, cx: &mut App) {
    let id = chat.read(cx).id.clone();
    cx.default_global::<Chats>()
        .chats
        .entry(scope)
        .or_default()
        .insert(id, chat);
    wake_host(cx);
}

/// What was written in it and waits is put by with its conversation.
pub fn close(chat: &Entity<Chat>, cx: &mut App) {
    let data = chat.read(cx);
    if data.is_mirror() {
        return;
    }
    let (scope, id) = (data.scope.clone(), data.id.clone());
    if let Some(chats) = cx.default_global::<Chats>().chats.get_mut(&scope) {
        chats.remove(&id);
    }
    wake_host(cx);
    chat.update(cx, |chat, cx| {
        let said = chat.conversation(cx).map(str::to_owned);
        if let Some(id) = said.filter(|_| !chat.put_away(cx)) {
            chat.put_by(&id, cx);
        }
        chat.end(cx);
        chat.forget_kept(cx);
    });
}

/// Stops any running agent, puts what was said in History, and closes the chat.
pub(crate) fn end(chat: &Entity<Chat>, cx: &mut App) -> Task<Result<()>> {
    let data = chat.read(cx);
    if data.terminal {
        return Task::ready(Err(detached_core::error::Error::Other(
            "The conversation is in a terminal now".into(),
        )));
    }
    let had = data.conversation(cx).map(str::to_owned);
    if !data.busy(cx) {
        return finish_end(chat.clone(), had, cx);
    }
    let chat = chat.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let works = cx.update(|cx| chat.read(cx).sessions.clone());
            crate::workset::end_agents(works, cx).await;
            let done = cx.update(|cx| {
                let data = chat.read(cx);
                if data.busy(cx) || data.terminal {
                    return Task::ready(Err(detached_core::error::Error::Other(
                        "Stop the chat before changing its history".into(),
                    )));
                }
                let said = data.conversation(cx).map(str::to_owned).or(had);
                finish_end(chat.clone(), said, cx)
            });
            done.await
        },
    )
}

fn finish_end(chat: Entity<Chat>, said: Option<String>, cx: &mut App) -> Task<Result<()>> {
    match said {
        Some(id) => {
            let done = session::archive(id, true, cx);
            crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    done.await?;
                    cx.update(|cx| {
                        let data = chat.read(cx);
                        if !data.busy(cx) && !data.terminal {
                            close(&chat, cx);
                        }
                    });
                    Ok(())
                },
            )
        }
        None => {
            close(&chat, cx);
            session::history_changed(cx);
            Task::ready(Ok(()))
        }
    }
}

pub fn close_under(scope: &ScopeId, roots: Vec<(PathBuf, PathBuf)>, cx: &mut App) {
    close_under_task(scope, roots, cx).detach();
}

pub(crate) fn close_under_task(
    scope: &ScopeId,
    roots: Vec<(PathBuf, PathBuf)>,
    cx: &mut App,
) -> Task<Vec<String>> {
    if roots.is_empty() {
        return Task::ready(vec![]);
    }
    let folders = roots.clone();
    crate::pty::close_where(cx, move |place| {
        let mut under = folders.iter();
        under.any(|(root, real)| place.cwd.starts_with(root) || place.cwd.starts_with(real))
    });
    let mut matched = Vec::new();
    let mut unmatched = Vec::new();
    for chat in all(scope, cx) {
        let repo = &chat.read(cx).repo;
        let path = Path::new(repo);
        if roots
            .iter()
            .any(|(r, real_r)| path.starts_with(r) || path.starts_with(real_r))
        {
            matched.push(chat.clone());
        } else {
            unmatched.push((chat.downgrade(), repo.clone()));
        }
    }
    let mut closed = Vec::new();
    for chat in &matched {
        closed.extend(chat.read(cx).session_ids(cx));
        close(chat, cx);
    }
    if unmatched.is_empty() {
        return Task::ready(closed);
    }
    let check = blocking::run(cx, move || {
        unmatched
            .into_iter()
            .filter(|(_, repo)| {
                let real = detached_core::os::real(Path::new(repo));
                roots.iter().any(|(_, real_r)| real.starts_with(real_r))
            })
            .map(|(chat, _)| chat)
            .collect::<Vec<_>>()
    });
    crate::spawn_or(cx, Vec::new, async move |cx| {
        let to_close = check.await;
        cx.update(|cx| {
            for chat in to_close {
                if let Some(chat) = chat.upgrade() {
                    closed.extend(chat.read(cx).session_ids(cx));
                    close(&chat, cx);
                }
            }
        });
        closed
    })
}

pub fn close_workspace(workspace: &str, cx: &mut App) {
    let scope = ScopeId::local(workspace.into());
    let chats: Vec<_> = all(&scope, cx).cloned().collect();
    for c in &chats {
        close(c, cx);
    }
    if cx.has_global::<Chats>() {
        let all = cx.global_mut::<Chats>();
        all.chats.remove(&scope);
        all.numbers.retain(|(s, _), _| s != &scope);
    }
}
