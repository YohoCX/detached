mod control;
mod ended;
pub(super) mod history;
mod rename;

use std::path::{Path, PathBuf};
use std::time::Duration;

use detached_core::adapters::Provider;
use detached_core::sessions::{self, MAIN};
use futures::future::{Either, select};
use gpui_kit::{App, Entity, Task, Window, WindowId};
use kernel::calls::{EARLIER, Earlier, GONE, OpenChat, Scope, ScopeId, Start};
use kernel::chat::{self as model, Chat, Chats, provider_config};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::state::CreatingMission;
use super::tabs::{find, next_owned_number, open, owned_here, registered, session_tabs, tabs};
use super::view;
use crate::dock::{self, add_chat, has_chat, panel_alone};
use crate::pages;
pub(super) use control::active_stoppable;
pub(crate) use control::{
    answer, answer_once, ask_command, command, confirm_stop, connected, is_answered, route, stop,
    try_command,
};
pub(super) use ended::bring_back;

/// The local chat on `repo` numbered `n`, made for its owner by `owner_of` when there is none.
pub fn session(repo: &str, n: u32, cx: &mut App) -> Entity<Chat> {
    let owner = owner_of(repo, cx);
    session_in(owner, repo, n, cx)
}

/// Who owns a chat begun on `repo`: the session whose scratch folder or worktree holds it, else
/// the current one.
fn owner_of(repo: &str, cx: &App) -> (String, String) {
    if let Some((ws, id)) = sessions::chat_owner(kernel::core(cx), repo) {
        return (ws.into(), id.into());
    }
    let w = Workspace::get(cx);
    let member = w
        .sessions()
        .iter()
        .find(|s| s.visible() && (s.members.iter()).any(|m| Path::new(repo).starts_with(&m.path)));
    let session = member.map_or(w.session_id(), |s| s.id.as_str());
    (w.local_id().workspace.clone(), session.into())
}

pub(super) fn session_in(
    (ws, workset): (String, String),
    repo: &str,
    n: u32,
    cx: &mut App,
) -> Entity<Chat> {
    let w = Workspace::get(cx);
    let checkouts = if w.id() == Some(&ws) && w.session_id() == workset {
        w.session_repos().to_vec()
    } else {
        kernel::waiting::Waiting::get(cx)
            .checkouts(&ws, &workset)
            .cloned()
            .collect()
    };
    let chat = model::local(ws, workset, repo.to_owned(), n, checkouts, cx);
    super::session::track(&chat, cx);
    cx.defer(dock::sync_chat_visibility);
    chat
}

/// The chat a tab of the current session shows; a restored one goes on with its conversation.
pub(crate) fn tab_session(repo: &str, n: u32, cx: &mut App) -> Option<Entity<Chat>> {
    let w = Workspace::get(cx);
    if let Some(chat) = find(repo, n, cx) {
        return Some(chat);
    }
    if !w.scope().id().is_local() {
        return None;
    }
    let owner = match sessions::chat_owner(kernel::core(cx), repo) {
        Some((ws, id)) => (ws.into(), id.into()),
        None => (w.local_id().workspace.clone(), w.session_id().into()),
    };
    let chat = session_in(owner, repo, n, cx);
    model::restore(&chat, cx);
    Some(chat)
}

/// Shows `repo`'s first open chat, or a new one.
pub fn show(repo: String, cx: &mut App) {
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        let chat = model::all(w.scope().id(), cx)
            .find(|c| {
                let c = c.read(cx);
                c.repo == repo && c.owner().is_some_and(|(_, id)| id == w.session_id())
            })
            .cloned();
        if let Some(chat) = chat {
            show_chat(&chat, cx);
        } else {
            new_chat(repo, cx);
        }
        return;
    }
    if let Some(ws) = w.id()
        && let Some(n) = dock::session_chats(ws, w.session_id(), cx)
            .into_iter()
            .filter_map(|(path, n)| (path == repo).then_some(n))
            .min()
    {
        show_owned(
            Some((ws.into(), w.session_id().into())),
            Doc::Chat { repo, n },
            cx,
        );
    } else {
        new_chat(repo, cx);
    }
}

