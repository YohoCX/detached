use std::path::PathBuf;

use detached_core::adapters;
use detached_core::sessions::{self, MAIN, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    SystemNotification, Window, div,
};
use kernel::calls::{Machine, OpenChat, Scope, ScopeId};
use kernel::chat::{self as model, Chat, Chats, State};
use kernel::doc::Doc;
use kernel::inbox::Messages;
use kernel::workspace::Workspace;
use kit::controls::{State as Mark, mark};

use super::open::{fresh_session_chat, opening_chat, tab_session};
use super::view;
use crate::dock::{self, DocKind, SeenChat};
use crate::util::first_line;
use crate::window;

/// The current session's chat on `repo` numbered `n`.
pub fn find(repo: &str, n: u32, cx: &App) -> Option<Entity<Chat>> {
    let w = Workspace::get(cx);
    model::find(w.scope().id(), w.session_id(), repo, n, cx)
}

pub(crate) fn visibility(shown: &[SeenChat], cx: &mut App) {
    let chats: Vec<_> = model::locals(cx)
        .map(|chat| {
            let s = chat.read(cx);
            let visible = shown.iter().any(|(scope, workset, repo, n)| {
                s.scope() == scope
                    && s.owner().is_none_or(|(_, id)| id == workset)
                    && (repo, n) == (&s.repo, &s.number)
            });
            (chat.clone(), visible)
        })
        .collect();
    for (chat, visible) in &chats {
        if *visible != chat.read(cx).visible() {
            chat.update(cx, |chat, cx| chat.set_visible(*visible, cx));
        }
    }
}

/// A chat's place by name: the mission's, the repo's, or the folder's with a slash.
pub fn label(path: &str, cx: &App) -> String {
    label_in(Workspace::get(cx).scope().id(), path, cx)
}

