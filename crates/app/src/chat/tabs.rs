use std::path::PathBuf;

use detached_core::adapters;
use detached_core::sessions::{self, MAIN, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    SystemNotification, Window, div,
};
use kernel::calls::{Machine, OpenChat, ScopeId};
use kernel::chat::{self as model, Chat, Chats, State};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::controls::{State as Mark, mark};

use super::open::{fresh_session_chat, opening, tab_session};
use super::view;
use crate::dock::{self, DocKind};
use crate::util::first_line;
use crate::window;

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
}

/// A chat's place by name in `scope`: the mission's, the repo's, or the folder's with a slash.
pub fn label_in(scope: &ScopeId, path: &str, cx: &App) -> String {
    if let Some(name) = session_place_in(scope, path, cx) {
        return name;
    }
    let w = Workspace::get(cx);
    if scope == w.scope().id()
        && let Some(r) = w.session_repos().iter().find(|r| r.path == path)
    {
        return r.name.clone();
    }
    let origin = w
        .sessions_in(scope)
        .iter()
        .flat_map(|s| &s.members)
        .find(|m| m.path == path)
        .map_or(path, |m| m.repo.as_str());
    w.repos_in(scope)
        .iter()
        .find(|r| r.path == origin)
        .map_or_else(
            || format!("{}/", crate::util::folder_name(path)),
            |r| r.name.clone(),
        )
}

/// A chat's place by name: the repo's, or the folder's with a slash.
pub fn label(path: &str, cx: &App) -> String {
    label_in(Workspace::get(cx).scope().id(), path, cx)
}

pub(super) fn archived(chat: &Entity<Chat>, cx: &App) -> bool {
    let chat = chat.read(cx);
    chat.owner().is_some_and(|(_, id)| {
        let sets = Workspace::get(cx).sessions_in(chat.scope());
        sets.iter().any(|s| s.id == id && s.archived.is_some())
    })
}