pub(crate) fn show_chat(chat: &Entity<Chat>, cx: &mut App) {
    let doc = chat_doc(chat, cx);
    let chat = chat.read(cx);
    let owner = chat.owner().map_or(MAIN, |(_, id)| id).to_owned();
    show_scoped(chat.scope().clone(), owner, doc, cx);
}

fn chat_doc(chat: &Entity<Chat>, cx: &App) -> Doc {
    let chat = chat.read(cx);
    Doc::Chat {
        repo: chat.repo.clone(),
        n: chat.number,
    }
}

pub(crate) fn show_owned(owner: Option<(String, String)>, doc: Doc, cx: &mut App) {
    let active = Workspace::get(cx).scope().id().clone();
    let (scope, workset) = match owner {
        Some((ws, id)) => (
            ScopeId {
                workspace: ws,
                ..active
            },
            id,
        ),
        None => (active, Workspace::get(cx).session_id().to_owned()),
    };
    show_scoped(scope, workset, doc, cx);
}

pub(crate) fn show_scoped(scope: ScopeId, workset: String, doc: Doc, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| w.show_in_scope(scope, workset, doc, false, cx));
}

pub(crate) fn foreground_worker(worker: Entity<kernel::session::Session>, cx: &mut App) {
    let run = worker.read(cx);
    if run.workspace().is_local()
        && let Some(owner) = &run.who.workset
    {
        let existing = model::all(run.workspace(), cx)
            .find(|c| c.read(cx).sessions.contains(&worker))
            .cloned();
        if let Some(chat) = existing {
            return show_chat(&chat, cx);
        }
        let n = next_owned_number(run.workspace(), &owner.1, &run.spec.repo, cx);
        let chat = model::local(
            owner.0.clone(),
            owner.1.clone(),
            run.spec.repo.clone(),
            n,
            run.who.repos_in(run.workspace(), cx).to_vec(),
            cx,
        );
        super::session::track(&chat, cx);
        chat.update(cx, |c, cx| c.attach_worker(worker, cx));
        return show_chat(&chat, cx);
    }
    if let Some(scope) = route(run.workspace(), cx) {
        open_chat(
            scope,
            OpenChat::Worker {
                entry: run.entry_id().into(),
            },
            cx,
        );
    }
}

/// Whether a chat on `repo` can begin from here: in the current session, or in the session
/// whose scratch folder or worktree holds it.
fn can_open_here(repo: &str, cx: &mut App) -> bool {
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        return false;
    }
    if w.session_id() == MAIN
        || w.session_repos().iter().any(|r| r.path == repo)
        || owner_of(repo, cx).1 != w.session_id()
    {
        return true;
    }
    kernel::activity::say(
        "Choose a repository of this mission to chat about",
        false,
        cx,
    );
    false
}

/// Starts a new mission that goes on with a past conversation, its first message ready to send.
pub(crate) fn go_on(scope: Scope, chat: Earlier, cx: &mut App) {
    if cx.has_global::<CreatingMission>() {
        kernel::activity::say("A mission is being made", false, cx);
        return;
    }
    cx.set_global(CreatingMission);
    let draft = format!("Read {EARLIER}, our conversation so far, and go on from there.");
    open_chat_with(scope, OpenChat::GoOn(chat), Some(draft), cx);
}

pub(crate) fn open_chat(scope: Scope, open: OpenChat, cx: &mut App) {
    open_chat_with(scope, open, None, cx);
}

/// Starts a mission with its first message and shows its chat; false when it could not.
pub(crate) fn begin(scope: Scope, start: Start, cx: &mut App) -> Task<bool> {
    opening(scope, OpenChat::Start(Box::new(start)), None, cx)
}

