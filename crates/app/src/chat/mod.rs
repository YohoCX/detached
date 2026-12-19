//! The chats with the agent in the main area, any number per repo or folder, each on its own
//! sessions.

pub mod board;
mod list;
mod session;
mod settings;
mod view;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, PromptLevel, SharedString, StatefulInteractiveElement, Styled, Subscription,
    SystemNotification, Task, Window, div,
};

pub(crate) use kernel::chat::provider_config;
pub use kernel::chat::{Chat, State, done, provider, providers};
pub(crate) use view::{
    ChatView, ask_diff_in, ask_input, diff_text, render_diff, tool_summary_in, tool_title_in,
};

use crate::actions::{self, Registration};
use crate::dock::{self, AppSpec, DocKind};
use crate::util::first_line;
use detached_core::adapters::{CLAUDE, PROVIDERS, Provider};
use detached_core::error::{Error, Result};
use detached_core::sessions::{self, MAIN, Workset};
use kernel::activity::Activity;
use kernel::calls::{
    ArchiveHistory, AskAnswer, ChatAction, HistoryEdit, Machine, OpenChat, Scope, ScopeId,
    WriteOutcome,
};
use kernel::chat::{self as model, Chats};
use kernel::doc::Doc;
use kernel::session::{PromptState, Session};
use kernel::workspace::Workspace;
use ui::{self, Icon, theme};

struct CreatingMission;

impl Global for CreatingMission {}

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

fn session_in((ws, workset): (String, String), repo: &str, n: u32, cx: &mut App) -> Entity<Chat> {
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
    session::track(&chat, cx);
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

/// The current session's chat on `repo` numbered `n`.
pub fn find(repo: &str, n: u32, cx: &App) -> Option<Entity<Chat>> {
    let w = Workspace::get(cx);
    model::find(w.scope().id(), w.session_id(), repo, n, cx)
}

pub(crate) fn visibility(shown: &[(String, u32)], cx: &mut App) {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let workset = w.session_id();
    let chats: Vec<_> = model::locals(cx)
        .map(|chat| {
            let s = chat.read(cx);
            let visible = s.scope() == scope
                && s.owner().is_none_or(|(_, id)| id == workset)
                && shown
                    .iter()
                    .any(|(path, n)| *path == s.repo && *n == s.number);
            (chat.clone(), visible)
        })
        .collect();
    for (chat, visible) in &chats {
        if *visible != chat.read(cx).visible() {
            chat.update(cx, |chat, cx| chat.set_visible(*visible, cx));
        }
    }
    cx.defer(move |cx| {
        if !crate::shell::main_active(cx) {
            return;
        }
        let mut seen = false;
        for (chat, _) in chats {
            if chat.read(cx).visible() {
                seen |= session::mark_seen(&chat, cx);
            }
        }
        if seen {
            crate::shell::popups::waiting_hud::refresh(cx);
        }
    });
}

#[cfg(target_os = "macos")]
pub(crate) fn unseen_count(cx: &App) -> usize {
    session::unseen_count(cx)
}

/// A chat's place by name: the repo's, or the folder's with a slash.
pub fn label(path: &str, cx: &App) -> String {
    if let Some(name) = session_place(path, cx) {
        return name;
    }
    Workspace::get(cx)
        .session_repos()
        .iter()
        .find(|r| r.path == path)
        .map_or_else(|| repo_label(path, path, cx), |r| r.name.clone())
}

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
    dock::register_doc(cx, "chat", ChatDocs);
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
                view::ended(v, cx).is_some_and(|c| !c.read(cx).was_redirected() && archived(&c, cx))
            },
            cx,
        );
        dock::close_docs_where(|v, cx| view::ended(v, cx).is_some(), cx);
        if !open_after.is_empty() {
            cx.defer(move |cx| {
                for r in open_after {
                    open_gone_in_archive(r.repo, r.provider, r.id, Some(r.title), cx);
                }
            });
        }
    })
    .detach();
    cx.on_system_notification_response(|r, cx| {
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
                    say(err, cx);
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
    });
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
            |cx| active_stoppable(cx).is_some(),
            |window, cx| {
                if let Some(chat) = active_stoppable(cx) {
                    stop(&chat, window, cx);
                }
            },
        ),
    ]
}

fn active_stoppable(cx: &App) -> Option<Entity<Chat>> {
    let Doc::Chat { repo, n } = Workspace::get(cx).shown()? else {
        return None;
    };
    let chat = find(repo, *n, cx)?;
    let c = chat.read(cx);
    (c.can_stop(cx) && connected(c, cx)).then_some(chat)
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

fn archived(chat: &Entity<Chat>, cx: &App) -> bool {
    let chat = chat.read(cx);
    chat.owner().is_some_and(|(_, id)| {
        let sets = Workspace::get(cx).sessions_in(chat.scope());
        sets.iter().any(|s| s.id == id && s.archived.is_some())
    })
}

fn owned_here(chat: &Chat, cx: &App) -> bool {
    let w = Workspace::get(cx);
    chat.owner
        .as_ref()
        .is_none_or(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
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
        session::track(&chat, cx);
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
    Activity::global(cx).update(cx, |a, cx| {
        a.say(
            "Select a repository in this session to chat about",
            false,
            cx,
        )
    });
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

pub(crate) fn open_chat(scope: Scope, open: OpenChat, cx: &mut App) {
    open_chat_with(scope, open, None, cx);
}

fn open_chat_with(scope: Scope, open: OpenChat, draft: Option<String>, cx: &mut App) {
    let mission = matches!(open, OpenChat::Mission);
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
                    say(e, cx);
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
                    session::track(&chat, cx);
                    if let Some(draft) = draft {
                        session::seed_draft(&chat, draft, cx);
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
                        session::seed_draft(&chat, draft, cx);
                    }
                    show_chat(&chat, cx);
                }
            });
        } else {
            cx.update(|cx| say("Waiting for the host chat", cx));
        }
    })
    .detach();
}

