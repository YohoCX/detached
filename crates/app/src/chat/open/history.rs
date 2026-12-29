use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::sessions::{self, MAIN};
use gpui_kit::{App, Entity, Window};
use kernel::calls::{ArchiveHistory, HistoryEdit, OpenChat, Scope, ScopeId};
use kernel::chat::{self as model, provider, provider_config};
use kernel::doc::Doc;
use kernel::session::Session;
use kernel::workspace::Workspace;
use kit::controls::{Menu, item, menu};

use super::task::open_quiet;
use super::{
    add_doc, foreground_worker, open_chat, open_gone_in_archive, owner_of, session_in, show_chat,
    show_owned,
};
use crate::chat::menu::{AWAY, IN_TERMINAL, LED};
use crate::chat::tabs::{Tab, chat_place, next_owned_number, place_in};
use crate::chat::view::ChatView;
use crate::dock;
use crate::pages::{self, Page};
use crate::util::first_line;

#[derive(Clone)]
pub(crate) struct SessionChat {
    pub tab: Tab,
    pub past_only: bool,
    pub past: Option<(&'static Provider, String, Option<String>)>,
    pub worker: Option<Entity<Session>>,
    pub conductor: bool,
}

impl SessionChat {
    pub fn key(&self, cx: &App) -> String {
        if let Some(worker) = &self.worker {
            let s = worker.read(cx);
            return s.id.as_deref().unwrap_or(s.entry_id()).into();
        }
        if let Some((_, id, _)) = &self.past {
            return id.clone();
        }
        match &self.tab.chat {
            Some(chat) => {
                let chat = chat.read(cx);
                chat.conversation(cx).unwrap_or(chat.id()).into()
            }
            None => format!("{}#{}", self.tab.repo, self.tab.n),
        }
    }

    pub fn title(&self, cx: &App) -> String {
        first_line(self.topic(cx))
    }

    pub fn topic<'a>(&'a self, cx: &'a App) -> &'a str {
        let id = self.key(cx);
        if let Some(title) = model::title_of(&id, cx) {
            return title;
        }
        let worker = self.worker.as_ref().map(|s| s.read(cx));
        let scope = worker.map_or_else(|| Workspace::get(cx).scope().id(), |s| s.workspace());
        let messages = kernel::inbox::Messages::in_scope(scope, cx);
        if let Some(dispatch) = messages.and_then(|m| m.saved.dispatches.get(&id)) {
            return &dispatch.brief;
        }
        if let Some(s) = worker {
            return s
                .items
                .iter()
                .find_map(kernel::session::Item::asked)
                .unwrap_or(&self.tab.place);
        }
        if let Some((.., title)) = &self.past {
            return title.as_deref().unwrap_or("Earlier chat");
        }
        self.tab
            .chat
            .as_ref()
            .and_then(|c| c.read(cx).topic(cx))
            .unwrap_or("New chat")
    }

    pub fn history(&self, cx: &App) -> Option<ConversationHistory> {
        let scope = Workspace::get(cx).scope().clone();
        let live = self.tab.chat.as_ref().map(|c| c.read(cx));
        let (provider, id) = self
            .past
            .as_ref()
            .map(|(p, id, _)| (p.id, id.as_str()))
            .or_else(|| live.and_then(|c| Some((c.provider.id, c.conversation(cx)?))))?;
        let indexed = if scope.id().is_local() {
            model::history_owned(id, provider, cx)
        } else {
            None
        };
        let owned = indexed.or_else(|| {
            let key = format!("sidebar.history.{provider}");
            kernel::resource::find_named::<ArchiveHistory>(cx, scope.id(), &key).and_then(|r| {
                r.read(cx)
                    .value
                    .as_ref()?
                    .history
                    .chats
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.owned)
            })
        });
        // A chat of another machine comes before that machine's list has it.
        let owned = owned.unwrap_or(live.is_some() && !scope.id().is_local());
        let renamable = scope.is_connected() && owned;
        Some(ConversationHistory {
            edit: HistoryEdit {
                provider: provider.into(),
                repo: self.tab.repo.clone(),
                id: id.into(),
                archived: Some(true),
            },
            owner: self.tab.owner.clone(),
            tab: (!self.past_only && scope.id().is_local()).then(|| self.tab.clone()),
            off: if !scope.is_connected() {
                Some(AWAY)
            } else if self.worker.is_some() {
                Some(LED)
            } else if live.is_some_and(|c| c.terminal) {
                Some(IN_TERMINAL)
            } else {
                (!renamable).then_some("It is not in Detached's history")
            },
            works: live.is_some_and(|c| c.busy(cx)),
            renamable,
            scope,
        })
    }