fn open_chat_with(scope: Scope, open: OpenChat, draft: Option<String>, cx: &mut App) {
    opening(scope, open, draft, cx).detach();
}

const LATE: Duration = Duration::from_secs(12);

/// Where the person is, whom a chat that comes late must not take away.
type At = (Option<WindowId>, ScopeId, String, Option<pages::Page>);

fn come(chat: &Entity<Chat>, shows: bool, from: &At, now: &At, cx: &mut App) {
    if shows && !panel_alone(cx) {
        show_chat(chat, cx);
    } else if now.0 == from.0
        && chat.read(cx).scope() == &now.1
        && chat.read(cx).owned_by(&now.1.workspace, &now.2)
    {
        add_chat(chat_doc(chat, cx), cx);
    }
}

fn place(cx: &App) -> At {
    let w = Workspace::get(cx);
    let window = crate::window::main_window(cx).map(|w| w.window_id());
    let page = window.map(|id| pages::current_in(id, cx));
    (window, w.scope().id().clone(), w.session_id().into(), page)
}

/// Whether something stands over the page.
fn is_over(cx: &App) -> bool {
    crate::window::main_window(cx).is_some_and(|w| pages::is_floating_in(w.window_id(), cx))
}

pub(super) fn opening(
    scope: Scope,
    open: OpenChat,
    draft: Option<String>,
    cx: &mut App,
) -> Task<bool> {
    let task = open_task(scope, open, draft, cx);
    cx.spawn(async move |_| task.await.0)
}

pub(super) fn opening_chat(
    scope: Scope,
    open: OpenChat,
    draft: Option<String>,
    cx: &mut App,
) -> Task<Option<Entity<Chat>>> {
    let task = open_task(scope, open, draft, cx);
    cx.spawn(async move |_| task.await.1)
}

fn come_local(
    target: &ScopeId,
    id: &str,
    draft: Option<String>,
    (from, was_over): (&At, bool),
    cx: &mut App,
) -> Option<Entity<Chat>> {
    let chat = model::by_id(target, id, cx)?;
    super::session::track(&chat, cx);
    if let Some(draft) = draft {
        super::session::seed_draft(&chat, draft, cx);
    }
    let now = place(cx);
    let stays = |page: &pages::Page| Some(page) == from.3.as_ref();
    let shows = |page: &pages::Page| stays(page) || page.id == pages::MISSION;
    let same_mission = now.2 == from.2
        || chat.read(cx).scope() == &now.1 && chat.read(cx).owned_by(&now.1.workspace, &now.2);
    let shows = now.0 == from.0
        && now.1 == from.1
        && same_mission
        && now.3.as_ref().is_none_or(shows)
        && (was_over || !is_over(cx));
    come(&chat, shows, from, &now, cx);
    Some(chat)
}

