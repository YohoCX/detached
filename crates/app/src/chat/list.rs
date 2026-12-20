//! The Chats app: the conversations of the workspace's places, a group per place with its open
//! chats first, each a row the keys walk, open, archive and delete.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use detached_core::adapters::{DeletePolicy, Provider};
use detached_core::backend::{Kind, Past, Spec};
use detached_core::sessions::MAIN;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, FocusHandle,
    FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ListState, ParentElement,
    Pixels, Point, Render, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Task, WeakEntity, Window, div, list, prelude::FluentBuilder, px,
};

use super::{State, label};
use crate::util::{age, clip, in_folder, now};
use kernel::activity::Activity;
use kernel::calls::{ChatAction, ChatQuery, HistoryEdit, ScopeId};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::session::Item;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::tree::chevron;
use ui::{self, DrawnMenu, Icon, Menu, space, text, theme};

/// Past conversations shown per place before its Show more.
const PER_PLACE: usize = 5;
/// The groups with the newest past conversations, open until toggled.
const RECENT: usize = 3;

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Active,
    Inactive,
}

/// What a row stands for, which stays when the list is rebuilt.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Open(String, u32, Option<(String, String)>),
    Past(String),
    /// A place's group, among the archived ones or not.
    Group(String, bool),
    /// The group's past conversations beyond `PER_PLACE`.
    More(String, bool),
    Archived,
}

enum Line {
    Group {
        path: String,
        name: String,
        archived: bool,
        open: bool,
        count: usize,
    },
    Open {
        repo: String,
        n: u32,
        owner: Option<(String, String)>,
        state: State,
        place: String,
        title: String,
        /// When its conversation was last written, from the history.
        at: Option<u64>,
    },
    /// A past conversation and its place's label.
    Past(Past, String),
    More {
        path: String,
        archived: bool,
        left: usize,
    },
    Archived(usize),
}

impl Line {
    fn key(&self) -> Key {
        match self {
            Line::Group { path, archived, .. } => Key::Group(path.clone(), *archived),
            Line::Open { repo, n, owner, .. } => Key::Open(repo.clone(), *n, owner.clone()),
            Line::Past(p, _) => Key::Past(p.id.clone()),
            Line::More { path, archived, .. } => Key::More(path.clone(), *archived),
            Line::Archived(_) => Key::Archived,
        }
    }

    /// How far in the row sits, for Left to go up.
    fn depth(&self) -> usize {
        match self {
            Line::Archived(_) => 0,
            Line::Group { archived, .. } => *archived as usize,
            Line::Open { .. } => 1,
            Line::Past(p, _) => 1 + p.archived() as usize,
            Line::More { archived, .. } => 1 + *archived as usize,
        }
    }

    /// Whether a row that opens is open.
    fn open(&self, show_archived: bool) -> Option<bool> {
        match self {
            Line::Group { open, .. } => Some(*open),
            Line::Archived(_) => Some(show_archived),
            _ => None,
        }
    }
}

/// A place's open chats and its past conversations.
#[derive(Default)]
struct Group {
    open: Vec<Line>,
    past: Vec<Past>,
    newest: u64,
}

/// The ui_state prefixes of a group's open state: its own, then the old tree's.
fn prefixes(archived: bool) -> (&'static str, &'static str) {
    match archived {
        true => ("chats.group.archived", "chats.archived"),
        false => ("chats.group", "chats.tree"),
    }
}

/// A group's open state as toggled, else as the old tree left it: a folder's own chats were its
/// `#here` node, and a folder's node that held repos says nothing of its own chats.
fn stored(path: &str, archived: bool, cx: &App) -> Option<bool> {
    let (new, old) = prefixes(archived);
    let scope = Workspace::get(cx).scope().id();
    if !scope.is_local() {
        return ui_state::get(&scope.ui_key(new, &[path]), cx);
    }
    let dir = path.trim_end_matches(['/', '\\']);
    let repos = Workspace::get(cx).repos();
    let held = folders(cx).iter().any(|f| f == path)
        && repos
            .iter()
            .any(|r| r.path != path && in_folder(&r.path, dir));
    let mut keys = vec![format!("{new}.{path}"), format!("{old}.{path}#here")];
    if !held {
        keys.push(format!("{old}.{path}"));
    }
    keys.iter().find_map(|k| ui_state::get(k, cx))
}

/// Each place's label, with its parent folder's name before one another place shares.
fn names(paths: &[(&str, String)]) -> Vec<String> {
    let parts = |p: &str| -> Vec<String> {
        let all = p.split(['/', '\\']).filter(|s| !s.is_empty());
        all.map(String::from).collect()
    };
    let named = paths.iter().map(|(p, b)| {
        let (p, k) = (parts(p), parts(b).len());
        let shared = paths.iter().filter(|(_, name)| name == b).count() > 1;
        match p.len().checked_sub(k + 1) {
            Some(i) if shared => format!("{}/{b}", p[i]),
            _ => b.clone(),
        }
    });
    named.collect()
}

/// The current workspace's folders.
fn folders(cx: &App) -> Vec<String> {
    let scope = Workspace::get(cx).scope().id();
    Settings::in_scope(cx, scope)
        .into_iter()
        .flat_map(|s| &s.workspaces)
        .filter(|w| w.id == scope.workspace)
        .flat_map(|w| w.folders.clone())
        .collect()
}