    pub fn can_end(&self) -> bool {
        !self.past_only && self.worker.is_none()
    }

    pub fn end_off(&self, cx: &App) -> Option<&'static str> {
        let scope = Workspace::get(cx).scope();
        if !scope.is_connected() {
            Some(AWAY)
        } else if self.tab.chat.as_ref().is_some_and(|c| c.read(cx).terminal) {
            Some(IN_TERMINAL)
        } else {
            None
        }
    }

    pub fn rename(&self, window: &mut Window, cx: &mut App) {
        if let Some(h) = self.history(cx).filter(|h| h.renamable) {
            super::rename::ask(h.scope, h.edit.id, &self.title(cx), window, cx);
        }
    }

    pub fn menu(&self, cx: &App) -> Menu {
        let history = self.history(cx);
        let renamable = history.as_ref().is_some_and(|h| h.renamable);
        let mut acts = history.map_or_else(menu, ConversationHistory::menu);
        if renamable {
            let chat = self.clone();
            let rename = item("chat.rename", "Rename conversation…");
            acts = acts.item(rename.on_click(move |w, cx| chat.rename(w, cx)));
        }
        if self.can_end() {
            let chat = self.clone();
            acts = acts.item(
                item("chat.end", "End chat")
                    .off(self.end_off(cx))
                    .on_click(move |w, cx| chat.end(w, cx)),
            );
        }
        let chat = self.clone();
        acts.item(
            item("chat.open", "Open conversation").on_click(move |window, cx| {
                crate::shell::enter_session(window, cx);
                chat.open(cx);
            }),
        )
    }

    pub fn open(&self, cx: &mut App) {
        let local = Workspace::get(cx).scope().id().is_local();
        if local && !Path::new(&self.tab.repo).is_dir() && self.open_gone(cx) {
            return;
        }
        self.open_live(cx);
    }

    fn open_gone(&self, cx: &mut App) -> bool {
        let Tab { owner, repo, n, .. } = &self.tab;
        let target = match owner {
            Some((ws, session)) => (ScopeId::local(ws.clone()), session.clone()),
            None => {
                let w = Workspace::get(cx);
                (w.scope().id().clone(), w.session_id().to_owned())
            }
        };
        let close_saved = |cx: &mut App| {
            if !self.past_only
                && self.tab.chat.is_none()
                && let Some((ws, session)) = owner
            {
                let doc = Doc::Chat {
                    repo: repo.clone(),
                    n: *n,
                };
                dock::close_chat_later(ws.clone(), session.clone(), doc, cx);
            }
        };
        if let Some((p, id, title)) = &self.past {
            close_saved(cx);
            kernel::session::archive(id.clone(), true, cx).detach();
            open_gone_in_archive(target, repo.clone(), p, id.clone(), title.clone(), cx);
            return true;
        }
        if let Some(chat) = &self.tab.chat
            && let Some(id) = chat.read(cx).conversation(cx).map(String::from)
        {
            let c = chat.read(cx);
            let owner = (
                c.scope().clone(),
                c.owner().map_or(MAIN, |(_, id)| id).to_owned(),
            );
            let (p, title) = (c.provider, c.topic(cx).map(String::from));
            model::close(chat, cx);
            kernel::session::archive(id.clone(), true, cx).detach();
            open_gone_in_archive(owner, repo.clone(), p, id, title, cx);
            return true;
        }
        let Some((ws, session)) = owner else {
            return false;
        };
        if let Some(r) = model::archived_at_cached(ws, session, repo, *n, cx) {
            close_saved(cx);
            if !r.archived {
                kernel::session::archive(r.id.clone(), true, cx).detach();
            }
            open_gone_in_archive(target, r.repo, r.provider, r.id, Some(r.title), cx);
            return true;
        }
        let lookup = model::archived_at(ws.clone(), session.clone(), repo.clone(), *n, cx);
        let this = self.clone();
        let (past_only, has_chat) = (self.past_only, self.tab.chat.is_some());
        let (ws, session, repo, n) = (ws.clone(), session.clone(), repo.clone(), *n);
        let w = Workspace::get(cx);
        let from = (
            w.scope().id().clone(),
            w.session_id().to_owned(),
            pages_in_front(cx),
        );
        kernel::spawn(cx, async move |cx| {
            let found = lookup.await;
            cx.update(|cx| {
                let w = Workspace::get(cx);
                let same = *w.scope().id() == from.0
                    && w.session_id() == from.1
                    && pages_in_front(cx) == from.2;
                if let Some(r) = found {
                    if !past_only && !has_chat {
                        let doc = Doc::Chat { repo, n };
                        dock::close_chat_later(ws.clone(), session.clone(), doc, cx);
                    }
                    if !r.archived {
                        kernel::session::archive(r.id.clone(), true, cx).detach();
                    }
                    if same {
                        let owner = (ScopeId::local(ws), session);
                        open_gone_in_archive(owner, r.repo, r.provider, r.id, Some(r.title), cx);
                    }
                } else if same {
                    this.open_live(cx);
                }
            });
        })
        .detach();
        true
    }

    fn open_live(&self, cx: &mut App) {
        let Tab { owner, repo, n, .. } = &self.tab;
        if let Some(chat) = &self.tab.chat {
            return show_chat(chat, cx);
        }
        if let Some(worker) = &self.worker {
            return foreground_worker(worker.clone(), cx);
        }
        let (Some((p, id, _)), Some(owner)) =
            (self.past.as_ref().filter(|_| self.past_only), owner)
        else {
            return show_owned(
                owner.clone(),
                Doc::Chat {
                    repo: repo.clone(),
                    n: *n,
                },
                cx,
            );
        };
        let scope = Workspace::get(cx).scope().clone();
        if !scope.id().is_local() {
            return open_chat(
                scope,
                OpenChat::Resume {
                    workset: owner.1.clone(),
                    repo: repo.clone(),
                    provider: p.id.into(),
                    id: id.clone(),
                },
                cx,
            );
        }
        if !provider_config(cx).shows(p) {
            return kernel::activity::say(
                format!("{} is off in Settings › Installed agents", p.name),
                true,
                cx,
            );
        }
        let n = next_owned_number(scope.id(), &owner.1, repo, cx);
        let chat = session_in(owner.clone(), repo, n, cx);
        chat.update(cx, |c, cx| c.open_past(p, id.clone(), cx));
        show_chat(&chat, cx);
    }

    /// Adds this chat's tab behind what is in front, without taking the keyboard.
    pub fn add(&self, cx: &mut App) {
        let Tab { owner, repo, n, .. } = &self.tab;
        if let Some(chat) = &self.tab.chat {
            let c = chat.read(cx);
            return add_doc(
                Doc::Chat {
                    repo: c.repo.clone(),
                    n: c.number,
                },
                cx,
            );
        }
        if self.worker.is_some() {
            return;
        }
        let Some((p, id, _)) = self.past.as_ref().filter(|_| self.past_only) else {
            return add_doc(
                Doc::Chat {
                    repo: repo.clone(),
                    n: *n,
                },
                cx,
            );
        };
        let Some(owner) = owner else { return };
        let scope = Workspace::get(cx).scope().clone();
        if !scope.id().is_local() {
            return open_quiet(
                scope,
                OpenChat::Resume {
                    workset: owner.1.clone(),
                    repo: repo.clone(),
                    provider: p.id.into(),
                    id: id.clone(),
                },
                cx,
            );
        }
        if Path::new(repo).is_dir() && provider_config(cx).shows(p) {
            let n = next_owned_number(scope.id(), &owner.1, repo, cx);
            let chat = session_in(owner.clone(), repo, n, cx);
            chat.update(cx, |c, cx| c.open_past(p, id.clone(), cx));
            add_doc(
                Doc::Chat {
                    repo: repo.clone(),
                    n,
                },
                cx,
            );
        }
    }
}