fn open_task(
    scope: Scope,
    open: OpenChat,
    draft: Option<String>,
    cx: &mut App,
) -> Task<(bool, Option<Entity<Chat>>)> {
    let mission = matches!(open, OpenChat::GoOn(_));
    let past = match &open {
        OpenChat::Resume {
            workset,
            repo,
            provider,
            id,
        } => Some((
            workset.clone(),
            repo.clone(),
            model::provider(provider),
            id.clone(),
        )),
        _ => None,
    };
    let what = match open {
        OpenChat::GoOn(_) | OpenChat::Start(_) => "The mission",
        _ => "The chat",
    };
    let (from, was_over) = (place(cx), is_over(cx));
    let done = scope.open_chat(cx, open);
    let open = async move |cx: &mut gpui_kit::AsyncApp| {
        let done = done.await;
        let opened = cx.update(|cx| {
            if mission {
                cx.remove_global::<CreatingMission>();
            }
            match done {
                Ok(opened) => Some(opened),
                Err(e) => {
                    match past.filter(|_| e.to_string() == GONE) {
                        Some((ws, repo, p, id))
                            if place(cx) == from && (was_over || !is_over(cx)) =>
                        {
                            open_gone_in_archive((scope.id().clone(), ws), repo, p, id, None, cx);
                        }
                        Some(_) => {}
                        None => kernel::activity::say(e.to_string(), true, cx),
                    }
                    None
                }
            }
        });
        let Some(opened) = opened else {
            return (false, None);
        };
        let target = ScopeId {
            workspace: opened.workspace,
            ..scope.id().clone()
        };
        if scope.id().is_local() {
            let chat =
                cx.update(|cx| come_local(&target, &opened.id, draft, (&from, was_over), cx));
            return (true, chat);
        }
        let (coming, late) = cx.update(|cx| {
            let coming = comes(target.clone(), opened.id, cx);
            (coming, cx.background_executor().timer(LATE))
        });
        let shows = move |chat: Option<Entity<Chat>>, cx: &mut App| {
            let Some(chat) = chat else { return };
            if let Some(draft) = draft {
                super::session::seed_draft(&chat, draft, cx);
            }
            let now = place(cx);
            let shows = now == from && (was_over || !is_over(cx));
            come(&chat, shows, &from, &now, cx);
        };
        match select(coming, late).await {
            Either::Left((chat, _)) => {
                cx.update(|cx| shows(chat.clone(), cx));
                (true, chat)
            }
            Either::Right((_, coming)) => {
                cx.update(|cx| {
                    let there = crate::remote::machine_name(&target.machine, cx);
                    let text =
                        format!("{what} has started on {there}. It opens here once it comes.");
                    kernel::activity::say(text, false, cx);
                    kernel::spawn(cx, async move |cx| {
                        let chat = coming.await;
                        cx.update(|cx| shows(chat, cx));
                    })
                    .detach();
                });
                (true, None)
            }
        }
    };
    kernel::spawn_or(cx, || (false, None), open)
}

/// The chat `id`, once its machine has sent it.
fn comes(scope: ScopeId, id: String, cx: &mut App) -> Task<Option<Entity<Chat>>> {
    if let Some(chat) = model::by_id(&scope, &id, cx) {
        return Task::ready(Some(chat));
    }
    let (tx, rx) = futures::channel::oneshot::channel();
    let mut tx = Some(tx);
    let watch = cx.observe_global::<Chats>(move |cx| {
        if let Some(chat) = model::by_id(&scope, &id, cx)
            && let Some(tx) = tx.take()
        {
            let _ = tx.send(chat);
        }
    });
    kernel::spawn_or(
        cx,
        || None,
        async move |_| {
            let _watch = watch;
            rx.await.ok()
        },
    )
}

/// `comes`, but no longer than a person waits.
pub(super) fn projected(scope: ScopeId, id: String, cx: &mut App) -> Task<Option<Entity<Chat>>> {
    let coming = comes(scope, id, cx);
    let late = cx.background_executor().timer(LATE);
    kernel::spawn_or(
        cx,
        || None,
        async move |_| match select(coming, late).await {
            Either::Left((chat, _)) => chat,
            Either::Right(_) => None,
        },
    )
}

pub(crate) fn new_session_chat(cx: &mut App) {
    if Workspace::get(cx).session_id() == MAIN && Workspace::get(cx).session_repos().is_empty() {
        need_repo(cx);
        return;
    }
    if open_in_host(None, None, cx) {
        return;
    }
    if let Some((.., chat)) = fresh_session_chat(cx) {
        show_chat(&chat, cx);
    }
}

fn need_repo(cx: &mut App) {
    kernel::activity::say("Select a repository to chat about", false, cx);
}

fn main_chat_folder(cx: &App) -> Option<String> {
    let repos = Workspace::get(cx).session_repos();
    let first = repos.first()?;
    if repos.iter().all(|r| r.folder == first.folder) {
        Some(first.folder.clone())
    } else {
        dock::active_repo(cx).or_else(|| Some(first.path.clone()))
    }
}