pub(crate) fn label_in(scope: &ScopeId, path: &str, cx: &App) -> String {
    if let Some(name) = session_place(scope, path, cx) {
        return name;
    }
    repo_label(scope, path, path, cx)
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

fn attach_not_sent(title: &str, cx: &mut App) {
    let name = if title.is_empty() { "Document" } else { title };
    kernel::activity::say(format!("{name} was not attached"), false, cx);
}

fn attach_to_chat(
    (repo, n): (String, u32),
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
    let view = dock::open_doc_view(Doc::Chat { repo, n }, window, cx)
        .and_then(|v| v.downcast::<view::ChatView>().ok());
    match view {
        Some(view) => view.update(cx, |v, cx| v.attach_part(part, window, cx)),
        None => kernel::activity::say("Open a mission first", true, cx),
    }
}

/// Attaches an external plugin document as a prompt context chip to the active or session chat.
pub(crate) fn attach_external_doc(
    scope: Scope,
    mission: String,
    doc: detached_core::ext_docs::ExternalDoc,
    window: &mut Window,
    cx: &mut App,
) {
    let same = {
        let w = Workspace::get(cx);
        w.scope().id() == scope.id() && w.session_id() == mission
    };
    if !same {
        return attach_not_sent(&doc.title, cx);
    }
    if !scope.id().is_local() && session_primary(cx).is_none() {
        let open = OpenChat::New {
            workset: mission.clone(),
            repo: None,
            prompt: None,
        };
        let opened = opening_chat(scope.clone(), open, None, cx);
        let attach = async move |cx: &mut gpui_kit::AsyncWindowContext| {
            let Some(chat) = opened.await else {
                return;
            };
            _ = cx.update(|window, cx| {
                let same = {
                    let w = Workspace::get(cx);
                    w.scope().id() == scope.id() && w.session_id() == mission
                };
                if !same {
                    return attach_not_sent(&doc.title, cx);
                }
                let target = {
                    let c = chat.read(cx);
                    (c.repo.clone(), c.number)
                };
                attach_to_chat(target, doc, window, cx);
            });
        };
        return crate::spawn_window(window, cx, attach).detach();
    }
    let shown = match Workspace::get(cx).shown() {
        Some(Doc::Chat { repo, n }) => Some((repo.clone(), *n)),
        _ => None,
    };
    let target = shown.or_else(|| ensure_session_chat(cx).map(|(repo, n, _)| (repo, n)));
    match target {
        Some(target) => attach_to_chat(target, doc, window, cx),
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
            let place = place_in(w.scope().id(), &repo, set, cx);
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

pub(super) fn place_in(scope: &ScopeId, repo: &str, set: Option<&Workset>, cx: &App) -> String {
    if let Some(name) = session_place(scope, repo, cx) {
        return name;
    }
    let origin = set
        .and_then(|s| s.members.iter().find(|m| m.path == repo))
        .map_or(repo, |m| m.repo.as_str());
    repo_label(scope, repo, origin, cx)
}

fn session_place(scope: &ScopeId, path: &str, cx: &App) -> Option<String> {
    let set = mission_at(scope, path, cx).map(|set| set.name.clone());
    let own = || scope.is_local() && sessions::chat_owner(kernel::core(cx), path).is_some();
    set.or_else(|| own().then(|| "Mission".into()))
}

/// The mission whose own folder `path` is: every machine lays them out alike.
fn mission_at<'a>(scope: &ScopeId, path: &str, cx: &'a App) -> Option<&'a Workset> {
    let parts: Vec<_> = path.rsplit(['/', '\\']).collect();
    let [_, "chats", id, "sessions", workspace, ..] = parts[..] else {
        return None;
    };
    let scope = ScopeId {
        workspace: workspace.into(),
        ..scope.clone()
    };
    let mut sets = Workspace::get(cx).sessions_in(&scope).iter();
    sets.find(|s| s.id == id)
}

fn repo_label(scope: &ScopeId, repo: &str, path: &str, cx: &App) -> String {
    let w = Workspace::get(cx);
    let origin = w
        .sessions_in(scope)
        .iter()
        .flat_map(|s| &s.members)
        .find(|m| m.path == path)
        .map_or(path, |m| m.repo.as_str());
    let here = w.session_repos().iter().filter(|_| w.scope().id() == scope);
    here.chain(w.repos_in(scope))
        .find(|r| r.path == path || r.path == origin)
        .map_or_else(
            || format!("{}/", crate::util::folder_name(repo)),
            |r| r.name.clone(),
        )
}

pub(crate) fn chat_place(chat: &Chat, cx: &App) -> String {
    if !chat.is_mirror()
        && let Some(name) = session_place(chat.scope(), &chat.repo, cx)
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
            || repo_label(chat.scope(), &chat.repo, &chat.repo, cx),
            |r| r.name.clone(),
        )
}

/// The open chats that are not quiet, each as "place · title".
pub fn live(cx: &App) -> Vec<String> {
    live_names(model::locals(cx).filter(|s| is_live(s.read(cx), cx)), cx)
}

pub(super) fn live_in(scope: Option<&ScopeId>, cx: &App) -> Vec<String> {
    match scope {
        None => live(cx),
        Some(scope) => live_names(
            model::all(scope, cx).filter(|s| is_live(s.read(cx), cx)),
            cx,
        ),
    }
}

fn is_live(chat: &Chat, cx: &App) -> bool {
    !chat.is_worker(cx)
        && (chat.preparing().is_some_and(|p| p.error.is_none())
            || chat.current().is_some_and(|s| !s.read(cx).quiet()))
}

fn live_names<'a>(chats: impl Iterator<Item = &'a Entity<Chat>>, cx: &App) -> Vec<String> {
    let mut list: Vec<_> = chats.collect();
    list.sort_by_cached_key(|chat| {
        let c = chat.read(cx);
        (chat_place(c, cx), c.number)
    });
    list.into_iter().map(|chat| named(chat, cx)).collect()
}

