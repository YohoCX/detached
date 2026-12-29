use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use detached_core::adapters::Provider;
use detached_core::backend::{Kind, Spec};
use detached_core::chat_index::{self, Entry, Home};
use detached_core::chat_settings::Choices;
use detached_core::error::{Error, Result};
use gpui::{App, Context, Entity, Global, Task};

use super::registry::{Chats, wake_host};
use super::settings::provider;
use super::{ArchivedChat, Chat};
use crate::blocking;
use crate::calls::ScopeId;
use crate::session::{self, Session};
use crate::workspace::Workspace;

/// The host's chat index, loaded at start and kept in step with the writes made here.
#[derive(Default)]
struct Index {
    all: Option<BTreeMap<String, Entry>>,
    real_cwds: HashMap<String, PathBuf>,
    revision: u64,
    history: u64,
    failed: bool,
    pending: Option<Task<()>>,
    /// Runs once the index has the last change.
    waiting: Vec<Then>,
}

impl Global for Index {}

type Then = Box<dyn FnOnce(&mut App)>;

pub(crate) fn init(cx: &mut App) {
    super::renew::init(cx);
    super::settings::init(cx);
    load_index(cx);
    let started = std::time::SystemTime::now();
    when_indexed(cx, move |cx| super::kept::init(started, cx));
    cx.observe_global::<session::HistoryRevision>(load_index)
        .detach();
}

fn load_index(cx: &mut App) {
    let core = crate::core(cx).clone();
    update_index(cx, move || Ok(chat_index::index(&core)));
}

fn update_index(
    cx: &mut App,
    edit: impl FnOnce() -> Result<BTreeMap<String, Entry>> + Send + 'static,
) {
    let history = cx
        .try_global::<session::HistoryRevision>()
        .map_or(0, |h| h.0);
    let index = cx.default_global::<Index>();
    index.revision += 1;
    let revision = index.revision;
    let previous = index.pending.take();
    let task = crate::spawn(cx, async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    let all = edit()?;
                    let real_cwds = all
                        .values()
                        .filter_map(|e| e.cwd.as_deref())
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .map(|cwd| (cwd.to_owned(), detached_core::os::real(Path::new(cwd))))
                        .collect();
                    Ok::<_, Error>((all, real_cwds))
                })
            })
            .await;
        cx.update(|cx| {
            let latest = {
                let index = cx.default_global::<Index>();
                let latest = index.revision == revision;
                if latest {
                    index.pending = None;
                }
                latest
            };
            match result {
                Ok((all, real_cwds)) => {
                    let index = cx.default_global::<Index>();
                    if !latest && index.all.is_some() {
                        return;
                    }
                    index.all = Some(all);
                    index.real_cwds = real_cwds;
                    index.history = index.history.max(history);
                    index.failed = false;
                }
                Err(e) => {
                    let index = cx.default_global::<Index>();
                    index.failed = true;
                    index.history = index.history.max(history);
                    crate::activity::say(format!("Could not save the chat's place: {e}"), true, cx);
                }
            }
            if latest {
                let waiting = std::mem::take(&mut cx.default_global::<Index>().waiting);
                for run in waiting {
                    run(cx);
                }
            }
            cx.default_global::<Chats>();
            wake_host(cx);
        });
    });
    cx.default_global::<Index>().pending = Some(task);
}

pub(super) fn index(cx: &App) -> Option<&BTreeMap<String, Entry>> {
    cx.try_global::<Index>()?.all.as_ref()
}

/// Whether the local chat index finished its first read.
pub fn indexed(cx: &App) -> bool {
    cx.try_global::<Index>()
        .is_some_and(|i| i.all.is_some() || i.failed)
}

/// Ownership recorded in the local index, when the conversation has an entry.
pub fn history_owned(id: &str, provider: &str, cx: &App) -> Option<bool> {
    index(cx)?
        .get(id)
        .map(|e| e.owner.as_deref() == Some(provider))
}