/// `open_there` when the work is on another machine; false when it is here.
fn open_in_host(repo: Option<String>, prompt: Option<String>, cx: &mut App) -> bool {
    let there = !Workspace::get(cx).scope().id().is_local();
    if there {
        open_there(repo, prompt, cx).detach();
    }
    there
}

/// Opens a chat on the machine of the mission; true once that machine has it and `prompt`.
pub(crate) fn open_there(repo: Option<String>, prompt: Option<String>, cx: &mut App) -> Task<bool> {
    if prompt.is_none()
        && let Some(chat) = empty_there(repo.as_deref(), cx)
    {
        show_chat(&chat, cx);
        return Task::ready(true);
    }
    let w = Workspace::get(cx);
    let open = OpenChat::New {
        workset: w.session_id().into(),
        repo,
        prompt: prompt.map(|p| (detached_core::backend::random(), p.into())),
    };
    opening(w.scope().clone(), open, None, cx)
}

/// The chat in one of the folders that `fits`, not begun yet, whose tab was closed with something in
/// its box.
fn written(session: &str, fits: impl Fn(&str) -> bool, cx: &App) -> Option<(String, u32)> {
    let scope = Workspace::get(cx).local_id().clone();
    let tabs = tabs(cx);
    let placed = model::placed(&scope.workspace, session, cx);
    let all = view::written(&scope, session, cx).into_iter();
    all.filter(|(repo, _)| fits(repo)).find(|(repo, n)| {
        let chat = model::find(&scope, session, repo, *n, cx);
        !tabs.iter().any(|t| t.repo == *repo && t.n == *n)
            && !(placed.iter()).any(|(_, _, cwd, home)| cwd == repo && home.tab == Some(*n))
            && chat.is_none_or(|chat| chat.read(cx).is_new(cx))
    })
}

/// The chat not begun yet that the machine of the mission has on `repo`, or on all: one whose tab
/// was closed with something in its box, else one with nothing in it.
fn empty_there(repo: Option<&str>, cx: &App) -> Option<Entity<Chat>> {
    let all = || {
        registered(cx).map(|(.., chat)| chat).filter(|chat| {
            let c = chat.read(cx);
            let fits = repo.map_or(c.all_repos, |repo| c.repo == repo);
            owned_here(c, cx) && fits && c.untouched(cx)
        })
    };
    let closed = all().find(|chat| {
        let c = chat.read(cx);
        view::is_written(c, cx) && !has_chat(&c.repo, c.number, cx)
    });
    let empty = |chat: &&Entity<Chat>| {
        !view::is_written(chat.read(cx), cx) && !super::session::has_draft(chat, cx)
    };
    closed.or_else(|| all().find(empty)).cloned()
}

pub(crate) fn fresh_session_chat(cx: &mut App) -> Option<(String, u32, Entity<Chat>)> {
    if !can_start(cx) {
        return None;
    }
    if Workspace::get(cx).session_id() == MAIN {
        let repo = main_chat_folder(cx)?;
        let left = written(MAIN, |at| at == repo, cx).map(|(_, n)| n);
        let n = left.unwrap_or_else(|| fresh_for(&repo, Some(true), cx));
        let chat = session(&repo, n, cx);
        chat.update(cx, |s, cx| {
            s.all_repos = true;
            s.refresh_defaults(cx);
        });
        return Some((repo, n, chat));
    }
    let root = session_chat_root(cx)?;
    let mission = Workspace::get(cx).session_id().to_owned();
    let inside = |at: &str| Path::new(at).parent() == Some(root.as_path());
    if let Some((repo, n)) = written(&mission, inside, cx) {
        let chat = session(&repo, n, cx);
        return Some((repo, n, chat));
    }
    if let Some(blank) = session_tabs(cx).into_iter().find_map(|tab| {
        let chat = tab.chat?;
        let state = chat.read(cx);
        let available = Path::new(&tab.repo).parent() == Some(root.as_path())
            && state.untouched(cx)
            && !super::session::has_draft(&chat, cx);
        available.then_some((tab.repo, tab.n, chat))
    }) {
        return Some(blank);
    }
    let repo = session_chat_path(&root);
    let chat = session(&repo, 0, cx);
    chat.update(cx, |s, cx| s.refresh_defaults(cx));
    Some((repo, 0, chat))
}