/// What can be done with a past chat that no tab shows.
pub(crate) fn history_menu(edit: HistoryEdit, cx: &App) -> Menu {
    let scope = Workspace::get(cx).scope().clone();
    ConversationHistory {
        off: (!scope.is_connected()).then_some(AWAY),
        works: false,
        renamable: false,
        scope,
        owner: Some(owner_of(&edit.repo, cx)),
        edit,
        tab: None,
    }
    .menu()
}

#[derive(Clone)]
pub(crate) struct ConversationHistory {
    scope: Scope,
    pub(super) edit: HistoryEdit,
    /// The mission it goes back to on Undo.
    owner: Option<(String, String)>,
    tab: Option<Tab>,
    off: Option<&'static str>,
    works: bool,
    renamable: bool,
}

impl ConversationHistory {
    fn delete_note(&self) -> String {
        let p = provider(&self.edit.provider);
        let stops = self
            .works
            .then(|| "Its agent still works and is stopped first.".into());
        let keeps = (p.delete == detached_core::adapters::DeletePolicy::KeepExternal)
            .then(|| format!("{} keeps its copy.", p.name));
        stops.into_iter().chain(keeps).collect::<Vec<_>>().join(" ")
    }

    fn apply(mut self, archived: Option<bool>, window: &mut Window, cx: &mut App) {
        self.edit.archived = archived;
        edit_history(self, window, cx);
    }