fn projected(scope: ScopeId, id: String, cx: &mut App) -> Task<Option<Entity<Chat>>> {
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

pub(crate) fn send_to_host_session(
    scope: Scope,
    workset: String,
    chat: Option<Entity<Chat>>,
    receipt: String,
    text: String,
    cx: &App,
) -> Task<Result<(Entity<Chat>, PromptState)>> {
    let prompt = text.into();
    let start = if let Some(chat) = chat {
        let id = chat.read(cx).id().to_owned();
        let done = scope.chat_action(
            cx,
            id.clone(),
            ChatAction::Prompt {
                receipt: receipt.clone(),
                prompt,
            },
        );
        cx.spawn(async move |_| match done.await {
            WriteOutcome::Confirmed(()) => Ok(id),
            WriteOutcome::Refused(e) => Err(e),
            WriteOutcome::Unknown => {
                Err(Error::Other("The host did not confirm the prompt".into()))
            }
        })
    } else {
        let done = scope.open_chat(
            cx,
            OpenChat::New {
                workset,
                repo: None,
                prompt: Some((receipt.clone(), prompt)),
            },
        );
        cx.spawn(async move |_| done.await.map(|opened| opened.id))
    };
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let id = start.await?;
            let wait = cx.update(|cx| projected(scope.id().clone(), id, cx));
            let chat = wait
                .await
                .ok_or_else(|| Error::Other("Waiting for the host chat".into()))?;
            let (read, _watch) = cx.update(|cx| {
                let (tx, rx) = futures::channel::oneshot::channel();
                let state = move |chat: &Chat, cx: &App| {
                    if model::by_id(chat.scope(), chat.id(), cx).is_none() {
                        return Some(PromptState::Returned);
                    }
                    chat.prompt_state(&receipt, cx)
                        .filter(|state| *state != PromptState::Queued)
                };
                if let Some(state) = state(chat.read(cx), cx) {
                    let _ = tx.send(state);
                    return (rx, None);
                }
                let mut tx = Some(tx);
                let watch = cx.observe(&chat, move |chat, cx| {
                    if let Some(state) = state(chat.read(cx), cx)
                        && let Some(tx) = tx.take()
                    {
                        let _ = tx.send(state);
                    }
                });
                (rx, Some(watch))
            });
            read.await
                .map(|state| (chat, state))
                .map_err(|_| Error::Other("Waiting for the host prompt".into()))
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
    Activity::global(cx).update(cx, |a, cx| {
        a.say("Select a repository to chat about", false, cx)
    });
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
            && !session::has_draft(&chat, cx);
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
        Activity::global(cx).update(cx, |a, cx| {
            a.say(
                "Cannot start a chat in a read-only knowledge base repository",
                false,
                cx,
            )
        });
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
    session::seed_draft(&chat, draft, cx);
    reveal(&chat, cx);
}

/// Sends `prompt` in a chat on `repo` with nothing in it, and shows it.
pub fn ask(repo: String, prompt: String, cx: &mut App) {
    if read_only_target(&repo, cx) {
        Activity::global(cx).update(cx, |a, cx| {
            a.say(
                "Cannot start a chat in a read-only knowledge base repository",
                false,
                cx,
            )
        });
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

pub(crate) fn route(id: &ScopeId, cx: &App) -> Option<Scope> {
    if id.is_local() {
        Some(Scope::local(id.workspace.clone()))
    } else {
        Workspace::get(cx).scope_in(id).cloned()
    }
}

pub(crate) fn connected(chat: &Chat, cx: &App) -> bool {
    route(chat.scope(), cx).is_some_and(|scope| scope.is_connected())
}

pub(crate) fn say(message: impl ToString, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| a.say(message.to_string(), true, cx));
}

pub(crate) fn command(chat: &Entity<Chat>, action: ChatAction, cx: &mut App) {
    let chat = chat.read(cx);
    let Some(scope) = route(chat.scope(), cx) else {
        return say("Host workspace is unavailable", cx);
    };
    let save_defaults = matches!(action, ChatAction::SaveDefaults);
    let done = scope.chat_action(cx, chat.id().into(), action);
    kernel::spawn(cx, async move |cx| match done.await {
        WriteOutcome::Confirmed(()) if save_defaults => cx.update(|cx| {
            Activity::global(cx).update(cx, |a, cx| a.say("Chat defaults saved", false, cx));
        }),
        WriteOutcome::Confirmed(()) => {}
        WriteOutcome::Refused(e) => cx.update(|cx| say(e, cx)),
        WriteOutcome::Unknown => cx.update(|cx| say("The host did not confirm the outcome", cx)),
    })
    .detach();
}

pub(crate) fn answer(run: &Entity<Session>, id: String, answer: AskAnswer, cx: &mut App) {
    let s = run.read(cx);
    let Some(scope) = route(s.workspace(), cx) else {
        return say("Host workspace is unavailable", cx);
    };
    let done = scope.answer_ask(cx, s.entry_id().into(), id, answer);
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| say(e, cx));
        }
    })
    .detach();
}