/// The title the owner or the agent gave conversation `id`.
pub fn title_of<'a>(id: &str, cx: &'a App) -> Option<&'a str> {
    index(cx)?.get(id)?.title.as_deref()
}

pub fn entry_title<'a>(id: &str, cx: &'a App) -> Option<&'a str> {
    let e = index(cx)?.get(id)?;
    e.title
        .as_deref()
        .or_else(|| e.home.as_ref()?.title.as_deref())
}

/// How full the context of conversation `id` was after its last answer.
pub(crate) fn context_of(id: &str, cx: &App) -> Option<(u64, u64)> {
    index(cx)?.get(id)?.context
}

/// Whether `repo` is gone on disk; brand-new scratch chats in an active session create on send.
fn folder_gone(repo: &str, has_conversation: bool, cx: &App) -> bool {
    let path = Path::new(repo);
    if path.is_dir() {
        return false;
    }
    if !has_conversation
        && let Some((ws, id)) = detached_core::sessions::chat_owner(crate::core(cx), repo)
    {
        let sets = Workspace::get(cx).sessions_in(&ScopeId::local(ws.into()));
        if let Some(set) = sets.iter().find(|s| s.id == id) {
            return !set.visible();
        }
        if let Some(root) = detached_core::sessions::chat_root(crate::core(cx), ws, id)
            && root.parent().is_some_and(Path::is_dir)
        {
            return false;
        }
    }
    true
}

fn archived_at_in(
    index: &Index,
    workspace: &str,
    session: &str,
    repo: &str,
    repo_real: Option<&Path>,
    tab: u32,
) -> Option<ArchivedChat> {
    let all = index.all.as_ref()?;
    let to_archived = |id: &String, e: &Entry| -> Option<ArchivedChat> {
        let p = agent(e)?;
        if e.deleted_by.iter().any(|d| d == p) {
            return None;
        }
        let title = e
            .title
            .clone()
            .or_else(|| e.home.as_ref()?.title.clone())
            .unwrap_or_else(|| "Earlier chat".into());
        Some(ArchivedChat {
            repo: repo.into(),
            provider: provider(p),
            id: id.clone(),
            title,
            archived: e.archived,
        })
    };
    let same_home = |e: &Entry| {
        e.home
            .as_ref()
            .is_some_and(|h| h.workspace == workspace && h.session == session)
    };
    let same_cwd = |e: &Entry| {
        let Some(cwd) = e.cwd.as_deref() else {
            return false;
        };
        if cwd == repo {
            return true;
        }
        repo_real.is_some_and(|real| index.real_cwds.get(cwd).is_some_and(|r| r == real))
    };
    if let Some(found) = all
        .iter()
        .filter(|(_, e)| {
            same_home(e) && e.home.as_ref().and_then(|h| h.tab) == Some(tab) && same_cwd(e)
        })
        .find_map(|(id, e)| to_archived(id, e))
    {
        return Some(found);
    }
    all.iter()
        .filter(|(_, e)| (same_home(e) || e.home.is_none()) && same_cwd(e))
        .max_by_key(|(_, e)| e.home.as_ref().map_or(0, |h| h.at))
        .and_then(|(id, e)| to_archived(id, e))
}

fn has_archived_candidate(index: &Index, workspace: &str, session: &str) -> bool {
    index.all.as_ref().is_some_and(|all| {
        all.values().any(|e| {
            e.cwd.is_some()
                && e.home
                    .as_ref()
                    .is_none_or(|h| h.workspace == workspace && h.session == session)
        })
    })
}

/// Pure in-memory archive lookup using exact `cwd` or an already-cached real path.
pub fn archived_at_cached(
    workspace: &str,
    session: &str,
    repo: &str,
    tab: u32,
    cx: &App,
) -> Option<ArchivedChat> {
    let index = cx.try_global::<Index>()?;
    let real = index.real_cwds.get(repo).map(PathBuf::as_path);
    archived_at_in(index, workspace, session, repo, real, tab)
}