/// Where a new chat can go: every repo in the session (current first), plus parent folders in MAIN.
fn places(cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    let session: Vec<_> = w.session_repos().iter().filter(|r| !r.read_only).collect();
    if session.is_empty() {
        return vec![];
    }
    let current = w.session_current();
    let mut out: Vec<String> = current
        .filter(|c| session.iter().any(|r| r.path == *c))
        .map(str::to_owned)
        .into_iter()
        .chain(
            session
                .iter()
                .filter(|r| Some(r.path.as_str()) != current)
                .map(|r| r.path.clone()),
        )
        .collect();
    if w.session_id() != MAIN {
        return out;
    }
    let repos: Vec<&str> = w.repos().iter().map(|r| r.path.as_str()).collect();
    // The tree folds a folder that holds one subfolder and no repo into that subfolder's row.
    let shown = |dir: &str| {
        let sep = ['/', '\\'];
        let rels: Vec<&str> = (repos.iter())
            .filter_map(|r| r.strip_prefix(dir)?.strip_prefix(sep))
            .collect();
        let firsts: HashSet<&str> = rels.iter().filter_map(|r| r.split(sep).next()).collect();
        firsts.len() > 1 || rels.iter().any(|r| !r.contains(sep))
    };
    let tops = folders(cx);
    let repo_paths = out.clone();
    for repo in &repo_paths {
        for top in &tops {
            let top = top.trim_end_matches(['/', '\\']);
            if top == repo || !in_folder(repo, top) {
                continue;
            }
            let mut dir = Path::new(repo).parent().and_then(Path::to_str);
            while let Some(d) = dir.filter(|d| d.len() >= top.len()) {
                if (d == top || shown(d)) && !out.iter().any(|o| o == d) {
                    out.push(d.to_string());
                }
                dir = Path::new(d).parent().and_then(Path::to_str);
            }
        }
    }
    out
}

/// The `+`'s menu: a new chat in any session repo or (in MAIN) a folder above it, plus Refresh.
fn new_chat_menu(this: WeakEntity<ChatList>, cx: &App) -> DrawnMenu {
    let w = Workspace::get(cx);
    let places = places(cx);
    let mut menu = DrawnMenu::default().section("New chat in");
    let refresh = move |menu: DrawnMenu| {
        menu.separator().item("Refresh", move |_, cx| {
            this.update(cx, |l, cx| l.refresh(cx)).ok();
        })
    };
    if w.session_id() != MAIN {
        menu = menu.item("This session", |_, cx| super::new_session_chat(cx));
        if places.is_empty() {
            return refresh(menu);
        }
    }
    if places.is_empty() {
        return refresh(menu.item_if(false, "No repository selected", |_, _| {}));
    }
    let session = w.session_repos();
    let repos = w.repos();
    let menu = places.into_iter().fold(menu, |menu, path| {
        let is_repo = session.iter().any(|r| r.path == path);
        let hint = if is_repo {
            Repo::get(cx, &path)
                .and_then(Repo::status)
                .and_then(|s| s.branch.clone())
                .unwrap_or_default()
        } else {
            match repos.iter().filter(|r| in_folder(&r.path, &path)).count() {
                1 => "1 repository".into(),
                n => format!("{n} repositories"),
            }
        };
        let name = label(&path, cx);
        let menu = menu.item(name, move |_, cx| super::new_chat(path.clone(), cx));
        if hint.is_empty() {
            menu
        } else {
            menu.hint_text(hint)
        }
    });
    let menu = if session
        .iter()
        .any(|r| !r.read_only && super::worktree_repo(&r.path, cx).is_some())
    {
        menu.item("In a new worktree…", |w, cx| {
            crate::search::choose_writable_checkout(
                "Choose repository for worktree chat",
                super::new_worktree_chat,
                w,
                cx,
            );
        })
    } else {
        menu
    };
    refresh(menu)
}

fn tick(n: &mut usize) -> usize {
    *n += 1;
    *n - 1
}

