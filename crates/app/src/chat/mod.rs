//! The chats with the agent in the main area, any number per repo or folder, each on its own
//! sessions.

mod list;
mod session;
mod settings;
mod view;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    SystemNotification, Window, div, px,
};

pub use session::{Chat, State};
pub(crate) use view::{ChatView, ask_input};

use crate::actions::{self, Registration};
use crate::dock::{self, AppSpec, DocKind};
use crate::ui::{self, Icon, theme};
use crate::util::first_line;
use detached_core::adapters::{CLAUDE, Config, PROVIDERS, Provider};
use detached_core::backend::StopReason;
use detached_core::sessions::{self, MAIN, Workset};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::doc::Doc;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

/// Chats outlive their page, which goes when another document is shown.
#[derive(Default)]
struct Chats(BTreeMap<(String, u32), Entity<Chat>>);

impl Global for Chats {}

struct CreatingMission;

impl Global for CreatingMission {}

/// Whether a turn that ended so went to its end.
pub fn done(stop: Option<StopReason>) -> bool {
    stop.is_some_and(|s| s != StopReason::Cancelled)
}

/// Chat `n` on `repo`, new if there is none.
pub fn session(repo: &str, n: u32, cx: &mut App) -> Entity<Chat> {
    if let Some(s) = find(repo, n, cx) {
        return s;
    }
    let s = cx.new(|cx| Chat::new(repo.to_string(), cx));
    cx.default_global::<Chats>()
        .0
        .insert((repo.into(), n), s.clone());
    cx.defer(dock::sync_chat_visibility);
    s
}

pub fn find(repo: &str, n: u32, cx: &App) -> Option<Entity<Chat>> {
    cx.try_global::<Chats>()?.0.get(&(repo.into(), n)).cloned()
}

pub(crate) fn visibility(shown: &[(String, u32)], cx: &mut App) {
    let chats: Vec<_> = registered(cx)
        .map(|(repo, n, s)| {
            let visible = shown.iter().any(|(path, i)| path == repo && *i == n);
            (s.clone(), visible)
        })
        .collect();
    for (chat, visible) in chats {
        chat.update(cx, |chat, cx| chat.set_visible(visible, cx));
    }
    cx.defer(|cx| {
        let seen: Vec<_> = registered(cx)
            .map(|(.., chat)| chat)
            .filter(|chat| chat.read(cx).unseen && chat.read(cx).visible())
            .cloned()
            .collect();
        if !seen.is_empty() && crate::shell::main_active(cx) {
            for chat in seen {
                chat.update(cx, |chat, cx| {
                    chat.unseen = false;
                    cx.notify();
                });
            }
            crate::shell::popups::waiting_hud::refresh(cx);
        }
    });
}

#[cfg(target_os = "macos")]
pub(crate) fn unseen_count(cx: &App) -> usize {
    registered(cx)
        .filter(|(.., chat)| chat.read(cx).unseen)
        .count()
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
    let chats = AppSpec {
        name: "chats",
        id: "tab.chats",
        title: "Chats",
        action: None,
        view: |w, cx| cx.new(|cx| list::ChatList::new(w, cx)).into(),
        shown: None,
    };
    dock::register_app(cx, chats);
    dock::register_doc(cx, "chat", ChatDocs);
    cx.on_system_notification_response(|r, cx| {
        let chat = r.tag.strip_prefix("chat:").and_then(|t| t.split_once(':'));
        if let Some((n, repo)) = chat
            && let Ok(n) = n.parse()
            && find(repo, n, cx).is_some()
        {
            foreground(repo.to_string(), n, cx);
            cx.activate(true);
        }
    });
    vec![
        actions::register(
            cx,
            "agent.chat",
            "New chat",
            actions::Group::View,
            |_, cx| {
                if Workspace::get(cx).session_id() != MAIN {
                    new_session_chat(cx);
                } else if let Some(repo) = Workspace::get(cx).current().map(String::from) {
                    new_chat(repo, cx);
                } else {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say("Select a repository to chat about", false, cx)
                    });
                }
            },
        ),
        actions::register(cx, "panel.chats", "Chats", actions::Group::View, |w, cx| {
            if crate::sessions::provision::dismiss_new(cx) {
                dock::toggle_tool("chats", w, cx);
            }
        }),
    ]
}

