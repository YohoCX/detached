mod control;
pub(super) mod history;

use std::path::{Path, PathBuf};

use detached_core::adapters::Provider;
use detached_core::sessions::{self, MAIN};
use gpui_kit::{App, Entity, Task, Window};
use kernel::calls::{EARLIER, Earlier, OpenChat, Scope, ScopeId};
use kernel::chat::{self as model, Chat, Chats, provider_config};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::state::CreatingMission;
use super::tabs::{find, next_owned_number, open, owned_here, registered, session_tabs, tabs};
use crate::dock;
pub(super) use control::active_stoppable;
pub(crate) use control::{
    answer, command, confirm_stop, connected, route, send_to_host_session, stop,
};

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
    let chat = chat.read(cx);
    show_scoped(
        chat.scope().clone(),
        chat.owner().map_or(MAIN, |(_, id)| id).to_owned(),
        Doc::Chat {
            repo: chat.repo.clone(),
            n: chat.number,
        },
        cx,
    );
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
    if crate::sessions::provision::dismiss_new(cx) {
        Workspace::global(cx).update(cx, |w, cx| w.show_in_scope(scope, workset, doc, false, cx));
    }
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
        "Select a repository in this session to chat about",
        false,
        cx,
    );
    false
}

pub(crate) fn worktree_repo(path: &str, cx: &App) -> Option<String> {
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        return None;
    }
    let providers = kernel::plugins::loaded(cx, w.scope().id())?;
    if !providers.iter().any(|p| {
        !p.shadowed && p.state == detached_core::plugins::State::On && p.manifest.worktree.is_some()
    }) {
        return None;
    }
    let target = w
        .session_repos()
        .iter()
        .find(|r| r.path == path && !r.read_only)?;
    let main = target.worktree_of.as_ref().unwrap_or(&target.path);
    w.repos()
        .iter()
        .any(|r| r.path == *main && r.worktree_of.is_none())
        .then(|| main.clone())
}

pub(crate) fn new_worktree_chat(path: String, window: &mut Window, cx: &mut App) {
    if let Some(repo) = worktree_repo(&path, cx)
        && can_start(cx)
    {
        crate::sessions::provision::new_chat(repo, window, cx);
    }
}

pub(crate) fn new_mission(_: &mut Window, cx: &mut App) {
    new_mission_draft(None, cx);
}

pub(crate) fn new_mission_with(draft: String, _: &mut Window, cx: &mut App) {
    new_mission_draft(Some(draft), cx);
}

fn new_mission_draft(draft: Option<String>, cx: &mut App) {
    if cx.has_global::<CreatingMission>()
        || Workspace::get(cx).switching()
        || !crate::sessions::provision::dismiss_new(cx)
    {
        return;
    }
    let scope = Workspace::get(cx).scope().clone();
    cx.set_global(CreatingMission);
    open_chat_with(scope, OpenChat::Mission, draft, cx);
}

/// Starts a new mission that goes on with a past conversation, its first message ready to send.
pub(crate) fn go_on(scope: Scope, chat: Earlier, cx: &mut App) {
    if cx.has_global::<CreatingMission>() {
        return;
    }
    cx.set_global(CreatingMission);
    let draft = format!("Read {EARLIER}, our conversation so far, and go on from there.");
    open_chat_with(scope, OpenChat::GoOn(chat), Some(draft), cx);
}

pub(crate) fn open_chat(scope: Scope, open: OpenChat, cx: &mut App) {
    open_chat_with(scope, open, None, cx);
}

fn open_chat_with(scope: Scope, open: OpenChat, draft: Option<String>, cx: &mut App) {
    let mission = matches!(open, OpenChat::Mission | OpenChat::GoOn(_));
    let selected = Workspace::get(cx).scope().id().clone();
    let done = scope.open_chat(cx, open);
    kernel::spawn(cx, async move |cx| {
        let done = done.await;
        let opened = cx.update(|cx| {
            if mission {
                cx.remove_global::<CreatingMission>();
            }
            match done {
                Ok(opened) => Some(opened),
                Err(e) => {
                    kernel::activity::say(e.to_string(), true, cx);
                    None
                }
            }
        });
        let Some(opened) = opened else { return };
        let target = ScopeId {
            workspace: opened.workspace,
            ..scope.id().clone()
        };
        if scope.id().is_local() {
            cx.update(|cx| {
                if let Some(chat) = model::by_id(&target, &opened.id, cx) {
                    super::session::track(&chat, cx);
                    if let Some(draft) = draft {
                        super::session::seed_draft(&chat, draft, cx);
                    }
                    show_chat(&chat, cx);
                }
            });
            return;
        }
        let wait = cx.update(|cx| projected(target, opened.id, cx));
        if let Some(chat) = wait.await {
            cx.update(|cx| {
                if Workspace::get(cx).scope().id() == &selected {
                    if let Some(draft) = draft {
                        super::session::seed_draft(&chat, draft, cx);
                    }
                    show_chat(&chat, cx);
                }
            });
        } else {
            cx.update(|cx| kernel::activity::say("Waiting for the host chat", true, cx));
        }
    })
    .detach();
}

