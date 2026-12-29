//! One list over the window for missions, actions, files, branches and merge requests.

mod items;
mod render;
mod row;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{
    App, AppContext, Context, Entity, KeyBinding, Pixels, Point, Subscription, Task,
    UniformListScrollHandle, WeakFocusHandle, Window,
};
use kit::input::{InputEvent, InputState};

gpui_kit::actions!(
    palette,
    [
        HandoverPlaces,
        PaletteMoveDown,
        PaletteMoveUp,
        NextGroup,
        PrevGroup,
        RowMenu,
        AttachExternalDoc
    ]
);

use super::{Mode, Search, at_rev, close, mode, open, open_tabs, scope};
use crate::actions::{self, Action, Registration};
use crate::dock::RecentTab;
use crate::keymap;
use crate::repos::{CheckoutTarget, RepoScope};
use crate::util::fuzzy;
pub(super) use items::{GROUPS, action_group, action_icon};
use items::{mr_number, resolve_sel};
use kernel::calls::ScopeId;
use kernel::doc::Location;
use kernel::nav;
use kernel::own::{Own, owned};
use kernel::waiting::{Entry, Waiting};
use kernel::workspace::{Event, Workspace};
use kit::controls::Spot;

#[derive(Clone)]
enum Item {
    File(Location),
    Branch {
        repo: String,
        label: String,
        target: CheckoutTarget,
    },
    Mr {
        title: String,
        repo: String,
        number: u64,
    },
    /// Disabled reason when unavailable, `None` when runnable.
    Action(Action, Option<&'static str>),
    DockApp {
        title: &'static str,
        name: &'static str,
        icon: kit::basis::Icon,
        action: Option<&'static str>,
    },
    Page {
        id: gpui_kit::SharedString,
        title: gpui_kit::SharedString,
        icon: kit::basis::Icon,
    },
    Settings {
        id: &'static str,
        title: &'static str,
        group: &'static str,
    },
    Session(String, String),
    Archived(String, String),
    Tab(String, gpui_kit::base::dock::PanelId),
    Recent(RecentTab),
    Chat(String, String, std::rc::Rc<crate::chat::SessionChat>),
    Waiting(String, Entry),
    NewSession {
        title: String,
        name: String,
    },
    Checkout {
        name: String,
        folder: String,
        path: String,
    },
    /// The name over the rows after it.
    Group(String),
    ExternalDoc(detached_core::ext_docs::DocHit),
    ExternalDocError(String),
}

impl Item {
    fn selectable(&self) -> bool {
        !matches!(self, Item::Group(_) | Item::ExternalDocError(_))
    }