/// A chat by its place and its tab's title.
fn named(chat: &Entity<Chat>, cx: &App) -> String {
    let c = chat.read(cx);
    let place = chat_place(c, cx);
    let title = c.topic(cx).map(first_line).map_or_else(
        || title_with_topic_in(c.scope(), &c.repo, None, cx),
        SharedString::from,
    );
    format!("{place} · {title}")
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
    if let Some((.., chat)) = chat {
        return named(&chat, cx);
    }
    let scope = Workspace::get(cx).scope().id();
    let worker = kernel::inbox::workers(scope, cx).find(|s| s.read(cx).id.as_deref() == Some(id));
    match worker {
        Some(s) => {
            if let Some(title) = kernel::session::task_title(cx, s.entity_id()) {
                return format!("Worker · {}", first_line(&title));
            }
            let given = Messages::in_scope(scope, cx).and_then(|m| m.saved.dispatches.get(id));
            let items = &s.read(cx).items;
            let task = (given.map(|d| d.brief.as_str()))
                .or_else(|| items.iter().find_map(kernel::session::Item::asked));
            let mut lines = task.unwrap_or_default().lines().map(str::trim);
            // A task worker's brief opens with a heading over the task's title.
            let topic = match lines.find(|l| !l.is_empty()) {
                Some("Item" | "Your task") => lines.find(|l| !l.is_empty()),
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

pub(crate) fn tab_title(repo: &str, n: u32, cx: &App) -> SharedString {
    let chat = find(repo, n, cx).map(|s| s.read(cx));
    match chat.and_then(|c| c.title(cx)) {
        Some(title) => first_line(title).into(),
        None => title_with_topic(repo, chat.and_then(|c| c.topic(cx)), cx),
    }
}

pub(crate) fn title_with_topic(repo: &str, topic: Option<&str>, cx: &App) -> SharedString {
    title_with_topic_in(Workspace::get(cx).scope().id(), repo, topic, cx)
}

fn title_with_topic_in(scope: &ScopeId, repo: &str, topic: Option<&str>, cx: &App) -> SharedString {
    let mission = mission_at(scope, repo, cx).filter(|set| scope.is_local() && set.tab_only());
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
            && !super::session::has_draft(&chat, cx)
        {
            model::close(&chat, cx);
        }
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<view::ChatView>() {
            v.update(cx, |v, cx| v.focus(window, cx));
        }
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<view::ChatView>() {
            v.update(cx, |v, cx| v.set_visible(visible, cx));
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let view = view.clone().downcast::<view::ChatView>().ok()?;
        Some(view.read(cx).input_focus(cx))
    }

    fn all_repos(&self, view: &AnyView, cx: &App) -> bool {
        view.clone()
            .downcast::<view::ChatView>()
            .is_ok_and(|v| v.read(cx).all_repos(cx))
    }

    /// Shown again, it keeps its view.
    fn replace(&self, view: &AnyView, old: &Doc, new: &Doc, _: &mut Window, cx: &mut App) -> bool {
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
        let stays = view.read(cx).shows(&chat);
        if !stays && view.read(cx).is_gone(cx) {
            view.update(cx, |view, cx| view.hand_on(cx));
        }
        stays
    }
}

/// Tells that a chat waits, for as long as `key` of what waits does.
pub(crate) fn alert_waiting(chat: &Entity<Chat>, summary: &str, key: String, cx: &mut App) {
    let of = chat.read(cx);
    let here = format!("{} is waiting for you", of.provider.name);
    let said = notice(of, here, summary.into(), cx);
    notify_chat("waiting-chat", chat, said, Some(key), cx);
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

fn notify_chat(
    kind: &str,
    chat: &Entity<Chat>,
    (title, body): (String, String),
    waits: Option<String>,
    cx: &mut App,
) {
    let chat = chat.read(cx);
    let host = match &chat.scope().machine {
        Machine::Local => None,
        Machine::Host(id) => Some(id.as_str()),
    };
    let tag = format!("{kind}:{}", serde_json::json!([host, chat.id()]));
    let window = window::elsewhere(chat.scope(), cx).or_else(|| window::main_window(cx));
    let n = SystemNotification {
        tag: tag.into(),
        title: title.into(),
        body: body.into(),
        actions: vec![],
    };
    crate::shell::popups::alerts::show(n, waits, cx);
    if let Some(w) = window {
        w.update(cx, |_, w, _| w.request_attention()).ok();
    }
}

/// Tells that a chat's work ended, and `how`; a failure is of the `key` that waits.
pub(crate) fn alert_ended(chat: &Entity<Chat>, how: &str, key: Option<String>, cx: &mut App) {
    let of = chat.read(cx);
    let says = format!("{} {how}", of.provider.name);
    let said = notice(of, says.clone(), says, cx);
    notify_chat("chat", chat, said, key, cx);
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