pub(crate) fn stop(chat: &Entity<Chat>, window: &mut Window, cx: &mut App) {
    let Some(session) = chat.read(cx).current().cloned() else {
        return;
    };
    let entry = session.read(cx).entry_id().to_string();
    let chat = chat.clone();
    confirm_stop(session, window, cx, move |cx| {
        command(&chat, ChatAction::Stop { entry }, cx);
    });
}

pub(crate) fn confirm_stop(
    session: Entity<Session>,
    window: &mut Window,
    cx: &mut App,
    stop: impl FnOnce(&mut App) + 'static,
) {
    let affected = kernel::inbox::stop_preview(cx, session.read(cx));
    if affected.is_empty() {
        stop(cx);
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        "Stop this group?",
        Some(&affected.join("\n")),
        &["Cancel", "Stop group"],
        cx,
    );
    crate::spawn_window(window, cx, async move |cx| {
        if matches!(answer.await, Ok(1)) {
            let _ = cx.update(|_, cx| {
                if kernel::inbox::stop_preview(cx, session.read(cx)) == affected {
                    stop(cx);
                } else {
                    say(
                        "The group changed. Open Stop to review its current workers and steps.",
                        cx,
                    );
                }
            });
        }
    })
    .detach();
}

fn can_start(cx: &mut App) -> bool {
    Workspace::get(cx).scope().id().is_local() && model::can_start(cx)
}