    fn menu(self) -> Menu {
        let archived = self.edit.archived;
        let label = if archived == Some(true) {
            "Archive conversation"
        } else {
            "Unarchive conversation"
        };
        let archive = self.clone();
        let off = self.off;
        let archive = item("chat.archive", label)
            .off(off)
            .on_click(move |w, cx| archive.clone().apply(archived, w, cx));
        let delete = item("chat.delete", "Delete conversation…")
            .danger()
            .off(off)
            .on_click(move |window, cx| {
                let target = self.clone();
                let go = move |w: &mut Window, cx: &mut App| target.clone().apply(None, w, cx);
                crate::window::confirm(
                    "chat.delete.confirm",
                    "Delete this conversation?",
                    self.delete_note(),
                    ("Delete", go),
                )
                .show(window, cx);
            });
        menu().item(archive).item(delete)
    }
}

fn edit_history(of: ConversationHistory, window: &mut Window, cx: &mut App) {
    let ConversationHistory {
        scope,
        edit,
        owner,
        tab,
        ..
    } = of;
    let done = scope.edit_chat_history(cx, edit.clone());
    crate::spawn_window(window, cx, async move |cx| {
        let result = done.await;
        _ = cx.update(|window, cx| {
            if let Err(error) = result {
                return kernel::activity::say(error.to_string(), true, cx);
            }
            if edit.archived != Some(false)
                && let Some(chat) = tab.as_ref().and_then(|tab| tab.chat.as_ref())
                && chat.read(cx).is_mirror()
            {
                let said = edit.archived.map(|_| edit.id.as_str());
                ChatView::leave(chat, said, window, cx);
            }
            if edit.archived == Some(true) {
                let title = "The conversation is archived".into();
                super::ended::told(title, None, scope.id().clone(), owner, edit.clone(), cx);
            }
            if let Some(Tab {
                owner: Some((ws, session)),
                repo,
                n,
                ..
            }) = tab
                && model::find(scope.id(), &session, &repo, n, cx).is_none()
            {
                dock::close_chat(Some(&(ws, session)), &Doc::Chat { repo, n }, window, cx);
            }
            if edit.archived.is_none() {
                model::forget_conversation(&edit.id, cx);
                for tab in dock::tabs_in(scope.id(), cx) {
                    if matches!(&tab.read(cx).doc, Doc::PastChat { provider, id, .. }
                        if provider == &edit.provider && id == &edit.id)
                    {
                        dock::remove_doc(tab, window, cx);
                    }
                }
            }
        });
    })
    .detach();
}

pub(crate) fn history_places(scope: &ScopeId, cx: &App) -> BTreeMap<String, Vec<String>> {
    let w = Workspace::get(cx);
    let mut places = BTreeMap::new();
    for set in w.sessions_in(scope).iter().filter(|s| s.visible()) {
        places.insert(
            set.id.clone(),
            set.members.iter().map(|m| m.path.clone()).collect(),
        );
    }
    let main: &mut Vec<_> = places.entry(MAIN.into()).or_default();
    main.extend(
        w.repos_in(scope)
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .map(|r| r.path.clone()),
    );
    if let Some(ws) = kernel::settings::Settings::in_scope(cx, scope)
        .and_then(|s| s.workspaces.iter().find(|w| w.id == scope.workspace))
    {
        main.extend_from_slice(&ws.folders);
    }
    places
}