fn session_chat_root(cx: &App) -> Option<PathBuf> {
    let w = Workspace::get(cx);
    sessions::chat_root(kernel::core(cx), w.id()?, w.session_id())
}

fn session_chat_path(root: &Path) -> String {
    root.join(&detached_core::backend::random()[..16])
        .to_string_lossy()
        .into_owned()
}

fn read_only_target(path: &str, cx: &App) -> bool {
    let w = Workspace::get(cx);
    if w.is_read_only(path) {
        return true;
    }
    let mut inside = w
        .repos()
        .iter()
        .filter(|r| crate::util::in_folder(&r.path, path))
        .peekable();
    inside.peek().is_some() && inside.all(|r| r.read_only)
}

/// Home, with the repository in view picked for the new mission.
pub(crate) fn new_mission_here(window: &mut Window, cx: &mut App) {
    pages::new_work_over(dock::active_repo(cx), window, cx);
}

/// Shows a new chat on `repo`, reusing an untouched blank tab when possible.
pub fn new_chat(repo: String, cx: &mut App) {
    if read_only_target(&repo, cx) {
        kernel::activity::say("Cannot start a chat in a read-only repository", false, cx);
        return;
    }
    if open_in_host(Some(repo.clone()), None, cx) {
        return;
    }
    if !can_open_here(&repo, cx) || !can_start(cx) {
        return;
    }
    let (_, mission) = owner_of(&repo, cx);
    let left = written(&mission, |at| at == repo, cx).map(|(_, n)| n);
    let n = left.unwrap_or_else(|| fresh(&repo, cx));
    let chat = session(&repo, n, cx);
    chat.update(cx, |s, cx| s.refresh_defaults(cx));
    reveal(&chat, cx);
}

/// Shows a chat just begun: here, or in its owner's session when that is another.
fn reveal(chat: &Entity<Chat>, cx: &mut App) {
    if owned_here(chat.read(cx), cx) {
        let doc = Doc::Chat {
            repo: chat.read(cx).repo.clone(),
            n: chat.read(cx).number,
        };
        Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
    } else {
        show_chat(chat, cx);
    }
}

/// Opens a fresh chat on `repo` with `draft` prefilled in the composer.
pub fn compose(repo: String, draft: String, cx: &mut App) {
    if read_only_target(&repo, cx) {
        kernel::activity::say("Cannot start a chat in a read-only repository", false, cx);
        return;
    }
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        let (scope, workset) = (w.scope().clone(), w.session_id().into());
        open_chat_with(
            scope,
            OpenChat::New {
                workset,
                repo: Some(repo),
                prompt: None,
            },
            Some(draft),
            cx,
        );
        return;
    }
    if !can_open_here(&repo, cx) || !can_start(cx) {
        return;
    }
    let n = fresh(&repo, cx);
    let chat = session(&repo, n, cx);
    chat.update(cx, |s, cx| s.refresh_defaults(cx));
    super::session::seed_draft(&chat, draft, cx);
    reveal(&chat, cx);
}

/// Sends `prompt` in a chat on `repo` with nothing in it, and shows it.
pub fn ask(repo: String, prompt: String, cx: &mut App) {
    if read_only_target(&repo, cx) {
        kernel::activity::say("Cannot start a chat in a read-only repository", false, cx);
        return;
    }
    if open_in_host(Some(repo.clone()), Some(prompt.clone()), cx) {
        return;
    }
    if !can_open_here(&repo, cx) || !can_start(cx) {
        return;
    }
    let n = fresh(&repo, cx);
    let chat = session(&repo, n, cx);
    chat.update(cx, |s, cx| {
        s.refresh_defaults(cx);
        s.send(prompt, cx);
    });
    reveal(&chat, cx);
}