/// Archive lookup that resolves `repo`'s canonical path on `blocking::run` when not cached.
pub fn archived_at(
    workspace: String,
    session: String,
    repo: String,
    tab: u32,
    cx: &App,
) -> Task<Option<ArchivedChat>> {
    let Some(index) = cx.try_global::<Index>() else {
        return Task::ready(None);
    };
    if let Some(found) = archived_at_in(
        index,
        &workspace,
        &session,
        &repo,
        index.real_cwds.get(&repo).map(PathBuf::as_path),
        tab,
    ) {
        return Task::ready(Some(found));
    }
    if index.real_cwds.contains_key(&repo) || !has_archived_candidate(index, &workspace, &session) {
        return Task::ready(None);
    }
    let path = repo.clone();
    let resolve = blocking::run(cx, move || detached_core::os::real(Path::new(&path)));
    crate::spawn_or(
        cx,
        || None,
        async move |cx| {
            let real = resolve.await;
            cx.update(|cx| {
                if !cx.has_global::<Index>() {
                    return None;
                }
                let found = {
                    let index = cx.global::<Index>();
                    archived_at_in(index, &workspace, &session, &repo, Some(&real), tab)
                };
                cx.global_mut::<Index>().real_cwds.insert(repo, real);
                found
            })
        },
    )
}

/// Whose conversation it is. The place of one may name the agent that was to take it over.
fn agent(e: &Entry) -> Option<&str> {
    let home = || e.home.as_ref()?.provider.as_deref();
    e.owner.as_deref().or_else(home)
}

/// The index's placed chats but archived ones, with the provider that shows each unless it
/// deleted it.
fn entries(cx: &App) -> impl Iterator<Item = (&String, &Entry, &Home, &'static Provider)> {
    index(cx).into_iter().flatten().filter_map(|(id, e)| {
        let home = e.home.as_ref().filter(|_| !e.archived)?;
        let p = agent(e)?;
        (!e.deleted_by.iter().any(|d| d == p)).then(|| (id, e, home, provider(p)))
    })
}

/// The conversations the index places in `workspace`'s `session`, newest first, as (id,
/// provider, folder, home).
pub fn placed<'a>(
    workspace: &str,
    session: &str,
    cx: &'a App,
) -> Vec<(&'a str, &'static Provider, &'a str, &'a Home)> {
    let mut all: Vec<_> = entries(cx)
        .filter(|(_, _, h, _)| h.workspace == workspace && h.session == session)
        .filter_map(|(id, e, h, p)| Some((id.as_str(), p, e.cwd.as_deref()?, h)))
        .collect();
    all.sort_by_key(|(.., h)| Reverse(h.at));
    all
}

/// How many earlier conversations a chat brings back at most.
const EARLIER: usize = 8;

/// The conversations the chat of `id` had before it, the first one first.
pub(crate) fn earlier_in(
    all: &BTreeMap<String, Entry>,
    id: &str,
) -> Vec<(&'static Provider, String, Option<String>)> {
    let mut found: Vec<(_, String, Option<String>)> = vec![];
    let mut after = all.get(id).and_then(|e| e.home.as_ref()?.after.as_deref());
    while let Some(prev) = after.filter(|_| found.len() < EARLIER)
        && prev != id
        && !found.iter().any(|(_, seen, _)| seen == prev)
        && let Some(e) = all.get(prev)
        && let Some(owner) = e.owner.as_deref()
        && !e.deleted_by.iter().any(|p| p == owner)
    {
        found.push((provider(owner), prev.into(), e.cwd.clone()));
        after = e.home.as_ref().and_then(|h| h.after.as_deref());
    }
    found.reverse();
    found
}

fn earlier(id: &str, cx: &App) -> Vec<(&'static Provider, String)> {
    index(cx)
        .map(|all| {
            earlier_in(all, id)
                .into_iter()
                .map(|(p, id, _)| (p, id))
                .collect()
        })
        .unwrap_or_default()
}