    /// What the query matches.
    fn text(&self) -> &str {
        match self {
            Item::File(l) => &l.path,
            Item::Checkout { name, .. } => name,
            Item::Branch { label, .. } => label,
            Item::Mr { title, .. } => title,
            Item::Action(a, _) => a.title,
            Item::DockApp { title, .. } | Item::Settings { title, .. } => title,
            Item::Page { title, .. } => title,
            Item::Recent(tab) => &tab.title,
            Item::NewSession { title, .. } => title,
            Item::Session(_, title)
            | Item::Archived(_, title)
            | Item::Tab(title, _)
            | Item::Chat(title, ..)
            | Item::Waiting(title, _)
            | Item::Group(title)
            | Item::ExternalDocError(title) => title,
            Item::ExternalDoc(hit) => &hit.title,
        }
    }
}

#[derive(Clone)]
struct Row {
    item: Item,
    /// Char indices of the matched characters in the item's text.
    indices: Vec<usize>,
}

impl Row {
    fn group(name: impl Into<String>) -> Self {
        Row {
            item: Item::Group(name.into()),
            indices: vec![],
        }
    }
}

/// The `items` the query matches, best first.
fn hits(items: &[Item], query: &str) -> Vec<Row> {
    fuzzy::filter(items, query, Item::text)
        .into_iter()
        .map(|h| Row {
            item: h.item.clone(),
            indices: h.indices,
        })
        .collect()
}

/// Maximum concurrent git branch queries when Search Everywhere loads branches.
const BRANCH_JOBS: usize = 4;
const CHAT_DEBOUNCE: Duration = Duration::from_millis(150);

/// The query, repos, rev and limit quick open was last asked; None when it was not asked.
type Ask = Option<(String, Vec<String>, Option<String>, u32)>;

struct MrSearch {
    number: u64,
    matches: Option<Vec<String>>,
    _load: Task<()>,
}

pub struct Palette {
    scope: ScopeId,
    /// The mode this view last saw open.
    mode: Option<Mode>,
    input: Entity<InputState>,
    sel: usize,
    return_focus: Option<WeakFocusHandle>,
    from_terminal: bool,
    files: Vec<Row>,
    asked: Ask,
    seq: u64,
    file_load: Option<Task<()>>,
    /// Recent files, filtered by the chosen repo in Go to File unless "All repos".
    recent: Vec<Item>,
    recent_load: Option<Task<()>>,
    /// Search Everywhere's branches across all session repos, read once per open by `load`.
    branches: Vec<Item>,
    branch_repos: Vec<String>,
    load: Option<Task<()>>,
    ext_docs: Vec<detached_core::ext_docs::ProviderHits>,
    ext_docs_asked: Option<String>,
    ext_docs_seq: u64,
    ext_docs_load: Option<Task<()>>,
    ext_docs_notified: HashSet<String>,
    session_chats: Vec<Row>,
    chat_seq: u64,
    chat_load: Option<Task<()>>,
    rows: RefCell<Option<Rc<Vec<Row>>>>,
    mr: Option<MrSearch>,
    scroll: UniformListScrollHandle,
    /// Where the lit row stands.
    spot: Spot,
    /// A move to the same place (content scrolled under a resting pointer) does not select.
    mouse: Option<Point<Pixels>>,
    _subscriptions: Vec<Subscription>,
    _actions: Vec<Registration>,
}

impl Palette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe_global_in::<Own<Search>>(window, Self::opened),
            crate::chat::observe_open(cx),
            cx.observe_global::<kernel::chat::Chats>(|this, cx| {
                this.invalidate_rows();
                this.search_chats(cx);
            }),
            cx.observe(&kernel::inbox::Messages::global(cx), |this, _, cx| {
                this.invalidate_rows();
                cx.notify();
            }),
            cx.observe(&Waiting::global(cx), |this, _, cx| {
                this.invalidate_rows();
                cx.notify();
            }),
            cx.observe_in(&Workspace::global(cx), window, |this, _, window, cx| {
                this.sync(window, cx)
            }),
            cx.subscribe_in(
                &Workspace::global(cx),
                window,
                |this, _, _: &Event, window, cx| this.sync(window, cx),
            ),
            cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| {
                if let InputEvent::Change = e {
                    this.sel = 0;
                    this.scroll = UniformListScrollHandle::new();
                    this.invalidate_rows();
                    this.search(cx);
                    this.search_chats(cx);
                    this.search_ext_docs(cx);
                    this.search_mr(cx);
                    this.load_branches(cx);
                    cx.notify();
                }
            }),
        ];
        cx.bind_keys([
            KeyBinding::new("tab", HandoverPlaces, Some("SessionPalette")),
            KeyBinding::new("tab", HandoverPlaces, Some("SessionPalette > Input")),
            KeyBinding::new("ctrl-n", PaletteMoveDown, Some("Palette")),
            KeyBinding::new("ctrl-n", PaletteMoveDown, Some("Palette > Input")),
            KeyBinding::new("ctrl-p", PaletteMoveUp, Some("PaletteCtrlP")),
            KeyBinding::new("ctrl-p", PaletteMoveUp, Some("PaletteCtrlP > Input")),
            KeyBinding::new("tab", NextGroup, Some("PaletteGroups")),
            KeyBinding::new("tab", NextGroup, Some("PaletteGroups > Input")),
            KeyBinding::new("shift-tab", PrevGroup, Some("Palette")),
            KeyBinding::new("shift-tab", PrevGroup, Some("Palette > Input")),
            KeyBinding::new("shift-f10", RowMenu, Some("Palette")),
            KeyBinding::new("shift-f10", RowMenu, Some("Palette > Input")),
            KeyBinding::new("menu", RowMenu, Some("Palette")),
            KeyBinding::new("menu", RowMenu, Some("Palette > Input")),
            KeyBinding::new("alt-enter", AttachExternalDoc, Some("Palette")),
            KeyBinding::new("alt-enter", AttachExternalDoc, Some("Palette > Input")),
        ]);
        let mut reg = |id, mode: Mode| actions::register(cx, id, move |_, cx| open(mode, cx));
        let actions = vec![
            reg("search.everywhere", Mode::Everywhere),
            reg("file.goto", Mode::File),
            reg("action.find", Mode::Action),
            reg("vcs.popup", Mode::Vcs),
            reg("file.recent", Mode::Recent),
            reg("session.switch", Mode::Session),
            actions::register(cx, "tabs.switcher", |_, cx| open_tabs(1, cx)),
            actions::register(cx, "tabs.switcherBack", |_, cx| open_tabs(-1, cx)),
        ];
        Palette {
            scope: Workspace::get(cx).scope().id().clone(),
            mode: None,
            input,
            sel: 0,
            return_focus: None,
            from_terminal: false,
            files: vec![],
            asked: None,
            seq: 0,
            file_load: None,
            recent: vec![],
            recent_load: None,
            branches: vec![],
            branch_repos: vec![],
            load: None,
            ext_docs: vec![],
            ext_docs_asked: None,
            ext_docs_seq: 0,
            ext_docs_load: None,
            ext_docs_notified: HashSet::new(),
            session_chats: vec![],
            chat_seq: 0,
            chat_load: None,
            rows: RefCell::new(None),
            mr: None,
            scroll: UniformListScrollHandle::new(),
            spot: Spot::default(),
            mouse: None,
            _subscriptions: subscriptions,
            _actions: actions,
        }
    }

    pub(super) fn invalidate_rows(&self) {
        self.rows.borrow_mut().take();
    }

    /// A new mode resets the selection, opening clears the query and the scroll; the query field
    /// takes focus.
    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_rows();
        let mode = mode(cx);
        if self.mode.is_none() && mode.is_some() {
            crate::window::sink(window, cx);
            self.return_focus = window.focused(cx).map(|focus| focus.downgrade());
            self.from_terminal = keymap::in_terminal(window, cx);
        } else if mode.is_none() {
            self.from_terminal = false;
            self.ext_docs_notified.clear();
            self.load = None;
            self.chat_seq += 1;
            self.chat_load = None;
            self.session_chats.clear();
            if let Some(trigger) = self.return_focus.take().and_then(|focus| focus.upgrade()) {
                window.focus(&trigger, cx);
            }
        }
        let previous = self.mode;
        if mode != self.mode {
            // The words that found a command are not for what it opens.
            if matches!(self.mode, None | Some(Mode::Action))
                || matches!(
                    mode,
                    Some(Mode::Checkout(_) | Mode::Session | Mode::Tabs | Mode::Vcs)
                )
            {
                self.input.update(cx, |s, cx| s.set_value("", window, cx));
                self.branches.clear();
                self.branch_repos.clear();
                self.load = None;
                self.clear_ext_docs();
                self.scroll = UniformListScrollHandle::new();
            }
            self.mode = mode;
            self.sel = 0;
        }
        if mode.is_some() {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
        if mode == Some(Mode::Tabs) {
            if previous != mode {
                self.sel = crate::dock::focused_tabs(cx).1;
            }
            let by = owned::<Search>(cx).map_or(0, |s| s.tab_step.take());
            self.step(by, window, cx);
        }
        self.recent.clear();
        self.sync(window, cx);
    }

    /// Follows the mode, repo scope, query and workspace with the placeholder, quick open,
    /// recent files and branches.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo_scope = scope(cx);
        self.recent_load = None;
        let w = Workspace::get(cx);
        if w.scope().id() != &self.scope {
            self.scope = w.scope().id().clone();
            self.asked = None;
            self.seq += 1;
            self.recent.clear();
            self.files.clear();
            self.file_load = None;
            self.branch_repos.clear();
            self.branches.clear();
            self.load = None;
            self.clear_ext_docs();
            self.ext_docs_notified.clear();
            self.session_chats.clear();
            self.chat_seq += 1;
            self.chat_load = None;
            self.mr = None;
            self.sel = 0;
        }
        if matches!(
            self.mode,
            Some(Mode::File | Mode::Recent | Mode::Everywhere)
        ) {
            let repo = (self.mode == Some(Mode::File))
                .then(|| repo_scope.resolve(Workspace::get(cx)).map(String::from))
                .flatten();
            let recent = nav::recent(cx);
            self.recent_load = Some(cx.spawn(async move |this, cx| {
                let recent = recent
                    .await
                    .into_iter()
                    .filter(|l| repo.as_ref().is_none_or(|r| r == &l.repo))
                    .map(Item::File)
                    .collect();
                _ = this.update(cx, |this, cx| {
                    this.recent = recent;
                    this.invalidate_rows();
                    cx.notify();
                });
            }));
        }
        let w = Workspace::get(cx);
        let placeholder = match (self.mode, repo_scope.resolve(w)) {
            (Some(Mode::File), Some(repo)) => {
                let (_, rev) = super::source(&repo_scope, cx);
                format!("Files in {}", at_rev(w.name_of(repo), rev.as_deref()))
            }
            (Some(Mode::File), None) => format!("Files in {}", w.session_name()),
            (Some(Mode::Recent), _) => "Recent files".into(),
            (Some(Mode::Everywhere), _) => format!("Search in {}", w.session_name()),
            (Some(Mode::Action), _) => "Find an action".into(),
            (Some(Mode::Vcs), _) => "Find a git action".into(),
            (Some(Mode::Session), _) => "Go to a mission, chat, tab or !123".into(),
            (Some(Mode::Tabs), _) => "Switch to a tab".into(),
            (Some(Mode::Checkout(title)), _) => (*title).into(),
            (None, _) => String::new(),
        };
        if *self.input.read(cx).presentation().placeholder() != placeholder {
            self.input
                .update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        }
        self.invalidate_rows();
        self.search(cx);
        self.search_chats(cx);
        self.search_ext_docs(cx);
        self.search_mr(cx);
        self.load_branches(cx);
        cx.notify();
    }

    fn ask(&self, cx: &App) -> Ask {
        let scope = if self.mode == Some(Mode::Everywhere) {
            RepoScope::All
        } else {
            scope(cx)
        };
        let query = self.input.read(cx).value().to_string();
        let (repos, rev) = super::source(&scope, cx);
        let limit = match self.mode {
            Some(Mode::File) => 50,
            Some(Mode::Everywhere) => 10,
            _ => return None,
        };
        if query.is_empty() || repos.is_empty() {
            return None;
        }
        Some((query, repos, rev, limit))
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let ask = self.ask(cx);
        if ask == self.asked {
            return;
        }
        if self.asked.as_ref().map(|a| (&a.1, &a.2)) != ask.as_ref().map(|a| (&a.1, &a.2)) {
            self.files.clear();
            self.sel = 0;
        }
        self.asked = ask.clone();
        self.seq += 1;
        let seq = self.seq;
        self.file_load = None;
        let Some((query, repos, rev, limit)) = ask else {
            self.files.clear();
            return;
        };
        let scope = Workspace::get(cx).scope();
        let found = scope.quick_open(cx, repos, rev.clone(), query, limit);
        self.file_load = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                let found = found.unwrap_or_else(|error| {
                    kernel::activity::say(error.to_string(), true, cx);
                    vec![]
                });
                this.files = found
                    .into_iter()
                    .map(|m| Row {
                        item: Item::File(Location {
                            repo: m.repo,
                            rev: rev.clone(),
                            path: m.path,
                            line: None,
                            doc: None,
                        }),
                        indices: m.indices.into_iter().map(|i| i as usize).collect(),
                    })
                    .collect();
                this.invalidate_rows();
                cx.notify();
            })
            .ok();
        }));
    }

    fn load_branches(&mut self, cx: &mut Context<Self>) {
        if self.mode != Some(Mode::Everywhere) {
            self.branch_repos.clear();
            self.branches.clear();
            self.load = None;
            return;
        }
        if self.input.read(cx).value().trim().is_empty() {
            return;
        }
        let repos: Vec<String> = Workspace::get(cx)
            .session_repos()
            .iter()
            .map(|r| r.path.clone())
            .collect();
        if repos == self.branch_repos {
            return;
        }
        self.branch_repos = repos.clone();
        self.branches.clear();
        self.load = None;
        if repos.is_empty() {
            return;
        }
        let scope_id = self.scope.clone();
        let scope = Workspace::get(cx).scope().clone();
        self.load = Some(cx.spawn(async move |this, cx| {
            let mut branches = Vec::new();
            for chunk in repos.chunks(BRANCH_JOBS) {
                let tasks: Vec<_> = cx.update(|cx| {
                    chunk
                        .iter()
                        .map(|repo| (repo.clone(), scope.branches(cx, repo.clone())))
                        .collect()
                });
                for (repo, task) in tasks {
                    let Ok(b) = task.await else { continue };
                    let local = b.local.into_iter().map(|l| Item::Branch {
                        repo: repo.clone(),
                        label: l.name.clone(),
                        target: CheckoutTarget::Local { name: l.name },
                    });
                    let remote = b.remote.into_iter().map(|r| Item::Branch {
                        repo: repo.clone(),
                        label: format!("{}/{}", r.remote, r.name),
                        target: CheckoutTarget::Remote {
                            remote: r.remote,
                            name: r.name,
                        },
                    });
                    branches.extend(local.chain(remote));
                }
            }
            this.update(cx, |this, cx| {
                if this.scope == scope_id && this.branch_repos == repos {
                    this.branches = branches;
                    this.invalidate_rows();
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn clear_ext_docs(&mut self) {
        self.ext_docs.clear();
        self.ext_docs_asked = None;
        self.ext_docs_seq += 1;
        self.ext_docs_load = None;
    }

    fn ext_docs_active(&self) -> bool {
        matches!(self.mode, Some(Mode::Everywhere | Mode::Action))
    }

    fn search_ext_docs(&mut self, cx: &mut Context<Self>) {
        if !self.ext_docs_active() {
            self.clear_ext_docs();
            return;
        }
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.clear_ext_docs();
            return;
        }
        if let Some(all) = kernel::plugins::loaded(cx, &self.scope)
            && !all.iter().any(|p| {
                !p.shadowed
                    && p.state == detached_core::plugins::State::On
                    && p.manifest.docs.is_some()
            })
        {
            self.clear_ext_docs();
            return;
        }
        if self.ext_docs_asked.as_deref() == Some(query.as_str()) {
            return;
        }
        self.ext_docs_asked = Some(query.clone());
        self.ext_docs_seq += 1;
        let seq = self.ext_docs_seq;
        let scope = Workspace::get(cx).scope().clone();
        let scope_id = self.scope.clone();
        self.ext_docs_load = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let task = cx.update(|cx| scope.search_ext_docs(cx, query, None, 5));
            let found = match task.await {
                Ok(groups) => groups
                    .into_iter()
                    .filter(|g| !g.hits.is_empty() || g.error.is_some())
                    .collect(),
                Err(detached_core::error::Error::Cancelled) => vec![],
                Err(e) => vec![detached_core::ext_docs::ProviderHits {
                    provider: String::new(),
                    provider_name: "External docs".into(),
                    hits: vec![],
                    error: Some(e.to_string()),
                }],
            };
            _ = this.update(cx, |this, cx| {
                if this.ext_docs_seq == seq && this.scope == scope_id {
                    for group in &found {
                        if let Some(error) = &group.error
                            && this.ext_docs_notified.insert(group.provider.clone())
                        {
                            kernel::activity::notify(
                                kernel::activity::Notice {
                                    level: kernel::activity::Level::Warn,
                                    title: format!("{} search failed", group.provider_name),
                                    body: Some(error.clone()),
                                    ..kernel::activity::Notice::default()
                                },
                                cx,
                            );
                        }
                    }
                    this.ext_docs = found;
                    this.ext_docs_load = None;
                    this.invalidate_rows();
                    cx.notify();
                }
            });
        }));
    }

    fn append_ext_docs(&self, rows: &mut Vec<Row>) {
        for group in &self.ext_docs {
            if group.hits.is_empty() && group.error.is_none() {
                continue;
            }
            rows.push(Row::group(&group.provider_name));
            if let Some(error) = &group.error {
                let line = error.split_whitespace().collect::<Vec<_>>().join(" ");
                let detail = if line.is_empty() {
                    "Search failed"
                } else {
                    line.as_str()
                };
                rows.push(Row {
                    item: Item::ExternalDocError(format!("{}: {detail}", group.provider_name)),
                    indices: vec![],
                });
                continue;
            }
            for hit in &group.hits {
                rows.push(Row {
                    item: Item::ExternalDoc(hit.clone()),
                    indices: vec![],
                });
            }
        }
    }

    fn attach_doc(
        &mut self,
        hit: detached_core::ext_docs::DocHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Workspace::get(cx).scope().id() != &self.scope {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        self.return_focus = None;
        close(cx);
        crate::plugins::attach_ext_doc_hit(scope, hit, window, cx);
    }

    fn attach_selected_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let sel = resolve_sel(&rows, self.sel);
        if let Some(Row {
            item: Item::ExternalDoc(hit),
            ..
        }) = rows.get(sel)
        {
            self.attach_doc(hit.clone(), window, cx);
        }
    }

    fn search_chats(&mut self, cx: &mut Context<Self>) {
        self.chat_seq += 1;
        self.chat_load = None;
        let query = self.input.read(cx).value().trim().to_owned();
        if self.mode != Some(Mode::Session) || query.is_empty() {
            self.session_chats.clear();
            return;
        }
        self.session_chats = items::session_title_chats(&query, cx);
        let seq = self.chat_seq;
        let scope_id = self.scope.clone();
        self.chat_load = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHAT_DEBOUNCE).await;
            _ = this.update(cx, |this, cx| {
                if this.chat_seq != seq
                    || this.scope != scope_id
                    || this.mode != Some(Mode::Session)
                {
                    return;
                }
                this.session_chats = items::session_chats(&query, cx);
                this.chat_load = None;
                this.invalidate_rows();
                cx.notify();
            });
        }));
    }

    fn search_mr(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let Some((_, number)) = w.id().zip(
            (self.mode == Some(Mode::Session))
                .then(|| mr_number(&self.input.read(cx).value()))
                .flatten(),
        ) else {
            self.mr = None;
            return;
        };
        if self.mr.as_ref().is_some_and(|mr| mr.number == number) {
            return;
        }
        let scope = w.scope().clone();
        self.mr = Some(MrSearch {
            number,
            matches: None,
            _load: cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let task = cx.update(|cx| scope.sessions_for_mr(cx, number));
                let found = task.await;
                _ = this.update(cx, |this, cx| {
                    if this.scope == *scope.id()
                        && let Some(mr) = &mut this.mr
                        && mr.number == number
                    {
                        mr.matches = Some(found.unwrap_or_default());
                        this.invalidate_rows();
                        cx.notify();
                    }
                });
            }),
        });
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    pub(super) static CHAT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static ROWS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