fn open_gone_in_archive(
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
    Activity::global(cx).update(cx, |a, cx| {
        a.say("Folder is gone; opened read-only from archive.", false, cx)
    });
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
            && !session::has_draft(chat, cx)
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

fn end(repo: &str, n: u32, owner: Option<&(String, String)>, window: &mut Window, cx: &mut App) {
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

/// The chats open in this run, by place and number.
pub fn open(cx: &App) -> Vec<(String, u32, Entity<Chat>)> {
    let mut all: Vec<_> = registered(cx)
        .map(|(r, n, s)| (r.clone(), n, s.clone()))
        .collect();
    all.sort_by_cached_key(|(_, n, chat)| (chat_place(chat.read(cx), cx), *n));
    all
}

/// The active workspace's chats.
fn registered(cx: &App) -> impl Iterator<Item = (&String, u32, &Entity<Chat>)> {
    model::all(Workspace::get(cx).scope().id(), cx).map(|s| {
        let chat = s.read(cx);
        (&chat.repo, chat.number, s)
    })
}

pub(crate) fn observe_open<V: 'static>(cx: &mut Context<V>) -> Subscription {
    cx.observe_global::<Chats>(|_, cx| cx.notify())
}

#[derive(Clone)]
pub(crate) struct Tab {
    pub owner: Option<(String, String)>,
    pub repo: String,
    pub n: u32,
    pub place: String,
    pub chat: Option<Entity<Chat>>,
}

pub(crate) fn tabs(cx: &App) -> Vec<Tab> {
    tabs_in(None, cx)
}

pub(crate) fn session_tabs(cx: &App) -> Vec<Tab> {
    tabs_in(Some(Workspace::get(cx).session_id()), cx)
}

/// `tabs` and the registered chats `keep` takes that have none.
pub(crate) fn with_untabbed(
    mut tabs: Vec<Tab>,
    keep: impl Fn(&Chat) -> bool,
    cx: &App,
) -> Vec<Tab> {
    for (repo, n, chat) in registered(cx) {
        let s = chat.read(cx);
        let tabbed = |t: &Tab| t.repo == *repo && t.n == n && t.owner == s.owner;
        if keep(s) && !tabs.iter().any(tabbed) {
            tabs.push(Tab {
                owner: s.owner.clone(),
                place: chat_place(s, cx),
                repo: repo.clone(),
                n,
                chat: Some(chat.clone()),
            });
        }
    }
    tabs
}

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
        if let Some(title) = model::title_of(&self.key(cx), cx) {
            return title;
        }
        if let Some(s) = &self.worker {
            let s = s.read(cx);
            if let Some(id) = &s.id {
                let scope = s.workspace();
                if let Some(dispatch) = kernel::inbox::Messages::in_scope(scope, cx)
                    .and_then(|m| m.saved.dispatches.get(id))
                {
                    return &dispatch.brief;
                }
                if let Some(plan) = kernel::session::plan_loop::plans(scope, cx)
                    .find(|p| p.step.worker.as_ref() == Some(id))
                {
                    return &plan.step.item;
                }
            }
            return s
                .items
                .iter()
                .find_map(|item| match item {
                    kernel::session::Item::User(text) => Some(text.as_str()),
                    _ => None,
                })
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

    pub fn state(&self, cx: &App) -> State {
        if let Some(chat) = &self.tab.chat {
            return chat.read(cx).state(cx);
        }
        if let Some(worker) = &self.worker {
            let run = worker.read(cx);
            if run.is_waiting() {
                return State::Waiting;
            }
            if run.busy() {
                return State::Working;
            }
            return match run.state {
                kernel::session::State::Ended(
                    kernel::session::End::Crashed(_) | kernel::session::End::Failed(_),
                ) => State::Failed,
                _ => State::Idle,
            };
        }
        State::Idle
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
        let renamable = scope.is_connected() && owned == Some(true);
        Some(ConversationHistory {
            edit: HistoryEdit {
                provider: provider.into(),
                repo: self.tab.repo.clone(),
                id: id.into(),
                archived: Some(true),
            },
            tab: (!self.past_only && scope.id().is_local()).then(|| self.tab.clone()),
            enabled: renamable
                && self.worker.is_none()
                && live.is_none_or(|c| !c.busy(cx) && !c.terminal),
            renamable,
            scope,
        })
    }

    pub fn can_end(&self) -> bool {
        !self.past_only && self.worker.is_none()
    }

    pub fn end(&self, window: &mut Window, cx: &mut App) {
        let tab = &self.tab;
        if let Some(chat) = tab.chat.as_ref().filter(|c| c.read(cx).is_mirror()) {
            command(chat, ChatAction::End, cx);
        } else {
            end(&tab.repo, tab.n, tab.owner.as_ref(), window, cx);
        }
    }

    pub fn rename(&self, window: &mut Window, cx: &mut App) {
        if let Some(h) = self.history(cx).filter(|h| h.renamable) {
            rename(h.scope, h.edit.id, &self.title(cx), window, cx);
        }
    }

    pub fn menu(&self, cx: &App) -> ui::Menu {
        let history = self.history(cx);
        let renamable = history.as_ref().is_some_and(|h| h.renamable);
        let mut menu = history.map_or_else(ui::Menu::default, ConversationHistory::menu);
        if renamable {
            let chat = self.clone();
            menu = menu.item("Rename conversation…", move |w, cx| chat.rename(w, cx));
        }
        if self.can_end() {
            let chat = self.clone();
            menu = menu.item("End chat", move |window, cx| chat.end(window, cx));
        }
        let chat = self.clone();
        menu.item("Open conversation", move |window, cx| {
            crate::shell::enter_session(window, cx);
            chat.open(cx);
        })
    }

    pub fn open(&self, cx: &mut App) {
        let Tab { owner, repo, n, .. } = &self.tab;
        let local = Workspace::get(cx).scope().id().is_local();
        if local && !Path::new(repo).is_dir() {
            let close_saved = |cx: &mut App| {
                if !self.past_only
                    && self.tab.chat.is_none()
                    && let Some((ws, session)) = owner
                {
                    dock::close_chat_later(
                        ws.clone(),
                        session.clone(),
                        Doc::Chat {
                            repo: repo.clone(),
                            n: *n,
                        },
                        cx,
                    );
                }
            };
            if let Some((p, id, title)) = &self.past {
                close_saved(cx);
                kernel::session::archive(id.clone(), true, cx).detach();
                open_gone_in_archive(repo.clone(), p, id.clone(), title.clone(), cx);
                return;
            }
            if let Some(chat) = &self.tab.chat
                && let Some(id) = chat.read(cx).conversation(cx).map(String::from)
            {
                let (p, title) = (
                    chat.read(cx).provider,
                    chat.read(cx).topic(cx).map(String::from),
                );
                model::close(chat, cx);
                kernel::session::archive(id.clone(), true, cx).detach();
                open_gone_in_archive(repo.clone(), p, id, title, cx);
                return;
            }
            if let Some((ws, session)) = owner {
                if let Some(r) = model::archived_at_cached(ws, session, repo, *n, cx) {
                    close_saved(cx);
                    if !r.archived {
                        kernel::session::archive(r.id.clone(), true, cx).detach();
                    }
                    open_gone_in_archive(r.repo, r.provider, r.id, Some(r.title), cx);
                    return;
                }
                let lookup = model::archived_at(ws.clone(), session.clone(), repo.clone(), *n, cx);
                let this = self.clone();
                let past_only = self.past_only;
                let has_chat = self.tab.chat.is_some();
                let (ws, session, repo, n) = (ws.clone(), session.clone(), repo.clone(), *n);
                kernel::spawn(cx, async move |cx| {
                    let found = lookup.await;
                    cx.update(|cx| {
                        if let Some(r) = found {
                            if !past_only && !has_chat {
                                dock::close_chat_later(ws, session, Doc::Chat { repo, n }, cx);
                            }
                            if !r.archived {
                                kernel::session::archive(r.id.clone(), true, cx).detach();
                            }
                            open_gone_in_archive(r.repo, r.provider, r.id, Some(r.title), cx);
                        } else {
                            this.open_live(cx);
                        }
                    });
                })
                .detach();
                return;
            }
        }
        self.open_live(cx);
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
            return say(format!("{} is disabled in Settings › Agents", p.name), cx);
        }
        let n = next_owned_number(scope.id(), &owner.1, repo, cx);
        let chat = session_in(owner.clone(), repo, n, cx);
        chat.update(cx, |c, cx| c.open_past(p, id.clone(), cx));
        show_chat(&chat, cx);
    }
}

pub(crate) fn history_menu(
    edit: HistoryEdit,
    tab: Option<Tab>,
    enabled: bool,
    cx: &App,
) -> ui::Menu {
    let scope = Workspace::get(cx).scope().clone();
    ConversationHistory {
        enabled: enabled && scope.is_connected(),
        renamable: false,
        scope,
        edit,
        tab,
    }
    .menu()
}

#[derive(Clone)]
pub(crate) struct ConversationHistory {
    scope: Scope,
    edit: HistoryEdit,
    tab: Option<Tab>,
    pub enabled: bool,
    pub renamable: bool,
}

impl ConversationHistory {
    pub fn delete_note(&self) -> Option<String> {
        let p = provider(&self.edit.provider);
        (p.delete == detached_core::adapters::DeletePolicy::KeepExternal)
            .then(|| format!("{} keeps its copy.", p.name))
    }

    pub fn apply(mut self, archived: Option<bool>, window: &mut Window, cx: &mut App) {
        if self.enabled {
            self.edit.archived = archived;
            edit_history(self.scope, self.edit, self.tab, window, cx);
        }
    }