/// A folder and a provider's id.
type Place = (String, &'static str);

pub struct ChatList {
    /// Each place's past conversations by provider: the workspace's repos and folders.
    past: Vec<(Place, Interest<Vec<Past>>)>,
    scope: Option<ScopeId>,
    filter: Filter,
    query: Entity<InputState>,
    show_archived: bool,
    /// The groups shown beyond `PER_PLACE`.
    more: HashSet<Key>,
    selected: Option<Key>,
    /// The row whose delete waits for a confirm.
    deleting: Option<Key>,
    focus: FocusHandle,
    list: ListState,
    list_keys: Vec<(Key, bool, u8)>,
    _work: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChatList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search chats")
                .clean_on_escape()
        });
        let mut list = ChatList {
            past: vec![],
            scope: None,
            filter: Filter::All,
            show_archived: false,
            more: HashSet::new(),
            selected: None,
            deleting: None,
            focus: cx.focus_handle().tab_stop(true),
            list: ui::util::top_list(),
            list_keys: Vec::new(),
            _work: vec![],
            _subscriptions: vec![
                cx.observe(&Workspace::global(cx), |l, _, cx| l.watch(cx)),
                cx.observe(&Settings::global(cx), |l, _, cx| l.watch(cx)),
                super::observe_open(cx),
                cx.subscribe(&query, |l, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        l.list.reset(0);
                        l.list_keys.clear();
                    }
                    cx.notify();
                }),
            ],
            query,
        };
        list.watch(cx);
        list
    }

    /// Holds the past conversations of the checkouts in scope.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let changed = self.scope.as_ref() != Some(scope.id());
        if changed {
            self.scope = Some(scope.id().clone());
            self.past.clear();
            self.selected = None;
            self.deleting = None;
            self.list.reset(0);
            self.list_keys.clear();
        }
        if !scope.id().is_local() {
            let session = w.session_id().to_owned();
            let mut places: Vec<_> = w.session_repos().iter().map(|r| r.path.clone()).collect();
            let room = (session != MAIN).then(|| format!("workset:{session}"));
            if let Some(room) = &room {
                places.push(room.clone());
            } else {
                places.extend(folders(cx));
            }
            places.sort();
            places.dedup();
            let config = kernel::chat::provider_config_in(scope.id(), cx);
            let providers: Vec<_> = detached_core::adapters::PROVIDERS
                .into_iter()
                .filter(|p| config.shows(p))
                .collect();
            self.past
                .retain(|((p, id), _)| places.contains(p) && providers.iter().any(|x| x.id == *id));
            for place in places {
                for p in &providers {
                    let key = (place.clone(), p.id);
                    if self.past.iter().any(|(k, _)| *k == key) {
                        continue;
                    }
                    let provider = p.id.into();
                    let query = if room.as_ref() == Some(&place) {
                        ChatQuery::Workset {
                            provider,
                            workset: session.clone(),
                        }
                    } else {
                        ChatQuery::Past {
                            provider,
                            repo: place.clone(),
                        }
                    };
                    let past = kernel::session::scoped_past(
                        scope.clone(),
                        query,
                        format!("chat.past:{}:{place}", p.id),
                        cx,
                    );
                    self.past.push((key, Interest::view(past, cx)));
                }
            }
            cx.notify();
            return;
        }
        let (workspace, session) = (w.id().map(String::from), w.session_id().to_string());
        let room = workspace
            .as_deref()
            .filter(|_| !w.session_tab_only())
            .and_then(|ws| detached_core::sessions::chat_root(kernel::core(cx), ws, &session))
            .map(|p| p.to_string_lossy().into_owned());
        let mut places: Vec<_> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        places.extend(room.clone());
        if w.session_id() == MAIN {
            for f in folders(cx) {
                if !places.contains(&f) {
                    places.push(f);
                }
            }
        }
        let providers = super::providers(cx);
        self.past
            .retain(|((p, id), _)| places.contains(p) && providers.iter().any(|x| x.id == *id));
        for p in places {
            for &x in &providers {
                let key = (p.clone(), x.id);
                if !self.past.iter().any(|(k, _)| *k == key) {
                    let past = match &workspace {
                        Some(ws) if room.as_ref() == Some(&p) => {
                            kernel::session::past_in_workset(x, ws, &session, cx)
                        }
                        _ => kernel::session::past_of(x, &p, cx),
                    };
                    self.past.push((key, Interest::view(past, cx)));
                }
            }
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        for (_, p) in &self.past {
            p.refresh(cx);
        }
    }

    fn all(&self, cx: &App) -> Vec<Past> {
        let all = self.past.iter().flat_map(|(_, p)| p.read(cx).value.clone());
        all.flatten().collect()
    }

    /// Changes `cwd`'s list at once, before its reload says the same.
    fn edit(&self, cwd: &str, p: &Provider, f: impl FnOnce(&mut Vec<Past>), cx: &mut App) {
        let key = (cwd.to_string(), p.id);
        let room = detached_core::sessions::chat_owner(kernel::core(cx), cwd)
            .and_then(|(ws, id)| detached_core::sessions::chat_root(kernel::core(cx), ws, id));
        if let Some((_, p)) = self
            .past
            .iter()
            .find(|(k, _)| *k == key || k.1 == p.id && room.as_deref() == Some(Path::new(&k.0)))
        {
            p.resource().update(cx, |r, cx| r.edit(f, cx));
        }
    }

    /// Reloads `cwd`'s list once `done` is, and says why it failed.
    fn then(
        &mut self,
        cwd: String,
        done: Task<detached_core::error::Result<()>>,
        cx: &mut Context<Self>,
    ) {
        self._work.retain(|t| !t.is_ready());
        self._work.push(cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |l, cx| {
                if let Err(e) = done {
                    Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
                }
                for (_, p) in l.past.iter().filter(|((c, _), _)| *c == cwd) {
                    p.refresh(cx);
                }
            })
            .ok();
        }));
    }

    fn keys(&self, cx: &App) -> Vec<Key> {
        self.lines(cx).iter().map(Line::key).collect()
    }

    /// The row after `key`'s, or the one before at the end, to take the selection when it goes.
    fn next(&self, key: &Key, cx: &App) -> Option<Key> {
        let keys = self.keys(cx);
        let i = keys.iter().position(|k| k == key)?;
        keys.get(i + 1)
            .or(i.checked_sub(1).and_then(|i| keys.get(i)))
            .cloned()
    }

    /// The conversation a row stands for, its folder and its provider.
    fn conversation(&self, key: &Key, cx: &App) -> Option<(String, String, &'static Provider)> {
        match key {
            Key::Open(repo, n, owner) => {
                let chat = match owner {
                    Some((ws, workset)) => kernel::chat::find(
                        &ScopeId {
                            workspace: ws.clone(),
                            ..Workspace::get(cx).scope().id().clone()
                        },
                        workset,
                        repo,
                        *n,
                        cx,
                    ),
                    None => super::find(repo, *n, cx),
                }?;
                let s = chat.read(cx);
                let id = s.conversation(cx)?.to_string();
                Some((repo.clone(), id, s.provider))
            }
            Key::Past(id) => {
                let all = self.all(cx);
                let p = all.iter().find(|p| p.owned && p.id == *id)?;
                let cwd = p.cwd.clone().unwrap_or_default();
                Some((cwd, id.clone(), super::provider(&p.provider)))
            }
            _ => None,
        }
    }

    /// Ends an open chat; its conversation stays with the past ones.
    fn end(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        if let Key::Open(repo, n, owner) = key {
            if self.selected.as_ref() == Some(key) {
                self.selected = self.next(key, cx);
            }
            if !Workspace::get(cx).scope().id().is_local() {
                if let Some(chat) = super::find(repo, *n, cx).or_else(|| {
                    let (_, session) = owner.as_ref()?;
                    kernel::chat::find(Workspace::get(cx).scope().id(), session, repo, *n, cx)
                }) {
                    super::command(&chat, ChatAction::End, cx);
                }
            } else {
                super::open::end(repo, *n, owner.as_ref(), window, cx);
                self.refresh(cx);
            }
        }
    }

    fn busy(id: &str, provider: &Provider, cx: &App) -> bool {
        super::tabs::registered(cx).any(|(.., chat)| {
            let chat = chat.read(cx);
            chat.provider.id == provider.id && chat.shows(id, cx) && chat.busy(cx)
        })
    }

    fn archive(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some((cwd, id, provider)) = self.conversation(key, cx) else {
            return;
        };
        if Self::busy(&id, provider, cx) {
            return;
        }
        let next = self.next(key, cx);
        let was = self.all(cx).iter().any(|p| p.id == id && p.archived());
        let archived = matches!(key, Key::Open(..)) || !was;
        if self.edit_host_history(&cwd, &id, provider, Some(archived), cx) {
            return;
        }
        self.edit(
            &cwd,
            provider,
            |all| {
                for p in all.iter_mut().filter(|p| p.id == id) {
                    p.tag = archived.then(|| "archived".to_string());
                }
            },
            cx,
        );
        if archived && !self.show_archived && self.selected.as_ref() == Some(key) {
            self.selected = next;
        }
        match key {
            Key::Open(repo, n, owner) => super::open::end(repo, *n, owner.as_ref(), window, cx),
            _ => super::forget(&id, cx),
        }
        let done = kernel::session::archive(id, archived, cx);
        self.then(cwd, done, cx);
    }

    fn delete(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.deleting = None;
        let Some((cwd, id, provider)) = self.conversation(key, cx) else {
            return;
        };
        self.selected = self.next(key, cx);
        if self.edit_host_history(&cwd, &id, provider, None, cx) {
            return;
        }
        self.edit(&cwd, provider, |all| all.retain(|p| p.id != id), cx);
        match key {
            Key::Open(repo, n, owner) => super::open::end(repo, *n, owner.as_ref(), window, cx),
            _ => super::forget(&id, cx),
        }
        let spec = Spec::new(provider, &cwd, Kind::Chat);
        let done = kernel::session::delete(spec, id, cx);
        self.then(cwd, done, cx);
    }

    fn edit_host_history(
        &mut self,
        repo: &str,
        id: &str,
        provider: &Provider,
        archived: Option<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let scope = Workspace::get(cx).scope().clone();
        if scope.id().is_local() {
            return false;
        }
        let done = scope.edit_chat_history(
            cx,
            HistoryEdit {
                provider: provider.id.into(),
                repo: repo.into(),
                id: id.into(),
                archived,
            },
        );
        self.then(repo.into(), done, cx);
        true
    }

    fn open_tabs(cx: &App) -> Vec<super::Tab> {
        let mut tabs = super::with_untabbed(super::tabs(cx), |_| true, cx);
        tabs.sort_by_key(|tab| tab.n);
        tabs
    }

    fn open_ids(open: &[super::Tab], cx: &App) -> Vec<(&'static str, String)> {
        open.iter()
            .filter_map(|tab| {
                let s = tab.chat.as_ref()?.read(cx);
                Some((s.provider.id, s.conversation(cx)?.to_string()))
            })
            .collect()
    }

    fn has_both_buckets(&self, open: &[super::Tab], cx: &App) -> bool {
        if open.is_empty() {
            return false;
        }
        let ids = Self::open_ids(open, cx);
        self.past.iter().any(|((_, provider), past)| {
            past.read(cx)
                .value
                .iter()
                .flatten()
                .any(|p| p.owned && !ids.iter().any(|(x, id)| x == provider && *id == p.id))
        })
    }

    /// The conversations `archived` or not that the filter and the search keep, by place: its
    /// open chats, then the past ones no open chat goes on with, newest first. Places with an
    /// open chat lead, then the newest.
    fn groups(
        &self,
        archived: bool,
        open: &[super::Tab],
        filter: Filter,
        cx: &App,
    ) -> Vec<(String, Group)> {
        let q = self.query(cx);
        let ids = Self::open_ids(open, cx);
        let mut seen: HashMap<String, Past> = HashMap::new();
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        for ((place, provider), past) in &self.past {
            for p in past.read(cx).value.iter().flatten().filter(|p| p.owned) {
                let place = p.cwd.as_ref().unwrap_or(place);
                let name = label(place, cx);
                if ids.iter().any(|(x, id)| x == provider && *id == p.id) {
                    seen.insert(p.id.clone(), p.clone());
                } else if p.archived() == archived
                    && filter != Filter::Active
                    && (has(&q, &p.title) || has(&q, &name))
                {
                    let g = groups.entry(place.clone()).or_default();
                    g.newest = g.newest.max(p.modified);
                    g.past.push(p.clone());
                }
            }
        }
        if !archived && filter != Filter::Inactive {
            for tab in open {
                let chat = tab.chat.as_ref().map(|s| s.read(cx));
                let past = chat.and_then(|s| seen.get(s.conversation(cx)?));
                let topic = chat
                    .and_then(|s| s.topic(cx))
                    .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()));
                let title = past
                    .map(|p| p.title.trim())
                    .filter(|t| !t.is_empty())
                    .or(topic)
                    .unwrap_or("New chat");
                let said = |i: &Item| matches!(i, Item::User(t) if has(&q, t));
                if has(&q, title)
                    || has(&q, &tab.place)
                    || chat.is_some_and(|s| {
                        s.queued(cx).iter().any(|t| has(&q, t)) || s.feed(cx).any(|(_, i)| said(i))
                    })
                {
                    let at = past.map(|p| p.modified);
                    let g = groups.entry(tab.repo.clone()).or_default();
                    g.newest = g.newest.max(at.unwrap_or(0));
                    g.open.push(Line::Open {
                        repo: tab.repo.clone(),
                        n: tab.n,
                        owner: tab.owner.clone(),
                        state: chat.map_or(State::Idle, |s| s.state(cx)),
                        place: tab.place.clone(),
                        title: clip(title, 256),
                        at,
                    });
                }
            }
        }
        let mut out: Vec<_> = groups.into_iter().collect();
        for (_, g) in &mut out {
            g.past.sort_by(|a, b| {
                let tie = || (&a.provider, &a.id).cmp(&(&b.provider, &b.id));
                b.modified.cmp(&a.modified).then_with(tie)
            });
        }
        out.sort_by_key(|(_, g)| (g.open.is_empty(), Reverse(g.newest)));
        out
    }

    /// `groups` as rows: each group, then while it is open its chats, up to `PER_PLACE` past
    /// ones unless `more` holds it. A group opens and closes at a click, and stays so; untouched,
    /// it is open when it has an open chat or one of the `RECENT` newest past ones. A search opens
    /// every group it matches in and shows all its rows.
    fn push(&self, out: &mut Vec<Line>, groups: Vec<(String, Group)>, archived: bool, cx: &App) {
        let searching = !self.query(cx).is_empty();
        let mut ranked: Vec<_> = groups.iter().filter(|(_, g)| !g.past.is_empty()).collect();
        ranked.sort_by_key(|(_, g)| Reverse(g.past[0].modified));
        let recent: HashSet<String> = ranked.iter().take(RECENT).map(|(p, _)| p.clone()).collect();
        let paths: Vec<_> = groups
            .iter()
            .map(|(path, group)| {
                let name = match group.open.first() {
                    Some(Line::Open { place, .. }) => place.clone(),
                    _ => label(path, cx),
                };
                (path.as_str(), name)
            })
            .collect();
        let names = names(&paths);
        for ((path, g), name) in groups.into_iter().zip(names) {
            let fresh = !g.open.is_empty() || recent.contains(&path);
            let open = searching || stored(&path, archived, cx).unwrap_or(fresh);
            let all = searching || self.more.contains(&Key::More(path.clone(), archived));
            let left = match all {
                true => 0,
                false => g.past.len().saturating_sub(PER_PLACE),
            };
            let count = g.open.len() + g.past.len();
            let shown = g.past.len() - left;
            out.push(Line::Group {
                path: path.clone(),
                name,
                archived,
                open,
                count,
            });
            if open {
                out.extend(g.open);
                let place = label(&path, cx);
                let past = g.past.into_iter().take(shown);
                out.extend(past.map(|p| Line::Past(p, place.clone())));
                if left > 0 {
                    out.push(Line::More {
                        path,
                        archived,
                        left,
                    });
                }
            }
        }
    }

    fn query(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().to_lowercase()
    }

    /// The rows in order: the groups, then behind Archived the archived ones.
    fn lines(&self, cx: &App) -> Vec<Line> {
        let open = Self::open_tabs(cx);
        let filter = if self.has_both_buckets(&open, cx) {
            self.filter
        } else {
            Filter::All
        };
        self.lines_for(&open, filter, cx)
    }

    fn lines_for(&self, open: &[super::Tab], filter: Filter, cx: &App) -> Vec<Line> {
        let mut out = vec![];
        self.push(&mut out, self.groups(false, open, filter, cx), false, cx);
        let archived = self.groups(true, open, filter, cx);
        let n: usize = archived.iter().map(|(_, g)| g.past.len()).sum();
        if n > 0 {
            out.push(Line::Archived(n));
            if self.show_archived {
                self.push(&mut out, archived, true, cx);
            }
        }
        out
    }

    fn activate(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            Key::Open(repo, n, owner) => super::show_owned(
                owner.clone(),
                Doc::Chat {
                    repo: repo.clone(),
                    n: *n,
                },
                cx,
            ),
            Key::Past(id) => {
                let Some(p) = self.all(cx).into_iter().find(|p| p.owned && p.id == *id) else {
                    return;
                };
                let archived = p.archived();
                let repo = p.cwd.unwrap_or_default();
                if archived {
                    let doc = Doc::PastChat {
                        repo,
                        provider: p.provider,
                        id: p.id,
                        title: p.title,
                    };
                    Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
                } else {
                    super::resume(repo, super::provider(&p.provider), p.id, cx);
                }
            }
            // A search holds open every group it matches in.
            Key::Group(..) if !self.query(cx).is_empty() => {}
            Key::Group(path, archived) => {
                let lines = self.lines(cx);
                let line = lines.iter().find(|l| l.key() == *key);
                if let Some(open) = line.and_then(|l| l.open(false)) {
                    let prefix = prefixes(*archived).0;
                    let scope = Workspace::get(cx).scope().id();
                    let key = if scope.is_local() {
                        format!("{prefix}.{path}")
                    } else {
                        scope.ui_key(prefix, &[path])
                    };
                    ui_state::set(&key, !open, cx);
                }
            }
            // The first row it brings takes its place and the selection.
            Key::More(..) => {
                let at = self.keys(cx).iter().position(|k| k == key);
                self.more.insert(key.clone());
                self.selected = at.and_then(|i| self.keys(cx).get(i).cloned());
            }
            Key::Archived => self.show_archived = !self.show_archived,
        }
        if !matches!(key, Key::Open(..) | Key::Past(_)) {
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        let at = lines.iter().position(|l| Some(l.key()) == self.selected);
        let said = self
            .selected
            .clone()
            .filter(|k| self.conversation(k, cx).is_some());
        let k = &e.keystroke;
        if self.deleting.is_none() && ui::menu::is_trigger(e) {
            if let Some(at) = at {
                let key = lines[at].key();
                if matches!(key, Key::Open(..) | Key::Past(_)) {
                    let b = self
                        .list
                        .bounds_for_item(at)
                        .unwrap_or_else(|| self.list.viewport_bounds());
                    let pos = Point {
                        x: b.left() + space::MD,
                        y: b.bottom(),
                    };
                    self.context_menu(&key, pos, window, cx);
                    cx.stop_propagation();
                }
            }
            return;
        }
        let go = |l: &mut Self, i: usize| {
            l.selected = Some(lines[i].key());
            l.list.scroll_to_reveal_item(i);
        };
        match (k.key.as_str(), self.deleting.clone()) {
            ("enter", Some(key)) => self.delete(&key, window, cx),
            ("escape", Some(_)) => self.deleting = None,
            (_, Some(_)) => {}
            ("down" | "up", None) if !lines.is_empty() => {
                let step = if k.key == "down" { 1 } else { -1 };
                let last = lines.len() as isize - 1;
                go(
                    self,
                    at.map_or(0, |i| (i as isize + step).clamp(0, last)) as usize,
                );
            }
            // As in a tree: right opens, left closes or goes up to the group the row is in.
            ("right" | "left", None) => {
                let Some(at) = at else { return };
                let line = &lines[at];
                let up = lines[..at].iter().rposition(|l| {
                    matches!(l, Line::Group { .. } | Line::Archived(_)) && l.depth() < line.depth()
                });
                match (k.key == "right", line.open(self.show_archived), up) {
                    (true, Some(false), _) | (false, Some(true), _) => {
                        self.activate(&line.key(), window, cx)
                    }
                    (false, _, Some(up)) => go(self, up),
                    _ => return,
                }
            }
            ("enter", None) => match self.selected.clone() {
                Some(key) => self.activate(&key, window, cx),
                None => return,
            },
            ("backspace" | "delete", None) if said.is_some() => self.deleting = said,
            ("e", None) if !k.modifiers.modified() => match said {
                Some(key) => self.archive(&key, window, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// One row of the list; `ix` is its per-kind index for stable element ids.
    fn line(&self, line: &Line, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let focused = self.focus.contains_focused(window, cx);
        let key = line.key();
        let on = self.selected.as_ref() == Some(&key);
        // The row's fill under its hover actions, which cover its age.
        let ground = t.panel_bg.blend(match (on, focused) {
            (true, true) => t.active_bg,
            (true, false) => t.selected_inactive,
            _ => t.hover,
        });
        let row = |id: ElementId, label: String, cx: &mut Context<Self>| {
            let (key, menu) = (key.clone(), key.clone());
            ui::list_row(id, on, focused, cx)
                .test_support()
                .aria_label(SharedString::from(label))
                .group(ui::HOVER)
                .w_full()
                .h(theme::control::height())
                .flex_none()
                .on_hint_click(cx.listener(move |l, _, window, cx| {
                    l.selected = Some(key.clone());
                    l.deleting = None;
                    l.activate(&key, window, cx);
                }))
                .on_aux_click(cx.listener(move |l, e: &ClickEvent, window, cx| {
                    if e.is_secondary() && matches!(menu, Key::Open(..) | Key::Past(_)) {
                        l.context_menu(&menu, e.position(), window, cx);
                    }
                }))
        };
        match line {
            Line::Group {
                name, open, count, ..
            } => {
                let said = match count {
                    1 => "1 chat".to_string(),
                    n => format!("{n} chats"),
                };
                let el = row(("chats.group", ix).into(), name.clone(), cx)
                    .gap(space::SM)
                    .text_size(text::small())
                    .aria_expanded(*open)
                    .aria_description(SharedString::from(said.clone()))
                    .child(div().flex_none().text_color(t.muted).child(chevron(*open)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(name.clone()),
                    )
                    .when(!open, |r| {
                        r.child(div().flex_none().text_color(t.muted).child(said))
                    });
                div()
                    .w_full()
                    .when(ix > 0, |d| d.pt(space::SM))
                    .child(el)
                    .into_any_element()
            }
            Line::Open {
                state,
                place,
                title,
                at,
                ..
            } => {
                if self.deleting.as_ref() == Some(&key) {
                    return self.confirm(ix, key, title, ground, cx);
                }
                let end = Workspace::get(cx).scope().is_connected().then(|| {
                    self.button(("chats.open.end", ix), Icon::Close, "End chat", &key, cx)
                });
                let ink = match state {
                    State::Working => t.accent,
                    State::Waiting => t.warning,
                    State::Done => t.success,
                    State::Failed => t.error,
                    State::Idle | State::Stopped => t.muted,
                };
                let ago = ago(*at);
                let desc = SharedString::from(format!("{state:?} · {place}"));
                let tip: SharedString = match &ago {
                    Some(ago) => format!("{title}\n{desc} · {ago}").into(),
                    None => format!("{title}\n{desc}").into(),
                };
                let mark: AnyElement = if *state != State::Idle {
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(text::label())
                        .text_color(ink)
                        .child(format!("{state:?}"))
                        .into_any_element()
                } else {
                    age_mark(ago.as_deref(), cx)
                };
                row(("chats.open", ix).into(), title.clone(), cx)
                    .gap(space::SM)
                    .aria_description(desc)
                    .tooltip(move |window, cx| tip_element(tip.clone(), window, cx))
                    .child(ui::dot(ink))
                    .child(row_title(("chats.open.title", ix), title, cx).flex_1())
                    .child(side(mark, end.into_iter().collect(), ground))
                    .into_any_element()
            }
            Line::Past(p, place) => {
                let title = match p.title.trim() {
                    "" => "Untitled".to_string(),
                    t => clip(t, 256),
                };
                if self.deleting.as_ref() == Some(&key) {
                    return self.confirm(ix, key, &title, ground, cx);
                }
                let archive = match p.archived() {
                    true => "Unarchive  E",
                    false => "Archive  E",
                };
                let buttons = vec![
                    self.button(("chats.archive", ix), Icon::Archive, archive, &key, cx),
                    self.button(("chats.delete", ix), Icon::Trash, "Delete  ⌫", &key, cx),
                ];
                let at = (p.modified > 0).then_some(p.modified);
                let ago = ago(at);
                let desc = SharedString::from(place.clone());
                let tip: SharedString = match &ago {
                    Some(ago) => format!("{title}\n{place} · {ago}").into(),
                    None => format!("{title}\n{place}").into(),
                };
                row(("chats.past", ix).into(), title.clone(), cx)
                    .gap(space::SM)
                    .aria_description(desc)
                    .tooltip(move |window, cx| tip_element(tip.clone(), window, cx))
                    .child(row_title(("chats.past.title", ix), &title, cx).flex_1())
                    .child(side(age_mark(ago.as_deref(), cx), buttons, ground))
                    .into_any_element()
            }
            Line::More { left, .. } => {
                let said = format!("Show {left} more");
                row(("chats.more", ix).into(), said.clone(), cx)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(said)
                    .into_any_element()
            }
            Line::Archived(count) => {
                let said = format!("Archived ({count})");
                let el = row("chats.archived".into(), said.clone(), cx)
                    .gap(space::SM)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .aria_expanded(self.show_archived)
                    .child(chevron(self.show_archived))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("ARCHIVED"))
                    .child(count.to_string());
                div().w_full().pt(space::MD).child(el).into_any_element()
            }
        }
    }

    /// A row's button, shown on hover: end, archive or delete, by its icon.
    fn button(
        &self,
        id: (&'static str, usize),
        icon: Icon,
        title: &'static str,
        key: &Key,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = key.clone();
        ui::hover_button(id, icon.size(px(12.)), title, cx)
            .test_support()
            .on_hint_click(cx.listener(move |l, _, window, cx| {
                cx.stop_propagation();
                match icon {
                    Icon::Close => l.end(&key, window, cx),
                    Icon::Archive => l.archive(&key, window, cx),
                    _ => l.deleting = Some(key.clone()),
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// Every action of the row, whatever its buttons show.
    fn context_menu(
        &self,
        key: &Key,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !Workspace::get(cx).scope().is_connected() {
            return;
        }
        let this = cx.weak_entity();
        let act = |f: fn(&mut Self, &Key, &mut Window, &mut Context<Self>)| {
            let (this, key) = (this.clone(), key.clone());
            move |window: &mut Window, cx: &mut App| {
                this.update(cx, |l, cx| f(l, &key, window, cx)).ok();
            }
        };
        let conversation = self.conversation(key, cx);
        let said = conversation.is_some();
        let can_archive = conversation.is_some_and(|(_, id, p)| !Self::busy(&id, p, cx));
        let archived = matches!(key, Key::Past(id) if self.all(cx).iter().any(|p| p.id == *id && p.archived()));
        let mut menu = Menu::default();
        if matches!(key, Key::Open(..)) {
            menu = menu.item("End Chat", act(Self::end));
        }
        let archive = if archived { "Unarchive" } else { "Archive" };
        menu.item_if(said, "Rename…", act(Self::rename))
            .item_if(can_archive, archive, act(Self::archive))
            .item_if(
                said,
                "Delete…",
                act(|l, key, _, cx| {
                    l.deleting = Some(key.clone());
                    cx.notify();
                }),
            )
            .show(at, window, cx);
    }

    fn rename(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, id, _)) = self.conversation(key, cx) else {
            return;
        };
        let title = match self.lines(cx).into_iter().find(|l| l.key() == *key) {
            Some(Line::Open { title, .. }) => title,
            Some(Line::Past(p, _)) => p.title,
            _ => String::new(),
        };
        let scope = Workspace::get(cx).scope().clone();
        super::rename(scope, id, &title, window, cx);
    }

    /// A delete waiting for its confirm: the row keeps its title, its actions become Cancel and
    /// Delete.
    fn confirm(
        &self,
        ix: usize,
        key: Key,
        title: &str,
        ground: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let conversation = self.conversation(&key, cx);
        let provider = conversation.as_ref().map(|(.., p)| *p);
        let ask = match provider.filter(|p| p.delete == DeletePolicy::KeepExternal) {
            Some(p) => format!("Delete here? {} keeps its copy", p.name),
            None => "Permanently delete this conversation?".into(),
        };
        let (row, yes, no) = match key {
            Key::Open(..) => (
                "chats.open.confirm",
                "chats.open.delete.confirm",
                "chats.open.delete.cancel",
            ),
            _ => (
                "chats.confirm",
                "chats.delete.confirm",
                "chats.delete.cancel",
            ),
        };
        let t = theme(cx);
        let small =
            |b: gpui_kit::Stateful<Div>| b.test_support().h(theme::scale(px(20.))).px(space::MD);
        let buttons = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(space::XS)
            .child(
                small(ui::button((no, ix), "Cancel", cx)).on_hint_click(cx.listener(
                    |l, _, _, cx| {
                        l.deleting = None;
                        cx.notify();
                    },
                )),
            )
            .child(
                small(ui::danger_button((yes, ix), "Delete", cx))
                    .on_hint_click(cx.listener(move |l, _, window, cx| l.delete(&key, window, cx))),
            );
        div()
            .id((row, ix))
            .test_support()
            .w_full()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap(space::XS)
            .px(space::MD)
            .py(space::SM)
            .rounded(ui::radius::ITEM)
            .bg(ground)
            .child(row_title(("chats.confirm.title", ix), title, cx).w_full())
            .child(
                div()
                    .id(("chats.confirm.ask", ix))
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(ask),
            )
            .child(buttons)
            .into_any_element()
    }
    fn sync_lines(&mut self, open: &[super::Tab], cx: &App) -> Rc<Vec<(usize, Line)>> {
        let lines = self.lines_for(open, self.filter, cx);
        let mut n = [0usize; 4];
        let indexed: Vec<(usize, Line)> = lines
            .into_iter()
            .map(|l| {
                let ix = match &l {
                    Line::Group { .. } => tick(&mut n[0]),
                    Line::Open { .. } => tick(&mut n[1]),
                    Line::Past(..) => tick(&mut n[2]),
                    Line::More { .. } => tick(&mut n[3]),
                    Line::Archived(_) => 0,
                };
                (ix, l)
            })
            .collect();
        let keys: Vec<(Key, bool, u8)> = indexed
            .iter()
            .map(|(kind_ix, l)| {
                let key = l.key();
                let deleting = self.deleting.as_ref() == Some(&key);
                let gap = match l {
                    Line::Group { .. } if *kind_ix > 0 => 1,
                    Line::Archived(_) => 2,
                    _ => 0,
                };
                (key, deleting, gap)
            })
            .collect();
        ui::util::sync_list(&self.list, &mut self.list_keys, keys);
        Rc::new(indexed)
    }
}

fn tip_element(tip: SharedString, window: &mut Window, cx: &mut App) -> gpui_kit::AnyView {
    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
}

fn ago(at: Option<u64>) -> Option<String> {
    at.map(|ms| age((now() - ms as i64 / 1000).max(0)))
}

fn age_mark(ago: Option<&str>, cx: &App) -> AnyElement {
    match ago {
        Some(ago) if !ago.is_empty() => ui::metric(ago.to_string(), theme::chat::age_min(), cx)
            .text_right()
            .text_size(text::label())
            .text_color(theme(cx).muted)
            .into_any_element(),
        _ => div().h(theme::rail::meta_row()).into_any_element(),
    }
}

/// A chat row's trailing status or age, covered by its actions on hover.
fn side(mark: AnyElement, buttons: Vec<AnyElement>, ground: Hsla) -> AnyElement {
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .h(theme::rail::meta_row())
        .child(mark);
    if buttons.is_empty() {
        return mark.into_any_element();
    }
    let buttons = div().flex().gap(space::XXS).children(buttons);
    ui::hover_slot(mark, buttons, ground).into_any_element()
}

fn row_title(
    id: (&'static str, usize),
    title: &str,
    cx: &App,
) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .min_w_0()
        .truncate()
        .text_size(text::body())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.fg)
        .child(title.to_string())
}

fn has(q: &str, text: &str) -> bool {
    q.is_empty() || text.to_lowercase().contains(q)
}

impl Render for ChatList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let open = Self::open_tabs(cx);
        let show_filter = self.has_both_buckets(&open, cx);
        if !show_filter {
            self.filter = Filter::All;
        }
        let indexed = self.sync_lines(&open, cx);
        let empty = if !self.query(cx).is_empty() {
            "No chat matches."
        } else {
            "No chats yet. Open one on a repo or a folder."
        };
        let this = cx.weak_entity();
        let filter = show_filter.then(|| {
            let this = this.clone();
            ui::segmented_fill(
                "chats.filter",
                &[
                    (Filter::All, "All"),
                    (Filter::Active, "Active"),
                    (Filter::Inactive, "Inactive"),
                ],
                self.filter,
                move |f, _, cx| {
                    this.update(cx, |l, cx| {
                        if l.filter != f {
                            l.filter = f;
                            l.list.reset(0);
                            l.list_keys.clear();
                            cx.notify();
                        }
                    })
                    .ok();
                },
                cx,
            )
            .test_support()
        });
        let field = gpui_kit::Styled::h(ui::input(&self.query, cx), theme::control::height())
            .prefix(
                div()
                    .text_color(t.muted)
                    .child(Icon::Search.size(theme::control::SMALL_ICON)),
            );
        let plus =
            ui::titled(ui::icon_button("chats.new", Icon::Plus, cx), "New chat in…").test_support();
        let search = div()
            .flex()
            .items_center()
            .gap(space::XXS)
            .child(
                div()
                    .id("chats.search")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(field),
            )
            .child(new_chat_menu(this.clone(), cx).button("chats.new.menu", plus, window, cx));
        let list_body: AnyElement = if indexed.is_empty() {
            div()
                .p(space::XL)
                .text_color(t.muted)
                .child(empty)
                .into_any_element()
        } else {
            let me = this;
            list(self.list.clone(), move |ix, window, cx| {
                let Some((kind_ix, line)) = indexed.get(ix) else {
                    return div().into_any_element();
                };
                me.upgrade()
                    .map(|me| me.update(cx, |l, cx| l.line(line, *kind_ix, window, cx)))
                    .unwrap_or_else(|| div().into_any_element())
            })
            .size_full()
            .pb(space::MD)
            .into_any_element()
        };
        div()
            .id("chats")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .child(
                ui::band(div(), cx)
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(space::XS)
                    .px(space::MD)
                    .py(space::SM)
                    .child(search)
                    .children(filter),
            )
            .child(
                div()
                    .id("chats.list")
                    .test_support()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(space::SM)
                    .child(list_body),
            )
    }
}