pub(super) fn owned_here(chat: &Chat, cx: &App) -> bool {
    let w = Workspace::get(cx);
    chat.owner
        .as_ref()
        .is_none_or(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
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
pub(super) fn registered(cx: &App) -> impl Iterator<Item = (&String, u32, &Entity<Chat>)> {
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

pub(super) fn next_owned_number(scope: &ScopeId, session: &str, repo: &str, cx: &App) -> u32 {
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
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() && session_primary(cx).is_none() {
        let (scope, workset) = (w.scope().clone(), w.session_id().into());
        let open = OpenChat::New {
            workset,
            repo: None,
            prompt: None,
        };
        let opened = opening(scope, open, None, cx);
        let attach = async move |cx: &mut gpui_kit::AsyncWindowContext| {
            if opened.await {
                _ = cx.update(|window, cx| {
                    if session_primary(cx).is_some() {
                        attach_external_doc(doc, window, cx);
                    }
                });
            }
        };
        return crate::spawn_window(window, cx, attach).detach();
    }
    let mut text = String::new();
    if let Some(url) = &doc.url {
        text.push_str(&format!("<!-- Source: {} ({url}) -->\n", doc.provider_name));
    }
    text.push_str(&doc.markdown);
    let part = detached_core::backend::Part::File {
        path: PathBuf::from(ext_doc_filename(&doc.title, &doc.id)),
        text: Some(text),
    };
    let target = match Workspace::get(cx).shown() {
        Some(Doc::Chat { repo, n }) => Some((repo.clone(), *n)),
        _ => ensure_session_chat(cx).map(|(repo, n, _)| (repo, n)),
    };
    let view = target.and_then(|(repo, n)| {
        dock::open_doc_view(Doc::Chat { repo, n }, window, cx)?
            .downcast::<view::ChatView>()
            .ok()
    });
    match view {
        Some(view) => view.update(cx, |v, cx| v.attach_part(part, window, cx)),
        None => kernel::activity::say("Open a mission first", true, cx),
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

pub(super) fn place_in(repo: &str, set: Option<&Workset>, cx: &App) -> String {
    if let Some(name) = session_place(repo, cx) {
        return name;
    }
    let origin = set
        .and_then(|s| s.members.iter().find(|m| m.path == repo))
        .map_or(repo, |m| m.repo.as_str());
    repo_label(repo, origin, cx)
}

fn session_place(repo: &str, cx: &App) -> Option<String> {
    session_place_in(Workspace::get(cx).scope().id(), repo, cx)
}

fn session_owner<'a>(scope: &ScopeId, repo: &'a str, cx: &App) -> Option<(ScopeId, &'a str)> {
    if scope.is_local() {
        let (ws, id) = sessions::chat_owner(kernel::core(cx), repo)?;
        Some((ScopeId::local(ws.to_owned()), id))
    } else {
        Some((scope.clone(), remote_chat_owner(scope, repo)?))
    }
}

fn session_place_in(scope: &ScopeId, repo: &str, cx: &App) -> Option<String> {
    let (owner, id) = session_owner(scope, repo, cx)?;
    let name = Workspace::get(cx)
        .sessions_in(&owner)
        .iter()
        .find(|s| s.id == id)
        .map_or("Mission", |s| s.name.as_str());
    Some(name.to_owned())
}

fn remote_chat_owner<'a>(scope: &ScopeId, path: &'a str) -> Option<&'a str> {
    let parts: Vec<_> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let [.., "workspaces", ws, "sessions", id, "chats", _] = parts.as_slice() else {
        return None;
    };
    (*ws == scope.workspace && *id != MAIN).then_some(*id)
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
    if !chat.is_mirror()
        && let Some(name) = session_place(&chat.repo, cx)
    {
        return name;
    }
    let sets = Workspace::get(cx).sessions_in(chat.scope());
    if chat.is_mirror()
        && let Some((_, id)) = chat.owner()
        && let Some(set) = sets.iter().find(|s| s.id == id)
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
    let scope = Workspace::get(cx).scope().id();
    let worker = kernel::inbox::workers(scope, cx).find(|s| s.read(cx).id.as_deref() == Some(id));
    let task = worker
        .as_ref()
        .and_then(|s| {
            s.read(cx)
                .items
                .iter()
                .find_map(kernel::session::Item::asked)
        })
        .or_else(|| {
            kernel::inbox::Messages::in_scope(scope, cx)?
                .saved
                .dispatches
                .get(id)
                .map(|d| d.brief.as_str())
        });
    if worker.is_some() || task.is_some() {
        let mut lines = task.unwrap_or_default().lines().map(str::trim);
        // A plan step's brief opens with an "Item" heading over the item's text.
        let topic = match lines.find(|l| !l.is_empty()) {
            Some("Item") => lines.find(|l| !l.is_empty()),
            line => line,
        };
        return topic.map_or_else(
            || "Worker".into(),
            |t| format!("Worker · {}", first_line(t)),
        );
    }
    id.chars().take(8).collect()
}

pub(crate) fn tab_title(repo: &str, n: u32, cx: &App) -> SharedString {
    let chat = find(repo, n, cx).map(|s| s.read(cx));
    match chat.and_then(|c| c.title(cx)) {
        Some(title) => first_line(title).into(),
        None => title_with_topic(repo, chat.and_then(|c| c.topic(cx)), cx),
    }
}

pub(crate) fn title_with_topic(repo: &str, topic: Option<&str>, cx: &App) -> SharedString {
    let w = Workspace::get(cx);
    let mission = session_owner(w.scope().id(), repo, cx)
        .and_then(|(owner, id)| w.sessions_in(&owner).iter().find(|s| s.id == id))
        .filter(|set| set.tab_only());
    match (mission, topic) {
        (Some(set), topic) if set.name != sessions::NEW_MISSION || topic.is_none() => {
            set.name.clone().into()
        }
        (_, Some(topic)) => first_line(topic).into(),
        _ => "New chat".into(),
    }
}

pub(super) struct ChatDocs;

impl DocKind for ChatDocs {
    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Chat { repo, n } = doc else {
            unreachable!()
        };
        match tab_session(repo, *n, cx) {
            Some(chat) => cx.new(|cx| view::ChatView::new(chat, window, cx)).into(),
            None => cx.new(|cx| view::Late::new(repo.clone(), *n, cx)).into(),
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
            .map_or(adapters::default_provider().name, |s| {
                s.read(cx).provider.name
            });
        let place = chat
            .as_ref()
            .map_or_else(|| label(repo, cx), |s| chat_place(s.read(cx), cx));
        // The tab clips its topic, and two workers' briefs often start alike.
        let topic = chat
            .as_ref()
            .and_then(|s| s.read(cx).topic(cx).map(crate::util::row_line))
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
        let state = find(repo, *n, cx)?.read(cx).state(cx);
        let sign = match state {
            State::Working => Mark::Running,
            State::Waiting => Mark::Waiting,
            _ => return None,
        };
        Some(
            div()
                .id(SharedString::from(format!("{}.state", self.id(doc))))
                .test_support()
                .flex_none()
                .aria_label(SharedString::from(format!("{state:?}")))
                .child(mark(sign))
                .into_any_element(),
        )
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
    let here = format!("{} is waiting for you", chat.provider.name);
    let (title, body) = notice(chat, here, summary.into(), cx);
    notify_chat("waiting-chat", chat, title, body, cx)
}

/// The title and body of a chat's notice: `here` on this machine; `there`, under the machine's
/// name, on another.
fn notice(chat: &Chat, here: String, there: String, cx: &App) -> (String, String) {
    let topic = first_line(chat.topic(cx).unwrap_or("New chat"));
    if chat.scope().is_local() {
        return (here, format!("{} · {topic}", chat_place(chat, cx)));
    }
    let host = crate::remote::machine_name(&chat.scope().machine, cx);
    (format!("{host} — {topic}"), there)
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

/// Tells that a chat's work ended, and `how`.
pub(crate) fn alert_ended(chat: &Entity<Chat>, how: &str, cx: &mut App) -> String {
    let chat = chat.read(cx);
    let says = format!("{} {how}", chat.provider.name);
    let (title, body) = notice(chat, says.clone(), says, cx);
    let tag = notify_chat("chat", chat, title, body, cx);
    let window = window::elsewhere(chat.scope(), cx).or_else(|| window::main_window(cx));
    if let Some(w) = window {
        w.update(cx, |_, w, _| w.request_attention()).ok();
    }
    tag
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