pub(crate) fn session_history(
    scope: Scope,
    cx: &mut App,
) -> Vec<Entity<kernel::resource::Resource<ArchiveHistory>>> {
    PROVIDERS
        .into_iter()
        .map(|p| {
            kernel::resource::named_for_view(
                cx,
                scope.clone(),
                format!("sidebar.history.{}", p.id),
                kernel::session::history_policy(),
                vec![kernel::resource::On::ChatHistory],
                move |scope, cx| {
                    let places = history_places(scope.id(), cx);
                    let folders = places.values().flatten().cloned().collect();
                    scope.chat_archive(cx, p.id.into(), folders, places)
                },
            )
        })
        .collect()
}

fn pages_in_front(cx: &App) -> Vec<Page> {
    let windows = cx.windows().into_iter();
    windows
        .map(|w| pages::current_in(w.window_id(), cx))
        .collect()
}

pub(crate) fn chats_of(scope: &ScopeId, session: &str, cx: &App) -> Vec<SessionChat> {
    let ws = scope.workspace.as_str();
    let owner = Some((ws.to_string(), session.to_string()));
    let set = Workspace::get(cx)
        .sessions_in(scope)
        .iter()
        .find(|s| s.id == session);
    let mut tabs = vec![];
    if scope.is_local() {
        for (repo, n) in dock::session_chats(ws, session, cx) {
            tabs.push(Tab {
                owner: owner.clone(),
                chat: model::find(scope, session, &repo, n, cx),
                place: place_in(scope, &repo, set, cx),
                repo,
                n,
            });
        }
    }
    for chat in model::all(scope, cx) {
        let c = chat.read(cx);
        if c.owned_by(ws, session) && !tabs.iter().any(|t| t.repo == c.repo && t.n == c.number) {
            tabs.push(Tab {
                owner: c.owner.clone(),
                repo: c.repo.clone(),
                n: c.number,
                place: chat_place(c, cx),
                chat: Some(chat.clone()),
            });
        }
    }
    tabs.sort_by(|a, b| (&a.place, a.n, &a.repo).cmp(&(&b.place, b.n, &b.repo)));
    let mut all: Vec<_> = tabs
        .into_iter()
        .map(|tab| SessionChat {
            tab,
            past: None,
            past_only: false,
            conductor: false,
            worker: None,
        })
        .collect();
    if scope.is_local() {
        let live: HashSet<_> = all
            .iter()
            .filter(|c| c.tab.chat.is_some())
            .map(|c| c.key(cx))
            .collect();
        for (id, p, cwd, home) in model::placed(ws, session, cx) {
            if live.contains(id) {
                continue;
            }
            let past = Some((p, id.into(), home.title.clone()));
            if let Some(c) = all.iter_mut().find(|c| {
                c.tab.chat.is_none()
                    && c.past.is_none()
                    && c.tab.repo == cwd
                    && Some(c.tab.n) == home.tab
            }) {
                c.past = past;
            } else {
                all.push(SessionChat {
                    tab: Tab {
                        owner: owner.clone(),
                        repo: cwd.into(),
                        n: home.tab.unwrap_or_default(),
                        place: place_in(scope, cwd, set, cx),
                        chat: None,
                    },
                    past_only: true,
                    worker: None,
                    conductor: false,
                    past,
                });
            }
        }
    }
    let mut seen: HashSet<_> = all.iter().map(|row| row.key(cx)).collect();
    for p in PROVIDERS {
        let key = format!("sidebar.history.{}", p.id);
        let Some(resource) = kernel::resource::find_named::<ArchiveHistory>(cx, scope, &key) else {
            continue;
        };
        let Some(history) = &resource.read(cx).value else {
            continue;
        };
        for past in &history.history.chats {
            let Some(cwd) = &past.cwd else { continue };
            if !past.owned || past.archived() {
                continue;
            }
            let owner_id = history
                .homes
                .get(&past.id)
                .or_else(|| history.scratch.get(cwd))
                .map(String::as_str)
                .unwrap_or_else(|| {
                    Workspace::get(cx)
                        .sessions_in(scope)
                        .iter()
                        .find(|s| s.members.iter().any(|m| &m.path == cwd))
                        .map_or(MAIN, |s| s.id.as_str())
                });
            if owner_id != session || !seen.insert(past.id.clone()) {
                continue;
            }
            all.push(SessionChat {
                tab: Tab {
                    owner: owner.clone(),
                    repo: cwd.clone(),
                    n: 0,
                    place: place_in(scope, cwd, set, cx),
                    chat: None,
                },
                worker: None,
                conductor: false,
                past_only: true,
                past: Some((p, past.id.clone(), Some(past.title.clone()))),
            });
        }
    }
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    for worker in kernel::inbox::workers(scope, cx) {
        let run = worker.read(cx);
        if run.workspace() != scope || run.who.workset != owner {
            continue;
        }
        if let Some(row) = all.iter_mut().find(|r| {
            r.tab
                .chat
                .as_ref()
                .is_some_and(|c| c.read(cx).sessions.contains(&worker))
                || run.id.as_ref().is_some_and(|id| r.key(cx) == *id)
        }) {
            row.worker = Some(worker);
        } else {
            all.push(SessionChat {
                tab: Tab {
                    owner: owner.clone(),
                    repo: run.spec.repo.clone(),
                    n: 0,
                    place: place_in(scope, &run.spec.repo, set, cx),
                    chat: None,
                },
                worker: Some(worker),
                past_only: false,
                past: None,
                conductor: false,
            });
        }
    }
    for row in &mut all {
        if row.worker.is_none() {
            row.worker = row
                .tab
                .chat
                .as_ref()
                .and_then(|c| c.read(cx).current())
                .filter(|s| s.read(cx).is_worker())
                .cloned();
        }
        let key = row.key(cx);
        row.conductor = row.worker.is_none()
            && (messages.is_some_and(|m| {
                m.saved.dispatches.values().any(|d| d.conductor == key)
                    || m.saved.inboxes.get(&key).is_some_and(|inbox| {
                        inbox.messages.iter().any(|m| m.report && m.from != key)
                    })
            }) || session != MAIN
                && (sessions::chat_owner(kernel::core(cx), &row.tab.repo) == Some((ws, session))
                    || row.tab.chat.as_ref().is_some_and(|c| {
                        let c = c.read(cx);
                        c.is_mirror() && !c.checkouts.iter().any(|r| r.path == c.repo)
                    })));
    }
    let conductors: Vec<_> = all
        .iter()
        .filter(|r| r.conductor)
        .map(|r| r.key(cx))
        .collect();
    let parent = |r: &SessionChat| {
        let key = r.key(cx);
        let owner = messages
            .and_then(|m| m.saved.dispatches.get(&key))
            .map(|d| &d.conductor);
        conductors.iter().position(|c| owner == Some(c))
    };
    all.sort_by_cached_key(|r| {
        if r.conductor {
            let key = r.key(cx);
            return (0, conductors.iter().position(|c| *c == key), String::new());
        }
        if let Some(worker) = &r.worker {
            let parent = parent(r);
            return (
                usize::from(parent.is_none()),
                parent,
                worker.read(cx).entry_id().to_owned(),
            );
        }
        (if r.past_only { 3 } else { 2 }, None, String::new())
    });
    all
}

pub(crate) fn worker_reports<'a>(
    scope: &ScopeId,
    chats: &[SessionChat],
    cx: &'a App,
) -> BTreeMap<String, &'a kernel::inbox::Message> {
    let mut reports = BTreeMap::new();
    let Some(messages) = kernel::inbox::Messages::in_scope(scope, cx) else {
        return reports;
    };
    for chat in chats {
        let id = chat.key(cx);
        if let Some(inbox) = messages.saved.inboxes.get(&id) {
            for message in inbox.messages.iter().rev() {
                let from = &message.from;
                if message.report && *from != id && from != kernel::inbox::DETACHED {
                    reports.entry(message.from.clone()).or_insert(message);
                }
            }
        }
    }
    reports
}