/// The number the chat of conversation `id` had here, unless another one took it.
pub(crate) fn number_of(
    id: &str,
    scope: &ScopeId,
    session: &str,
    folder: &str,
    cx: &App,
) -> Option<u32> {
    let all = placed(&scope.workspace, session, cx);
    let (.., home) = (all.into_iter()).find(|(at, _, cwd, _)| *at == id && *cwd == folder)?;
    let free = |n: &u32| super::registry::is_free(scope, session, folder, *n, cx);
    home.tab.filter(free)
}

/// Detached's own conversations of `session`, archived ones too, as (id, provider, folder).
pub fn owned_by(
    workspace: &str,
    session: &str,
    cx: &App,
) -> Vec<(String, &'static Provider, String)> {
    index(cx)
        .into_iter()
        .flatten()
        .filter_map(|(id, e)| {
            let (home, owner) = (e.home.as_ref()?, e.owner.as_deref()?);
            let cwd = e.cwd.clone()?;
            (home.workspace == workspace && home.session == session)
                .then(|| (id.clone(), provider(owner), cwd))
        })
        .collect()
}

/// Shows the conversation a restored tab showed in `chat`, now or once the index is loaded.
pub fn restore(chat: &Entity<Chat>, cx: &mut App) {
    let chat = chat.downgrade();
    when_indexed(cx, move |cx| {
        if let Some(chat) = chat.upgrade() {
            chat.update(cx, |chat, cx| {
                chat.rebind(cx);
                chat.take_back(cx);
            });
        }
    });
}

/// Runs `then` now, or once the index has the last change of the past chats.
pub fn when_indexed(cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    let history = cx
        .try_global::<session::HistoryRevision>()
        .map_or(0, |h| h.0);
    let index = cx.default_global::<Index>();
    if index.pending.is_none()
        && ((index.all.is_some() && index.history >= history) || index.failed)
    {
        then(cx);
    } else {
        index.waiting.push(Box::new(then));
    }
}

impl Chat {
    /// Writes where the conversation lives and its settings to the index, for a restart or a
    /// resume to find.
    pub(super) fn place(&mut self, cx: &mut Context<Self>) {
        let Some((workspace, session)) = self.owner.clone().filter(|_| !self.is_mirror()) else {
            return;
        };
        let last = self.sessions.iter().rev().find(|s| s.read(cx).id.is_some());
        // A conversation another agent goes on from keeps what was chosen for its own; until that
        // one has opened a new one, it carries the id of this one.
        let last = last.filter(|s| s.read(cx).spec.provider.id == self.provider.id);
        let Some(id) = last.and_then(|s| s.read(cx).resumes()) else {
            return;
        };
        let home = Home {
            workspace,
            session,
            provider: Some(self.provider.id.into()),
            tab: Some(self.number),
            mode: self.mode.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            all_repos: self.all_repos,
            disabled_plugins: self.disabled_plugins.clone(),
            after: self.before(&id, cx),
            ..Home::default()
        };
        if self.home.as_ref() == Some(&(id.clone(), home.clone())) || !self.shows(&id, cx) {
            return;
        }
        self.home = Some((id.clone(), home.clone()));
        let title = self.topic(cx).and_then(|t| t.lines().next());
        let home = Home {
            title: title.map(|t| t.chars().take(200).collect()),
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            ..home
        };
        let cwd = self.repo.clone();
        if let Some(all) = cx.default_global::<Index>().all.as_mut() {
            chat_index::place_in(all, &id, &cwd, home.clone());
        }
        let core = crate::core(cx).clone();
        update_index(cx, move || chat_index::place(&core, &id, &cwd, home));
    }

    /// The conversation it had before `id`.
    fn before(&self, id: &str, cx: &App) -> Option<String> {
        let ids = self.sessions.iter().rev();
        let mut ids = ids.filter_map(|s| s.read(cx).id.as_deref());
        ids.find(|other| *other != id).map(Into::into)
    }