pub(super) fn projected(scope: ScopeId, id: String, cx: &mut App) -> Task<Option<Entity<Chat>>> {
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
        async move |cx| {
            let _watch = watch;
            let deadline = cx
                .background_executor()
                .timer(std::time::Duration::from_secs(12));
            match futures::future::select(rx, deadline).await {
                futures::future::Either::Left((Ok(chat), _)) => Some(chat),
                _ => None,
            }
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

pub(crate) fn open_in_host(repo: Option<String>, prompt: Option<String>, cx: &mut App) -> bool {
    let w = Workspace::get(cx);
    if w.scope().id().is_local() {
        return false;
    }
    let (scope, workset) = (w.scope().clone(), w.session_id().into());
    open_chat(
        scope,
        OpenChat::New {
            workset,
            repo,
            prompt: prompt.map(|p| (detached_core::backend::random(), p.into())),
        },
        cx,
    );
    true
}

pub(crate) fn fresh_session_chat(cx: &mut App) -> Option<(String, u32, Entity<Chat>)> {
    if !can_start(cx) {
        return None;
    }
    if Workspace::get(cx).session_id() == MAIN {
        let repo = main_chat_folder(cx)?;
        let n = fresh_for(&repo, Some(true), cx);
        let chat = session(&repo, n, cx);
        chat.update(cx, |s, cx| {
            s.all_repos = true;
            s.refresh_defaults(cx);
        });
        return Some((repo, n, chat));
    }
    let root = session_chat_root(cx)?;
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

pub(crate) fn choose_repo_chat(window: &mut Window, cx: &mut App) {
    if Workspace::get(cx).session_repos().is_empty() {
        need_repo(cx);
        return;
    }
    crate::search::choose_writable_checkout(
        "Choose checkout for new chat",
        |repo, _, cx| new_chat(repo, cx),
        window,
        cx,
    );
}

/// Shows a new chat on `repo`, reusing an untouched blank tab when possible.
pub fn new_chat(repo: String, cx: &mut App) {
    if read_only_target(&repo, cx) {
        kernel::activity::say(
            "Cannot start a chat in a read-only knowledge base repository",
            false,
            cx,
        );
        return;
    }
    if open_in_host(Some(repo.clone()), None, cx) {
        return;
    }
    if !can_open_here(&repo, cx) || !can_start(cx) {
        return;
    }
    let n = fresh(&repo, cx);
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
        kernel::activity::say(
            "Cannot start a chat in a read-only knowledge base repository",
            false,
            cx,
        );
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
    Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
    kernel::activity::say("Folder is gone; opened read-only from archive.", false, cx);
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
        kernel::session::archive(id.clone(), true, cx).detach();
        open_gone_in_archive(cwd, p, id, None, cx);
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

pub(super) fn end(
    repo: &str,
    n: u32,
    owner: Option<&(String, String)>,
    window: &mut Window,
    cx: &mut App,
) {
    let scope = Workspace::get(cx).scope().id().clone();
    if !scope.is_local() {
        return;
    }
    let chat = match owner {
        Some((workspace, workset)) => {
            model::find(&ScopeId::local(workspace.clone()), workset, repo, n, cx)
        }
        None => find(repo, n, cx),
    };
    if let Some(chat) = chat {
        model::close(&chat, cx);
    }
    if let Some((workspace, session)) = owner {
        let doc = Doc::Chat {
            repo: repo.into(),
            n,
        };
        return dock::close_chat(workspace, session, &doc, window, cx);
    }
    let (repo, gone) = (repo.to_string(), n);
    dock::close_docs(
        move |d| matches!(d, Doc::Chat { repo: r, n } if *r == repo && *n == gone),
        window,
        cx,
    );
}