    fn menu(self) -> ui::Menu {
        let archived = self.edit.archived;
        let label = if archived == Some(true) {
            "Archive conversation"
        } else {
            "Unarchive conversation"
        };
        let archive = self.clone();
        ui::Menu::default()
            .item_if(self.enabled, label, move |w, cx| {
                archive.clone().apply(archived, w, cx)
            })
            .item_if(self.enabled, "Delete conversation…", move |window, cx| {
                let target = self.clone();
                let prompt = window.prompt(
                    gpui_kit::PromptLevel::Warning,
                    "Delete this conversation?",
                    target.delete_note().as_deref(),
                    &["Delete", "Cancel"],
                    cx,
                );
                crate::spawn_window(window, cx, async move |cx| {
                    if matches!(prompt.await, Ok(0)) {
                        _ = cx.update(|window, cx| target.apply(None, window, cx));
                    }
                })
                .detach();
            })
    }
}

/// Asks for conversation `id`'s new title and saves it.
pub(crate) fn rename(scope: Scope, id: String, title: &str, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(title.to_string()));
    window
        .subscribe(&input, cx, move |input, e: &InputEvent, window, cx| {
            let title = input.read(cx).value().trim().to_string();
            if !matches!(e, InputEvent::PressEnter { .. }) || title.is_empty() {
                return;
            }
            let done = scope.retitle_chat(cx, id.clone(), title);
            crate::shell::close_overlay(window, cx);
            kernel::spawn(cx, async move |cx| {
                if let Err(e) = done.await {
                    cx.update(|cx| say(e, cx));
                }
            })
            .detach();
        })
        .detach();
    let field = input.clone();
    let layer = ui::Layer::new(
        "chat.rename",
        "Rename conversation",
        ui::overlay::Kind::sheet(ui::overlay::size::SHEET),
        move |_, cx| {
            div()
                .p(ui::space::XL)
                .child(ui::input(&field, cx).id("chat.rename.title"))
                .into_any_element()
        },
    );
    crate::shell::open_overlay(layer, window, cx);
    input.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
}