/// Shows `repo`'s first open chat, or a new one.
pub fn show(repo: String, cx: &mut App) {
    let w = Workspace::get(cx);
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

fn owned_here(chat: &Chat, cx: &App) -> bool {
    let w = Workspace::get(cx);
    chat.owner
        .as_ref()
        .is_none_or(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
}

pub(crate) fn foreground(repo: String, n: u32, cx: &mut App) {
    let owner = match find(&repo, n, cx) {
        Some(chat) => chat.read(cx).owner.clone(),
        None => match sessions::chat_owner(kernel::core(cx), &repo) {
            Some((ws, id)) => Some((ws.into(), id.into())),
            None => {
                let Some(tab) = tabs(cx).into_iter().find(|t| t.repo == repo && t.n == n) else {
                    return;
                };
                tab.owner
            }
        },
    };
    show_owned(owner, Doc::Chat { repo, n }, cx);
}

pub(crate) fn show_owned(owner: Option<(String, String)>, doc: Doc, cx: &mut App) {
    if !crate::sessions::provision::dismiss_new(cx) {
        return;
    }
    Workspace::global(cx).update(cx, |w, cx| {
        if let Some((workspace, session)) = owner {
            w.show_in_session(workspace, session, doc, cx);
        } else {
            w.show(doc, cx);
        }
    });
}

pub(crate) fn foreground_worker(worker: Entity<kernel::session::Session>, cx: &mut App) {
    let run = worker.read(cx);
    let repo = run.spec.repo.clone();
    let owner = run.who.workset.clone();
    let n = fresh(&repo, cx);
    session(&repo, n, cx).update(cx, |chat, cx| chat.attach_worker(worker, cx));
    show_owned(owner, Doc::Chat { repo, n }, cx);
}

fn can_open_here(repo: &str, cx: &mut App) -> bool {
    let w = Workspace::get(cx);
    if let Some((ws, id)) = sessions::chat_owner(kernel::core(cx), repo) {
        return w.id() == Some(ws) && w.session_id() == id;
    }
    if w.session_id() == MAIN || w.session_repos().iter().any(|r| r.path == repo) {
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
    let providers = kernel::plugins::loaded(cx, w.id())?;
    if !providers.iter().any(|p| {
        !p.shadowed && p.state == detached_core::plugins::State::On && p.manifest.worktree.is_some()
    }) {
        return None;
    }
    let target = w.session_repos().iter().find(|r| r.path == path)?;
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
    if cx.has_global::<CreatingMission>()
        || Workspace::get(cx).switching()
        || !can_start(cx)
        || !crate::sessions::provision::dismiss_new(cx)
    {
        return;
    }
    let ws = Workspace::get(cx).id().map(str::to_owned);
    let core = kernel::core(cx).clone();
    cx.set_global(CreatingMission);
    let created = blocking::run(cx, move || sessions::new_mission(&core, ws.as_deref()));
    cx.spawn(async move |cx| {
        let created = created.await;
        cx.update(|cx| {
            cx.remove_global::<CreatingMission>();
            let (ws, set) = match created {
                Ok(created) => created,
                Err(error) => {
                    Activity::global(cx).update(cx, |a, cx| a.say(error.to_string(), true, cx));
                    return;
                }
            };
            let id = set.id.clone();
            let Some(root) = sessions::chat_root(kernel::core(cx), &ws, &id) else {
                return;
            };
            let doc = Doc::Chat {
                repo: session_chat_path(&root),
                n: 0,
            };
            Workspace::global(cx).update(cx, |w, cx| {
                w.switch(ws.clone(), cx);
                w.session_saved(&ws, set, false, cx);
                w.show_in_session(ws, id, doc, cx);
            });
        });
    })
    .detach();
}

pub(crate) fn new_session_chat(cx: &mut App) {
    if let Some((repo, n, _)) = fresh_session_chat(cx) {
        foreground(repo, n, cx);
    }
}

pub(crate) fn fresh_session_chat(cx: &mut App) -> Option<(String, u32, Entity<Chat>)> {
    if !can_start(cx) {
        return None;
    }
    let root = session_chat_root(cx)?;
    if let Some(blank) = session_tabs(cx).into_iter().find_map(|tab| {
        let chat = tab.chat?;
        let state = chat.read(cx);
        let available = Path::new(&tab.repo).parent() == Some(root.as_path())
            && state.untouched(cx)
            && !state.has_draft;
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

pub(crate) fn choose_chat(window: &mut Window, cx: &mut App) {
    if Workspace::get(cx).session_id() != MAIN {
        new_session_chat(cx);
    } else {
        crate::search::choose_checkout(
            "Choose checkout for new chat",
            |repo, _, cx| new_chat(repo, cx),
            window,
            cx,
        );
    }
}

/// Shows a new chat on `repo`, reusing an untouched blank tab when possible.
pub fn new_chat(repo: String, cx: &mut App) {
    if !can_open_here(&repo, cx) || !can_start(cx) {
        return;
    }
    let n = fresh(&repo, cx);
    session(&repo, n, cx).update(cx, |s, cx| s.refresh_defaults(cx));
    Workspace::global(cx).update(cx, |w, cx| w.show(Doc::Chat { repo, n }, cx));
}

/// Sends `prompt` in a chat on `repo` with nothing in it, and shows it.
pub fn ask(repo: String, prompt: String, cx: &mut App) {
    if !can_open_here(&repo, cx) || !can_start(cx) {
        return;
    }
    let n = fresh(&repo, cx);
    session(&repo, n, cx).update(cx, |s, cx| {
        s.refresh_defaults(cx);
        s.send(prompt, cx);
    });
    Workspace::global(cx).update(cx, |w, cx| w.show(Doc::Chat { repo, n }, cx));
}

pub(crate) fn ask_owned(
    repo: String,
    prompt: String,
    owner: Option<(String, String)>,
    cx: &mut App,
) {
    let w = Workspace::get(cx);
    let Some((ws, sid)) = owner.filter(|(ws, sid)| w.id() != Some(ws) || w.session_id() != sid)
    else {
        return ask(repo, prompt, cx);
    };
    if !crate::sessions::provision::dismiss_new(cx) || !can_start(cx) {
        return;
    }
    let checkouts = kernel::waiting::Waiting::get(cx)
        .checkouts(&ws, &sid)
        .cloned()
        .collect();
    let n = tabs(cx)
        .into_iter()
        .filter(|t| t.repo == repo)
        .map(|t| t.n)
        .chain(
            registered(cx)
                .filter(|(path, ..)| **path == repo)
                .map(|(_, n, _)| n),
        )
        .max()
        .map_or(0, |n| n + 1);
    let owner = Some((ws, sid));
    session(&repo, n, cx).update(cx, |s, cx| {
        s.owner = owner.clone();
        s.checkouts = checkouts;
        s.refresh_defaults(cx);
        s.send(prompt, cx);
    });
    show_owned(owner, Doc::Chat { repo, n }, cx);
}

fn can_start(cx: &mut App) -> bool {
    if Settings::ready(cx) && !providers(cx).is_empty() {
        return true;
    }
    let message = if Settings::ready(cx) {
        "Enable a provider in Settings › Agents to start a chat"
    } else {
        "Agent settings are loading"
    };
    Activity::global(cx).update(cx, |a, cx| a.say(message, false, cx));
    false
}

pub(crate) fn provider_config(cx: &App) -> Config {
    Settings::get(cx)
        .block(detached_core::adapters::BLOCK)
        .unwrap_or_default()
}

pub fn providers(cx: &App) -> Vec<&'static Provider> {
    let config = provider_config(cx);
    PROVIDERS.into_iter().filter(|p| config.shows(p)).collect()
}

/// The provider of a past conversation, by its id.
pub fn provider(id: &str) -> &'static Provider {
    PROVIDERS
        .into_iter()
        .find(|p| p.id == id)
        .unwrap_or(&CLAUDE)
}

/// Shows `p`'s past conversation `id`: in the chat that has it, else in a chat on `cwd` with
/// nothing in it.
pub fn resume(cwd: String, p: &'static Provider, id: String, cx: &mut App) {
    let (repo, n) = match open(cx)
        .into_iter()
        .find(|(.., s)| s.read(cx).shows(&id, cx))
    {
        Some((repo, n, _)) => return foreground(repo, n, cx),
        None => {
            if !can_open_here(&cwd, cx) || !provider_config(cx).shows(p) {
                return;
            }
            let n = fresh(&cwd, cx);
            session(&cwd, n, cx).update(cx, |s, cx| s.open_past(p, id, cx));
            (cwd, n)
        }
    };
    Workspace::global(cx).update(cx, |w, cx| w.show(Doc::Chat { repo, n }, cx));
}

fn fresh(repo: &str, cx: &mut App) -> u32 {
    let mine: Vec<_> = registered(cx).filter(|(r, ..)| *r == repo).collect();
    if let Some((_, n, _)) = mine.iter().find(|(.., s)| {
        let s = s.read(cx);
        owned_here(s, cx) && s.untouched(cx) && !s.has_draft
    }) {
        return *n;
    }
    let w = Workspace::get(cx);
    let tabs: Vec<_> = tabs(cx).into_iter().filter(|t| t.repo == repo).collect();
    if let Some(tab) = tabs.iter().find(|t| {
        t.owner
            .as_ref()
            .is_some_and(|(_, session)| *session == w.session_id())
            && mine.iter().all(|(_, n, _)| *n != t.n)
    }) {
        return tab.n;
    }
    mine.iter()
        .map(|(_, n, _)| *n)
        .chain(tabs.iter().map(|t| t.n))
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
    if find(repo, n, cx).is_some_and(|s| s.read(cx).owner.as_ref() == owner)
        && let Some(s) = cx.default_global::<Chats>().0.remove(&(repo.into(), n))
    {
        s.update(cx, |s, cx| s.end(cx));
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

fn registered(cx: &App) -> impl Iterator<Item = (&String, u32, &Entity<Chat>)> {
    cx.try_global::<Chats>()
        .into_iter()
        .flat_map(|c| c.0.iter().map(|((r, n), s)| (r, *n, s)))
}

pub(crate) fn observe_open<V: 'static>(cx: &mut Context<V>) -> Subscription {
    cx.observe_global::<Chats>(|_, cx| cx.notify())
}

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
        let chat = session(&tab.repo, tab.n, cx);
        return Some((tab.repo, tab.n, chat));
    }
    if !can_start(cx) {
        return None;
    }
    let repo = if Workspace::get(cx).session_id() == MAIN {
        dock::bound_repo(cx).or_else(|| {
            Workspace::get(cx)
                .session_repos()
                .first()
                .map(|r| r.path.clone())
        })?
    } else {
        session_chat_path(&session_chat_root(cx)?)
    };
    let n = fresh(&repo, cx);
    let chat = session(&repo, n, cx);
    chat.update(cx, |s, cx| s.refresh_defaults(cx));
    Some((repo, n, chat))
}

fn tabs_in(only_session: Option<&str>, cx: &App) -> Vec<Tab> {
    let w = Workspace::get(cx);
    let Some(workspace) = w.id() else {
        return vec![];
    };
    let mut tabs = Vec::new();
    let sets = w
        .sessions()
        .iter()
        .filter(|s| s.listed() || (only_session == Some(s.id.as_str()) && s.visible()));
    for set in std::iter::once(None).chain(sets.map(Some)) {
        let session = set.map_or(MAIN, |s| s.id.as_str());
        if only_session.is_some_and(|id| id != session) {
            continue;
        }
        for (repo, n) in dock::session_chats(workspace, session, cx) {
            let chat = find(&repo, n, cx).filter(|c| c.read(cx).owned_by(workspace, session));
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
    let live = open(cx)
        .into_iter()
        .filter(|(.., s)| !s.read(cx).is_new(cx));
    live.map(|(repo, n, chat)| named(repo, n, &chat, cx))
        .collect()
}

/// A chat by its place and its tab's title.
fn named(repo: String, n: u32, chat: &Entity<Chat>, cx: &App) -> String {
    let place = chat_place(chat.read(cx), cx);
    format!(
        "{place} · {}",
        ChatDocs.title(&Doc::Chat { repo, n }, None, cx)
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

/// The open chat on conversation `id` as "place · title", else the id.
pub fn name_of(id: &str, cx: &App) -> String {
    let chat = open(cx)
        .into_iter()
        .find(|(.., s)| s.read(cx).conversation(cx) == Some(id));
    chat.map_or(id.into(), |(repo, n, chat)| named(repo, n, &chat, cx))
}

/// How a chat stands: working, waiting for you, done, stopped, or not started.
pub(crate) fn state_icon(state: State, cx: &App) -> AnyElement {
    let t = theme(cx);
    let (icon, color) = match state {
        State::Working => return ui::spinner(t.accent).into_any_element(),
        State::Waiting => (Icon::Question, t.warning),
        State::Done => (Icon::Check, t.success),
        State::Stopped => (Icon::Close, t.error),
        State::Idle => (Icon::Chat, t.muted),
    };
    div()
        .text_color(color)
        .child(icon.size(px(12.)))
        .into_any_element()
}

pub(crate) fn tab_title(repo: &str, n: u32, cx: &App) -> SharedString {
    let chat = find(repo, n, cx);
    if let Some(topic) = chat.as_ref().and_then(|s| s.read(cx).topic(cx)) {
        return first_line(topic).into();
    }
    if sessions::chat_owner(kernel::core(cx), repo)
        .and_then(|(ws, id)| session_workset(ws, id, cx))
        .is_some_and(Workset::tab_only)
    {
        "New mission".into()
    } else {
        "New chat".into()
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
        let session = session(repo, *n, cx);
        cx.new(|cx| view::ChatView::new(session, window, cx)).into()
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
        Some(format!("{name} · {place}").into())
    }

    /// While it works or waits for you.
    fn badge(&self, doc: &Doc, cx: &App) -> Option<AnyElement> {
        let Doc::Chat { repo, n } = doc else {
            unreachable!()
        };
        let state = find(repo, *n, cx)?.read(cx).state(cx);
        matches!(state, State::Working | State::Waiting).then(|| {
            div()
                .id(SharedString::from(format!("{}.state", self.id(doc))))
                .test_support()
                .aria_label(SharedString::from(format!("{state:?}")))
                .child(state_icon(state, cx))
                .into_any_element()
        })
    }

    fn running(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> Option<String> {
        let Doc::Chat { repo, n } = doc else {
            return None;
        };
        let chat = find(repo, *n, cx)?;
        chat.read(cx)
            .busy(cx)
            .then(|| format!("{} is working.", self.title(doc, None, cx)))
    }

    fn closing(&self, doc: &Doc, _: &kernel::calls::ScopeId, cx: &mut App) {
        if let Doc::Chat { repo, n } = doc
            && let Some(chat) = cx.default_global::<Chats>().0.remove(&(repo.clone(), *n))
        {
            chat.update(cx, |chat, cx| chat.end(cx));
        }
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<view::ChatView>() {
            v.update(cx, |v, cx| v.focus(window, cx));
        }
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
        if let (true, Ok(v)) = (old == new, view.clone().downcast::<view::ChatView>()) {
            v.update(cx, |v, cx| v.focus(window, cx));
        }
        old == new
    }
}

fn alert_completion(chat: &Chat, me: &Entity<Chat>, cx: &mut App) {
    let (repo, name) = (&chat.repo, chat.provider.name);
    let chats = cx.try_global::<Chats>().map(|c| &c.0);
    let found = chats.and_then(|c| c.iter().find(|(_, e)| *e == me));
    let Some(((.., n), _)) = found else {
        return;
    };
    let body = format!(
        "{} · {}",
        chat_place(chat, cx),
        chat.topic(cx).unwrap_or("New chat")
    );
    cx.show_system_notification(SystemNotification {
        tag: format!("chat:{n}:{repo}").into(),
        title: format!("{name} is done").into(),
        body: body.into(),
        actions: vec![],
    });
    if let Some(w) = crate::shell::main_window(cx) {
        w.update(cx, |_, w, _| w.request_attention()).ok();
    }
}