    /// Writes how full the context is to the index, for a restart to say.
    pub(super) fn keep_context(&self, run: &Entity<Session>, cx: &mut Context<Self>) {
        let run = run.read(cx);
        let (Some(id), Some(context), false) = (run.id.clone(), run.usage, self.is_mirror()) else {
            return;
        };
        let index = cx.default_global::<Index>().all.as_mut();
        let Some(entry) = index
            .and_then(|all| all.get_mut(&id))
            .filter(|entry| entry.context != Some(context))
        else {
            return;
        };
        entry.context = Some(context);
        let core = crate::core(cx).clone();
        update_index(cx, move || chat_index::set_context(&core, &id, context));
    }

    /// Shows the conversation the index places in this chat's tab, as a restored tab does.
    pub(super) fn rebind(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() || !self.untouched(cx) {
            return;
        }
        let Some((workspace, session)) = self.owner() else {
            return;
        };
        if !Path::new(&self.repo).is_dir() {
            if let Some(archived) =
                archived_at_cached(workspace, session, &self.repo, self.number, cx)
            {
                if !archived.archived {
                    session::archive(archived.id.clone(), true, cx).detach();
                }
                self.archived_redirect = Some(archived);
                cx.notify();
                return;
            }
            let lookup = archived_at(
                workspace.to_owned(),
                session.to_owned(),
                self.repo.clone(),
                self.number,
                cx,
            );
            self.work(cx, async move |this, cx| {
                let Some(archived) = lookup.await else {
                    return;
                };
                this.update(cx, |chat, cx| {
                    if !chat.untouched(cx) {
                        return;
                    }
                    if !archived.archived {
                        session::archive(archived.id.clone(), true, cx).detach();
                    }
                    chat.archived_redirect = Some(archived);
                    cx.notify();
                })
                .ok();
            });
            return;
        }
        let found = entries(cx).find_map(|(id, e, h, p)| {
            (h.workspace == workspace
                && h.session == session
                && h.tab == Some(self.number)
                && e.cwd.as_deref() == Some(self.repo.as_str()))
            .then(|| (p, id.clone()))
        });
        if let Some((p, id)) = found {
            self.open_past(p, id, cx);
        }
    }

    pub(super) fn redirect_gone(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_mirror() {
            return false;
        }
        let existing_id = self.conversation(cx).map(String::from);
        if !folder_gone(&self.repo, existing_id.is_some(), cx) {
            return false;
        }
        if let Some(id) = existing_id {
            let title = self
                .topic(cx)
                .map(String::from)
                .or_else(|| entry_title(&id, cx).map(String::from))
                .unwrap_or_else(|| "Earlier chat".into());
            session::archive(id.clone(), true, cx).detach();
            self.archived_redirect = Some(ArchivedChat {
                repo: self.repo.clone(),
                provider: self.provider,
                id,
                title,
                archived: true,
            });
            cx.notify();
        } else if !self.gone_notified {
            self.gone_notified = true;
            crate::activity::say("Folder is gone; cannot start a chat there.", false, cx);
            cx.notify();
        }
        true
    }

    /// Shows `p`'s past conversation `id` in place of this one, with its last settings; the next
    /// message goes on with it.
    pub fn open_past(&mut self, p: &'static Provider, id: String, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.end(cx);
        self.apply(p, Choices::default());
        let saved = index(cx).and_then(|all| all.get(&id)?.home.clone());
        self.all_repos = saved.as_ref().is_some_and(|h| h.all_repos);
        self.disabled_plugins = saved
            .as_ref()
            .map(|h| h.disabled_plugins.clone())
            .unwrap_or_default();
        if let Some(h) = saved.filter(|h| h.provider.as_deref() == Some(p.id)) {
            (self.mode, self.model, self.effort) = (h.mode, h.model, h.effort);
        }
        self.resumed = true;
        for (p, id) in earlier(&id, cx) {
            let s = Session::past(
                self.scope.clone(),
                Spec::new(p, &self.repo, Kind::Chat),
                id,
                cx,
            );
            self.track(s, cx);
            self.earlier += 1;
        }
        let s = Session::past(
            self.scope.clone(),
            Spec::new(p, &self.repo, Kind::Chat),
            id,
            cx,
        );
        self.track(s, cx);
        self.place(cx);
        self.take_back(cx);
    }
}