fn edit_history(
    scope: Scope,
    edit: HistoryEdit,
    tab: Option<Tab>,
    window: &mut Window,
    cx: &mut App,
) {
    let done = scope.edit_chat_history(cx, edit.clone());
    crate::spawn_window(window, cx, async move |cx| {
        let result = done.await;
        _ = cx.update(|window, cx| {
            if let Err(error) = result {
                return say(error, cx);
            }
            if let Some(Tab {
                owner: Some((ws, session)),
                repo,
                n,
                ..
            }) = tab
                && model::find(scope.id(), &session, &repo, n, cx).is_none()
            {
                dock::close_chat(&ws, &session, &Doc::Chat { repo, n }, window, cx);
            }
            if edit.archived.is_none() {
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

fn next_owned_number(scope: &ScopeId, session: &str, repo: &str, cx: &App) -> u32 {
    dock::session_chats(&scope.workspace, session, cx)
        .into_iter()
        .filter(|(path, _)| path == repo)
        .map(|(_, n)| n)
        .chain(
            model::all(scope, cx)
                .map(|c| c.read(cx))
                .filter(|c| c.repo == repo && c.owned_by(&scope.workspace, session))
                .map(|c| c.number),
        )
        .chain(
            model::placed(&scope.workspace, session, cx)
                .into_iter()
                .filter(|(_, _, cwd, _)| *cwd == repo)
                .filter_map(|(.., home)| home.tab),
        )
        .max()
        .map_or(0, |n| n.saturating_add(1))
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
                place: place_in(&repo, set, cx),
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
                        place: place_in(cwd, set, cx),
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
                    place: place_in(cwd, set, cx),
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
    let plans: Vec<_> = kernel::session::plan_loop::plans(scope, cx)
        .filter(|p| p.workset == session)
        .collect();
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
                    place: place_in(&run.spec.repo, set, cx),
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
            && (plans.iter().any(|p| p.conductor == key)
                || messages.is_some_and(|m| {
                    m.saved.dispatches.values().any(|d| d.conductor == key)
                        || m.saved.inboxes.get(&key).is_some_and(|inbox| {
                            inbox.messages.iter().any(|m| m.report && m.from != key)
                        })
                })
                || session != MAIN
                    && (sessions::chat_owner(kernel::core(cx), &row.tab.repo)
                        == Some((ws, session))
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
            .map(|d| &d.conductor)
            .or_else(|| {
                plans
                    .iter()
                    .find(|p| p.step.worker.as_ref() == Some(&key))
                    .map(|p| &p.conductor)
            });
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
) -> std::collections::BTreeMap<String, &'a kernel::inbox::Message> {
    let mut reports = std::collections::BTreeMap::new();
    let Some(messages) = kernel::inbox::Messages::in_scope(scope, cx) else {
        return reports;
    };
    for chat in chats {
        let id = chat.key(cx);
        if let Some(inbox) = messages.saved.inboxes.get(&id) {
            for message in inbox.messages.iter().rev() {
                if message.report && message.from != id {
                    reports.entry(message.from.clone()).or_insert(message);
                }
            }
        }
    }
    reports
}

/// The current session's active or primary chat: the shown chat, else waiting/working, else first.
pub(crate) fn session_primary(cx: &App) -> Option<(String, u32, Entity<Chat>)> {
    let w = Workspace::get(cx);
    if let Some(Doc::Chat { repo, n }) = w.shown()
        && let Some(c) = find(repo, *n, cx)
    {
        return Some((repo.clone(), *n, c));
    }
    let ws = w.id()?;
    let sid = w.session_id();
    let mine: Vec<_> = open(cx)
        .into_iter()
        .filter(|(.., c)| c.read(cx).owned_by(ws, sid))
        .collect();
    mine.iter()
        .find(|(.., c)| matches!(c.read(cx).state(cx), State::Waiting | State::Working))
        .or_else(|| mine.first())
        .cloned()
}

/// Returns the current session's primary chat, assigning a scratch folder if a named session has none.
pub(crate) fn ensure_session_chat(cx: &mut App) -> Option<(String, u32, Entity<Chat>)> {
    if let Some(found) = session_primary(cx) {
        return Some(found);
    }
    if let Some(tab) = session_tabs(cx).into_iter().next() {
        let chat = tab_session(&tab.repo, tab.n, cx)?;
        return Some((tab.repo, tab.n, chat));
    }
    fresh_session_chat(cx)
}

fn ext_doc_filename(title: &str, id: &str) -> String {
    const MAX_BYTES: usize = 120;
    let sanitize = |raw: &str| {
        let mut cleaned = String::new();
        for c in raw
            .trim_matches(|c: char| c.is_whitespace() || c == '.')
            .chars()
        {
            let c = if c.is_control()
                || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '-'
            } else {
                c
            };
            if cleaned.len() + c.len_utf8() > MAX_BYTES {
                break;
            }
            cleaned.push(c);
        }
        cleaned
            .trim_matches(|c: char| c.is_whitespace() || c == '.')
            .to_owned()
    };
    let stem = [title, id]
        .into_iter()
        .map(sanitize)
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "document".into());
    format!("{stem}.md")
}

/// Attaches an external plugin document as a prompt context chip to the active or session chat.
pub(crate) fn attach_external_doc(
    doc: detached_core::ext_docs::ExternalDoc,
    window: &mut Window,
    cx: &mut App,
) {
    let mut text = String::new();
    if let Some(url) = &doc.url {
        text.push_str(&format!("<!-- Source: {} ({url}) -->\n", doc.provider_name));
    }
    text.push_str(&doc.markdown);
    let part = detached_core::backend::Part::File {
        path: PathBuf::from(ext_doc_filename(&doc.title, &doc.id)),
        text: Some(text),
    };
    let view = if let Some(view) = crate::shell::active_chat_only(window, cx) {
        Some(view)
    } else {
        let target = match Workspace::get(cx).shown() {
            Some(Doc::Chat { repo, n }) => Some((repo.clone(), *n)),
            _ => ensure_session_chat(cx).map(|(repo, n, _)| (repo, n)),
        };
        target.and_then(|(repo, n)| {
            dock::open_doc_view(Doc::Chat { repo, n }, window, cx)?
                .downcast::<view::ChatView>()
                .ok()
        })
    };
    match view {
        Some(view) => view.update(cx, |v, cx| v.attach_part(part, window, cx)),
        None => say("Open a repository or session chat first", cx),
    }
}

fn tabs_in(only_session: Option<&str>, cx: &App) -> Vec<Tab> {
    let w = Workspace::get(cx);
    let Some(workspace) = w.id() else {
        return vec![];
    };
    if !w.scope().id().is_local() {
        return model::all(w.scope().id(), cx)
            .filter(|chat| only_session.is_none_or(|id| chat.read(cx).owned_by(workspace, id)))
            .map(|chat| {
                let data = chat.read(cx);
                Tab {
                    owner: data.owner.clone(),
                    repo: data.repo.clone(),
                    n: data.number,
                    place: chat_place(data, cx),
                    chat: Some(chat.clone()),
                }
            })
            .collect();
    }
    let mut tabs = Vec::new();
    let sets = w.sessions().iter().filter(|s| s.visible());
    for set in std::iter::once(None).chain(sets.map(Some)) {
        let session = set.map_or(MAIN, |s| s.id.as_str());
        if only_session.is_some_and(|id| id != session) {
            continue;
        }
        for (repo, n) in dock::session_chats(workspace, session, cx) {
            let chat = model::find(w.scope().id(), session, &repo, n, cx);
            let place = place_in(&repo, set, cx);
            tabs.push(Tab {
                owner: Some((workspace.into(), session.into())),
                repo,
                n,
                place,
                chat,
            });
        }
    }
    tabs.sort_by(|a, b| (&a.place, a.n, &a.repo).cmp(&(&b.place, b.n, &b.repo)));
    tabs
}

fn place_in(repo: &str, set: Option<&Workset>, cx: &App) -> String {
    if let Some(name) = session_place(repo, cx) {
        return name;
    }
    let origin = set
        .and_then(|s| s.members.iter().find(|m| m.path == repo))
        .map_or(repo, |m| m.repo.as_str());
    repo_label(repo, origin, cx)
}

fn session_place(repo: &str, cx: &App) -> Option<String> {
    if !Workspace::get(cx).scope().id().is_local() {
        return None;
    }
    let (ws, id) = sessions::chat_owner(kernel::core(cx), repo)?;
    Some(session_workset(ws, id, cx).map_or_else(|| "Session".into(), |s| s.name.clone()))
}

fn session_workset<'a>(ws: &str, id: &str, cx: &'a App) -> Option<&'a Workset> {
    let w = Workspace::get(cx);
    w.sessions()
        .iter()
        .find(|s| w.id() == Some(ws) && s.id == id)
}

fn repo_label(repo: &str, path: &str, cx: &App) -> String {
    Workspace::get(cx)
        .repos()
        .iter()
        .find(|r| r.path == path)
        .map_or_else(
            || format!("{}/", crate::util::folder_name(repo)),
            |r| r.name.clone(),
        )
}

pub(crate) fn chat_place(chat: &Chat, cx: &App) -> String {
    if let Some(name) = session_place(&chat.repo, cx) {
        return name;
    }
    if chat.is_mirror()
        && let Some((_, id)) = chat.owner()
        && let Some(set) = Workspace::get(cx).sessions().iter().find(|s| s.id == id)
        && !chat.checkouts.iter().any(|r| r.path == chat.repo)
    {
        return set.name.clone();
    }
    chat.checkouts
        .iter()
        .find(|r| r.path == chat.repo)
        .map_or_else(
            || repo_label(&chat.repo, &chat.repo, cx),
            |r| r.name.clone(),
        )
}

/// The open chats with something in them, each as "place · title".
pub fn live(cx: &App) -> Vec<String> {
    let live = model::locals(cx)
        .map(|chat| (&chat.read(cx).repo, chat.read(cx).number, chat))
        .filter(|(.., s)| !s.read(cx).is_new(cx));
    let mut live: Vec<_> = live.collect();
    live.sort_by_cached_key(|(_, n, chat)| (chat_place(chat.read(cx), cx), *n));
    live.into_iter()
        .map(|(repo, n, chat)| named(repo.clone(), n, chat, cx))
        .collect()
}

/// A chat by its place and its tab's title.
fn named(repo: String, n: u32, chat: &Entity<Chat>, cx: &App) -> String {
    let place = chat_place(chat.read(cx), cx);
    format!(
        "{place} · {}",
        chat.read(cx)
            .topic(cx)
            .map(first_line)
            .map_or_else(|| tab_title(&repo, n, cx), SharedString::from,)
    )
}

/// Resets the idle open chat that shows past conversation `id`, which is going away.
pub fn forget(id: &str, cx: &mut App) {
    for (.., s) in open(cx) {
        let reset = s.read(cx).shows(id, cx) && !s.read(cx).busy(cx);
        if reset {
            s.update(cx, |s, cx| s.reset(cx));
        }
    }
}

/// The open chat on conversation `id` as "place · title", a worker as "Worker · task", else
/// the id's first 8 characters.
pub fn name_of(id: &str, cx: &App) -> String {
    let chat = open(cx)
        .into_iter()
        .find(|(.., s)| s.read(cx).conversation(cx) == Some(id));
    if let Some((repo, n, chat)) = chat {
        return named(repo, n, &chat, cx);
    }
    let worker = kernel::session::all(cx).find(|s| {
        let s = s.read(cx);
        s.is_worker() && s.id.as_deref() == Some(id)
    });
    match worker {
        Some(s) => {
            let task = s.read(cx).items.iter().find_map(|i| match i {
                kernel::session::Item::User(t) => Some(t.as_str()),
                _ => None,
            });
            let mut lines = task.unwrap_or_default().lines().map(str::trim);
            // A plan step's brief opens with an "Item" heading over the item's text.
            let topic = match lines.find(|l| !l.is_empty()) {
                Some("Item") => lines.find(|l| !l.is_empty()),
                line => line,
            };
            topic.map_or_else(
                || "Worker".into(),
                |t| format!("Worker · {}", first_line(t)),
            )
        }
        None => id.chars().take(8).collect(),
    }
}

/// How a chat stands: working, waiting for you, done, stopped, failed, or not started.
pub(crate) fn state_icon(state: State, cx: &App) -> AnyElement {
    let t = theme(cx);
    let (icon, color) = match state {
        State::Working => return ui::icon_slot(ui::spinner(t.accent)).into_any_element(),
        State::Waiting => (Icon::Question, t.warning),
        State::Done => (Icon::Check, t.success),
        State::Stopped => (Icon::Stop, t.muted),
        State::Failed => (Icon::Error, t.error),
        State::Idle => (Icon::Chat, t.muted),
    };
    ui::icon_slot(
        div()
            .text_color(color)
            .child(icon.size(ui::theme::control::SMALL_ICON)),
    )
    .into_any_element()
}

pub(crate) fn tab_title(repo: &str, n: u32, cx: &App) -> SharedString {
    let chat = find(repo, n, cx).map(|s| s.read(cx));
    match chat.and_then(|c| c.title(cx)) {
        Some(title) => first_line(title).into(),
        None => title_with_topic(repo, chat.and_then(|c| c.topic(cx)), cx),
    }
}

pub(crate) fn title_with_topic(repo: &str, topic: Option<&str>, cx: &App) -> SharedString {
    let mission = (Workspace::get(cx).scope().id().is_local())
        .then(|| sessions::chat_owner(kernel::core(cx), repo))
        .flatten()
        .and_then(|(ws, id)| session_workset(ws, id, cx))
        .filter(|set| set.tab_only());
    match (mission, topic) {
        (Some(set), topic) if set.name != sessions::NEW_MISSION || topic.is_none() => {
            set.name.clone().into()
        }
        (_, Some(topic)) => first_line(topic).into(),
        _ => "New chat".into(),
    }
}

struct ChatDocs;

impl DocKind for ChatDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "chats"
    }
    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Chat { repo, n } = doc else {
            unreachable!()
        };
        match tab_session(repo, *n, cx) {
            Some(chat) => cx.new(|cx| view::ChatView::new(chat, window, cx)).into(),
            None => cx.new(|_| view::Unavailable).into(),
        }
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::Chat { n: 0, .. } => "doc.chat".into(),
            Doc::Chat { n, .. } => format!("doc.chat.{n}").into(),
            _ => unreachable!(),
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::Chat { repo, n } = doc else {
            unreachable!()
        };
        tab_title(repo, *n, cx)
    }

    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Chat { repo, n } = doc else {
            return None;
        };
        let chat = find(repo, *n, cx);
        let name = chat
            .as_ref()
            .map_or(CLAUDE.name, |s| s.read(cx).provider.name);
        let place = chat
            .as_ref()
            .map_or_else(|| label(repo, cx), |s| chat_place(s.read(cx), cx));
        // The tab clips its topic, and two workers' briefs often start alike.
        let topic = chat
            .as_ref()
            .and_then(|s| {
                s.read(cx)
                    .topic(cx)?
                    .lines()
                    .next()
                    .map(|l| crate::util::clip(l, 200))
            })
            .filter(|line| first_line(line) != *line);
        Some(match topic {
            Some(line) => format!("{line}\n{name} · {place}").into(),
            None => format!("{name} · {place}").into(),
        })
    }

    /// While it works or waits for you; reserves a fixed slot so tabs keep their width.
    fn badge(&self, doc: &Doc, cx: &App) -> Option<AnyElement> {
        let Doc::Chat { repo, n } = doc else {
            unreachable!()
        };
        let active = find(repo, *n, cx)
            .map(|c| c.read(cx).state(cx))
            .filter(|s| matches!(s, State::Working | State::Waiting));
        Some(match active {
            Some(state) => div()
                .id(SharedString::from(format!("{}.state", self.id(doc))))
                .test_support()
                .flex_none()
                .aria_label(SharedString::from(format!("{state:?}")))
                .child(state_icon(state, cx))
                .into_any_element(),
            None => ui::icon_slot(div()).into_any_element(),
        })
    }

    /// Only a chat with nothing in it closes with its tab; the others go on under their owner.
    fn closing(&self, doc: &Doc, scope: &ScopeId, workset: &str, cx: &mut App) {
        if scope.is_local()
            && let Doc::Chat { repo, n } = doc
            && let Some(chat) = model::find(scope, workset, repo, *n, cx)
            && chat.read(cx).is_new(cx)
        {
            model::close(&chat, cx);
        }
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<view::ChatView>() {
            v.update(cx, |v, cx| v.focus(window, cx));
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let view = view.clone().downcast::<view::ChatView>().ok()?;
        Some(view.read(cx).input_focus(cx))
    }

    /// Shown again, it keeps its view and takes the cursor.
    fn replace(
        &self,
        view: &AnyView,
        old: &Doc,
        new: &Doc,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if old != new {
            return false;
        }
        let Doc::Chat { repo, n } = new else {
            return false;
        };
        let Some(chat) = find(repo, *n, cx) else {
            return false;
        };
        let Ok(view) = view.clone().downcast::<view::ChatView>() else {
            return false;
        };
        if !view.read(cx).shows(&chat) {
            return false;
        }
        view.update(cx, |v, cx| v.focus(window, cx));
        true
    }
}