fn can_start(cx: &mut App) -> bool {
    Workspace::get(cx).scope().id().is_local() && model::can_start(cx)
}

pub(super) fn open_gone_in_archive(
    (scope, session): (ScopeId, String),
    repo: String,
    provider: &'static Provider,
    id: String,
    title: Option<String>,
    cx: &mut App,
) {
    let title = title
        .or_else(|| model::entry_title(&id, cx).map(String::from))
        .unwrap_or_else(|| "Earlier chat".into());
    let doc = Doc::PastChat {
        repo,
        provider: provider.id.into(),
        id,
        title,
    };
    show_scoped(scope, session, doc, cx);
    kernel::activity::say("Folder is gone; opened read-only from History.", false, cx);
}

/// Shows `p`'s past conversation `id`: in the chat that has it, else in a chat on `cwd` with
/// nothing in it.
pub fn resume(cwd: String, p: &'static Provider, id: String, cx: &mut App) {
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        open_chat(
            w.scope().clone(),
            OpenChat::Resume {
                workset: w.session_id().into(),
                repo: cwd,
                provider: p.id.into(),
                id,
            },
            cx,
        );
        return;
    }
    if !Path::new(&cwd).is_dir() {
        let (ws, session) = owner_of(&cwd, cx);
        kernel::session::archive(id.clone(), true, cx).detach();
        open_gone_in_archive((ScopeId::local(ws), session), cwd, p, id, None, cx);
        return;
    }
    if let Some((.., chat)) = open(cx)
        .into_iter()
        .find(|(.., s)| s.read(cx).shows(&id, cx))
    {
        return show_chat(&chat, cx);
    }
    if !can_open_here(&cwd, cx) || !provider_config(cx).shows(p) {
        return;
    }
    let n = fresh_for(&cwd, None, cx);
    let chat = session(&cwd, n, cx);
    chat.update(cx, |s, cx| s.open_past(p, id, cx));
    reveal(&chat, cx);
}

fn fresh(repo: &str, cx: &mut App) -> u32 {
    fresh_for(repo, Some(false), cx)
}

fn fresh_for(repo: &str, all_repos: Option<bool>, cx: &mut App) -> u32 {
    let mine: Vec<_> = registered(cx).filter(|(r, ..)| *r == repo).collect();
    if let Some((_, n, _)) = mine.iter().find(|(.., chat)| {
        let s = chat.read(cx);
        owned_here(s, cx)
            && all_repos.is_none_or(|want| s.all_repos == want)
            && s.untouched(cx)
            && !super::session::has_draft(chat, cx)
    }) {
        return *n;
    }
    let w = Workspace::get(cx);
    let tabs: Vec<_> = tabs(cx).into_iter().filter(|t| t.repo == repo).collect();
    let (ws, session) = owner_of(repo, cx);
    let reserved: Vec<_> = model::placed(&ws, &session, cx)
        .into_iter()
        .filter(|(_, _, cwd, _)| *cwd == repo)
        .filter_map(|(.., home)| home.tab)
        .collect();
    if let Some(tab) = tabs.iter().find(|t| {
        t.owner
            .as_ref()
            .is_some_and(|(_, session)| *session == w.session_id())
            && !reserved.contains(&t.n)
            && mine.iter().all(|(_, n, _)| *n != t.n)
    }) {
        return tab.n;
    }
    mine.iter()
        .map(|(_, n, _)| *n)
        .chain(tabs.iter().map(|t| t.n))
        .chain(reserved)
        .chain(
            sessions::chat_owner(kernel::core(cx), repo)
                .into_iter()
                .flat_map(|(ws, id)| dock::session_chats(ws, id, cx))
                .map(|(_, n)| n),
        )
        .max()
        .map_or(0, |n| n + 1)
}