pub(crate) fn alert_waiting(chat: &Entity<Chat>, summary: &str, cx: &App) -> String {
    let chat = chat.read(cx);
    let topic = first_line(chat.topic(cx).unwrap_or("New chat"));
    let (title, body) = if chat.scope().is_local() {
        (
            format!("{} is waiting for you", chat.provider.name),
            format!("{} · {topic}", chat_place(chat, cx)),
        )
    } else {
        let host = crate::waiting::machine_name(Some(chat.scope()), cx);
        (format!("{host} — {topic}"), summary.into())
    };
    notify_chat("waiting-chat", chat, title, body, cx)
}

fn notify_chat(kind: &str, chat: &Chat, title: String, body: String, cx: &App) -> String {
    let host = match &chat.scope().machine {
        Machine::Local => None,
        Machine::Host(id) => Some(id.as_str()),
    };
    let tag = format!("{kind}:{}", serde_json::json!([host, chat.id()]));
    cx.show_system_notification(SystemNotification {
        tag: tag.clone().into(),
        title: title.into(),
        body: body.into(),
        actions: vec![],
    });
    tag
}

fn alert_completion(chat: &Entity<Chat>, failed: bool, cx: &mut App) {
    let chat = chat.read(cx);
    let name = chat.provider.name;
    let body = format!(
        "{} · {}",
        chat_place(chat, cx),
        chat.topic(cx).unwrap_or("New chat")
    );
    let title = if failed { "failed" } else { "is done" };
    notify_chat("chat", chat, format!("{name} {title}"), body, cx);
    if let Some(w) = crate::shell::main_window(cx) {
        w.update(cx, |_, w, _| w.request_attention()).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::ext_doc_filename;

    #[test]
    fn ext_doc_filename_sanitizes_illegal_chars_fallbacks_and_length() {
        assert_eq!(
            ext_doc_filename("API Rate Limits", "id"),
            "API Rate Limits.md"
        );
        assert_eq!(
            ext_doc_filename("RFC: Auth/Rotation? *\"<>|\n\0", "id"),
            "RFC- Auth-Rotation- -------.md"
        );
        assert_eq!(ext_doc_filename("   ", "space/doc:42"), "space-doc-42.md");
        assert_eq!(ext_doc_filename("...", " . "), "document.md");
        assert_eq!(ext_doc_filename("Title. . ", "id"), "Title.md");
        let long = format!("{}.tail", "a".repeat(119));
        let bounded = ext_doc_filename(&long, "id");
        assert_eq!(bounded, format!("{}.md", "a".repeat(119)));
        assert!(bounded.len() <= 123);
    }
}
