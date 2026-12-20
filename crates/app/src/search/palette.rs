//! Search Everywhere, Go to File, Find Action, VCS Operations and Recent Files.

mod history;

use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, BoxShadow, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyBinding, Modifiers, MouseMoveEvent, ParentElement, Pixels, Point, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, WeakFocusHandle, Window, div, prelude::FluentBuilder, px,
    uniform_list,
};

gpui_kit::actions!(
    palette,
    [
        HandoverPlaces,
        PaletteMoveDown,
        PaletteMoveUp,
        NextSection,
        PrevSection,
        AttachExternalDoc
    ]
);

use super::{Mode, Search, close, open, open_tabs};
use crate::actions::{self, Action, Group, Registration};
use crate::dock::{self, RecentTab};
use crate::repos::{self, CheckoutTarget, RepoScope};
use crate::util::fuzzy;
use crate::{files, keymap};
use kernel::activity::Activity;
use kernel::calls::ScopeId;
use kernel::doc::{Doc, Location};
use kernel::nav;
use kernel::waiting::{Entry, Waiting};
use kernel::workspace::{Event, Workspace};
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, space, text, theme};

#[derive(Clone)]
enum Item {
    File(Location),
    Branch {
        repo: String,
        label: String,
        target: CheckoutTarget,
    },
    /// Disabled reason when unavailable, `None` when runnable.
    Action(Action, Option<&'static str>),
    DockApp {
        title: &'static str,
        name: &'static str,
        action: Option<&'static str>,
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
        path: String,
    },
    SectionHeader(String),
    ExternalDoc(detached_core::ext_docs::DocHit),
}

impl Item {
    fn selectable(&self) -> bool {
        !matches!(self, Item::SectionHeader(_))
    }

    fn chat_key(&self, cx: &App) -> Option<history::ChatKey> {
        match self {
            Item::Chat(_, _, chat) => Some(history::ChatKey::new(chat, cx)),
            _ => None,
        }
    }

    /// What the query matches.
    fn text(&self) -> &str {
        match self {
            Item::File(l) => &l.path,
            Item::Checkout { name, .. } => name,
            Item::Branch { label, .. } => label,
            Item::Action(a, _) => a.title,
            Item::DockApp { title, .. } => title,
            Item::Recent(tab) => &tab.title,
            Item::NewSession { title, .. } => title,
            Item::Session(_, title)
            | Item::Archived(_, title)
            | Item::Tab(title, _)
            | Item::Chat(title, ..)
            | Item::Waiting(title, _)
            | Item::SectionHeader(title) => title,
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

const ROW: Pixels = px(30.);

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
    section: usize,
    input: Entity<InputState>,
    sel: usize,
    history_selection: Option<history::Selection<history::ChatKey>>,
    history_page: Option<history::Page>,
    return_focus: Option<WeakFocusHandle>,
    from_terminal: bool,
    history_action_focus: FocusHandle,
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
    mr: Option<MrSearch>,
    scroll: UniformListScrollHandle,
    /// A move to the same place (content scrolled under a resting pointer) does not select.
    mouse: Option<Point<Pixels>>,
    _subscriptions: Vec<Subscription>,
    _actions: Vec<Registration>,
}

impl Palette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe_global_in::<Search>(window, Self::opened),
            crate::chat::observe_open(cx),
            cx.observe(&kernel::inbox::Messages::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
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
                    this.history_selection = None;
                    if this.in_chat_history(cx) {
                        this.scroll.scroll_to_item(0, ScrollStrategy::Nearest);
                    }
                    this.search(cx);
                    this.search_ext_docs(cx);
                    this.search_mr(cx);
                    cx.notify();
                }
            }),
        ];
        cx.bind_keys([
            KeyBinding::new("tab", HandoverPlaces, Some("SessionPalette")),
            KeyBinding::new("tab", HandoverPlaces, Some("SessionPalette > Input")),
            KeyBinding::new("ctrl-n", PaletteMoveDown, Some("Palette")),
            KeyBinding::new("ctrl-n", PaletteMoveDown, Some("Palette > Input")),
            KeyBinding::new("ctrl-p", PaletteMoveUp, Some("Palette")),
            KeyBinding::new("ctrl-p", PaletteMoveUp, Some("Palette > Input")),
            KeyBinding::new("tab", NextSection, Some("PaletteSections")),
            KeyBinding::new("tab", NextSection, Some("PaletteSections > Input")),
            KeyBinding::new("shift-tab", PrevSection, Some("PaletteSections")),
            KeyBinding::new("shift-tab", PrevSection, Some("PaletteSections > Input")),
            KeyBinding::new("alt-enter", AttachExternalDoc, Some("Palette")),
            KeyBinding::new("alt-enter", AttachExternalDoc, Some("Palette > Input")),
        ]);
        let mut reg = |id, group, mode: Mode| {
            actions::register(cx, id, mode.title(), group, move |_, cx| open(mode, cx))
        };
        let actions = vec![
            reg("search.everywhere", Group::Search, Mode::Everywhere),
            reg("file.goto", Group::Search, Mode::File),
            reg("action.find", Group::Search, Mode::Action),
            reg("vcs.popup", Group::Vcs, Mode::Vcs),
            reg("file.recent", Group::Navigate, Mode::Recent),
            reg("session.switch", Group::View, Mode::Session),
            actions::register(cx, "tabs.switcher", "Switch Tab", Group::View, |_, cx| {
                open_tabs(1, cx)
            }),
            actions::register(
                cx,
                "tabs.switcherBack",
                "Switch Tab Backward",
                Group::View,
                |_, cx| open_tabs(-1, cx),
            ),
        ];
        Palette {
            scope: Workspace::get(cx).scope().id().clone(),
            mode: None,
            section: 0,
            input,
            sel: 0,
            history_selection: None,
            history_page: None,
            return_focus: None,
            from_terminal: false,
            history_action_focus: cx.focus_handle().tab_stop(true),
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
            mr: None,
            scroll: UniformListScrollHandle::new(),
            mouse: None,
            _subscriptions: subscriptions,
            _actions: actions,
        }
    }

    /// A new mode resets the selection, opening clears the query and the scroll; the query field
    /// takes focus.
    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = cx.global::<Search>().mode;
        if self.in_chat_history(cx) || (self.mode.is_none() && mode.is_some()) {
            self.return_focus = window.focused(cx).map(|focus| focus.downgrade());
            self.from_terminal = keymap::in_terminal(window, cx);
        } else if mode.is_none() {
            self.from_terminal = false;
            if let Some(trigger) = self.return_focus.take().and_then(|focus| focus.upgrade()) {
                window.focus(&trigger, cx);
            }
        }
        self.history_page = None;
        self.history_selection = None;
        let previous = self.mode;
        if mode != self.mode {
            if self.mode.is_none()
                || matches!(
                    mode,
                    Some(Mode::Checkout(_, _) | Mode::Session | Mode::Tabs | Mode::Vcs)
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
            self.section = 0;
            self.sel = 0;
        }
        if mode.is_some() {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
        if mode == Some(Mode::Tabs) {
            if previous != mode {
                self.sel = crate::dock::focused_tabs(cx).1;
            }
            let by = cx.global::<Search>().tab_step.take();
            self.step(by, window, cx);
        }
        self.sync(window, cx);
    }

    /// Follows the mode, repo scope, query and workspace with the placeholder, quick open,
    /// recent files and branches.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo_scope = cx.global::<Search>().scope.clone();
        self.recent.clear();
        self.recent_load = None;
        let w = Workspace::get(cx);
        if w.scope().id() != &self.scope {
            self.scope = w.scope().id().clone();
            self.history_selection = None;
            self.history_page = None;
            if cx.global::<Search>().chat_session.is_some() {
                cx.global_mut::<Search>().chat_session = None;
            }
            self.asked = None;
            self.seq += 1;
            self.files.clear();
            self.file_load = None;
            self.branch_repos.clear();
            self.branches.clear();
            self.load = None;
            self.clear_ext_docs();
            self.mr = None;
            self.sel = 0;
        }
        if matches!(self.mode, Some(Mode::File | Mode::Recent)) {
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
                    cx.notify();
                });
            }));
        }
        let w = Workspace::get(cx);
        let placeholder = match (self.mode, repo_scope.resolve(w)) {
            (Some(Mode::File), Some(repo)) => format!("Files in {}", w.name_of(repo)),
            (Some(Mode::File), None) => format!("File name in {}", w.session_name()),
            (Some(Mode::Everywhere), _) => format!("Search in {}", w.session_name()),
            (Some(Mode::Session), _) if history_session(cx).is_some() => "Search chats".into(),
            (Some(Mode::Session), _) => "Search sessions, chats, tabs, or !123".into(),
            (Some(Mode::Tabs), _) => "Switch to a tab in this pane".into(),
            (Some(Mode::Checkout(_, _)), _) => "Search checkouts".into(),
            _ => "Type to search".into(),
        };
        if *self.input.read(cx).presentation().placeholder() != placeholder {
            self.input
                .update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        }
        self.search(cx);
        self.search_ext_docs(cx);
        self.search_mr(cx);
        self.load_branches(cx);
        cx.notify();
    }

    fn ask(&self, cx: &App) -> Ask {
        let scope = if self.mode == Some(Mode::Everywhere) {
            RepoScope::All
        } else {
            cx.global::<Search>().scope.clone()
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
                    Activity::global(cx).update(cx, |a, cx| a.say(error.to_string(), true, cx));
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
                cx.notify();
            })
            .ok();
        }));
    }

    fn load_branches(&mut self, cx: &mut Context<Self>) {
        let repos: Vec<String> = if self.mode == Some(Mode::Everywhere) {
            Workspace::get(cx)
                .session_repos()
                .iter()
                .map(|r| r.path.clone())
                .collect()
        } else {
            vec![]
        };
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
        let tasks: Vec<_> = repos
            .iter()
            .map(|repo| (repo.clone(), scope.branches(cx, repo.clone())))
            .collect();
        self.load = Some(cx.spawn(async move |this, cx| {
            let mut branches = Vec::new();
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
            this.update(cx, |this, cx| {
                if this.scope == scope_id && this.branch_repos == repos {
                    this.branches = branches;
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
        self.mode == Some(Mode::Everywhere)
            || (self.mode == Some(Mode::Action) && self.section == 0)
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
            let found: Vec<_> = task
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|g| !g.hits.is_empty())
                .collect();
            _ = this.update(cx, |this, cx| {
                if this.ext_docs_seq == seq && this.scope == scope_id {
                    this.ext_docs = found;
                    cx.notify();
                }
            });
        }));
    }

    fn append_ext_docs(&self, rows: &mut Vec<Row>) {
        for group in &self.ext_docs {
            if group.hits.is_empty() {
                continue;
            }
            rows.push(Row {
                item: Item::SectionHeader(group.provider_name.clone()),
                indices: vec![],
            });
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
        }) = rows.into_iter().nth(sel)
        {
            self.attach_doc(hit, window, cx);
        }
    }

    fn search_mr(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let Some((_, number)) = w.id().zip(
            (self.mode == Some(Mode::Session) && cx.global::<Search>().chat_session.is_none())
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
                        cx.notify();
                    }
                });
            }),
        });
    }

    fn sections(&self, window: &Window, cx: &App) -> Vec<(&'static str, Vec<Item>)> {
        let all_actions: Vec<Item> = actions::all_in(Some(window), cx)
            .into_iter()
            .map(|(a, off)| Item::Action(a, off))
            .collect();
        match self.mode {
            Some(Mode::Vcs) => {
                let vcs: Vec<Item> = all_actions
                    .into_iter()
                    .filter(|i| matches!(i, Item::Action(a, _) if a.group == Group::Vcs && a.id != "vcs.popup"))
                    .collect();
                let sync: Vec<Item> = vcs
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _)
                                if matches!(
                                    a.id,
                                    "vcs.update"
                                        | "vcs.fetch"
                                        | "vcs.fetchAll"
                                        | "vcs.pullAll"
                                        | "vcs.prune"
                                        | "vcs.pruneAll"
                                )
                        )
                    })
                    .cloned()
                    .collect();
                let branches: Vec<Item> = vcs
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _)
                                if matches!(a.id, "vcs.checkout" | "vcs.newBranch" | "vcs.deleteBranch")
                        )
                    })
                    .cloned()
                    .collect();
                let history: Vec<Item> = vcs
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _)
                                if matches!(a.id, "vcs.fileHistory" | "vcs.lineHistory" | "mr.create" | "pipeline.run")
                                    || a.id.starts_with("review.")
                        )
                    })
                    .cloned()
                    .collect();
                vec![
                    ("All", vcs),
                    ("Sync", sync),
                    ("Branches", branches),
                    ("History & Forge", history),
                ]
            }
            Some(Mode::Action) => {
                let mut apps: Vec<Item> = dock::apps(cx)
                    .into_iter()
                    .map(|app| Item::DockApp {
                        title: app.title,
                        name: app.name,
                        action: app.action,
                    })
                    .collect();
                apps.push(Item::DockApp {
                    title: "Terminal",
                    name: "terminal",
                    action: Some("panel.terminal"),
                });
                let all = all_actions.clone();
                let view = all_actions
                    .iter()
                    .filter(|i| matches!(i, Item::Action(a, _) if a.group == Group::View))
                    .cloned()
                    .collect();
                let git = all_actions
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _) if matches!(a.group, Group::Vcs | Group::Diff)
                        )
                    })
                    .cloned()
                    .collect();
                let nav = all_actions
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _) if matches!(a.group, Group::Navigate | Group::Search)
                        )
                    })
                    .cloned()
                    .collect();
                let plugins: Vec<Item> = all_actions
                    .iter()
                    .filter(|i| matches!(i, Item::Action(a, _) if a.group == Group::Plugins))
                    .cloned()
                    .collect();
                let mut sections = vec![
                    ("All", all),
                    ("Apps", apps),
                    ("View", view),
                    ("Git", git),
                    ("Navigate", nav),
                ];
                if !plugins.is_empty() {
                    sections.push(("Plugins", plugins));
                }
                sections
            }
            _ => vec![],
        }
    }

    fn step_section(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let count = self.sections(window, cx).len();
        if count <= 1 {
            return;
        }
        self.section = (self.section as isize + delta).rem_euclid(count as isize) as usize;
        self.sel = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.search_ext_docs(cx);
        cx.notify();
    }

    fn rows(&self, window: &Window, cx: &App) -> Vec<Row> {
        let query = self.input.read(cx).value();
        let actions = |vcs: bool| {
            let all: Vec<Item> = actions::all_in(Some(window), cx)
                .into_iter()
                .filter(|(a, _)| !vcs || a.group == Group::Vcs && a.id != "vcs.popup")
                .map(|(a, off)| Item::Action(a, off))
                .collect();
            hits(&all, &query)
        };
        match self.mode {
            Some(Mode::File) if !query.is_empty() => self.files.clone(),
            Some(Mode::File | Mode::Recent) => hits(&self.recent, &query),
            Some(Mode::Action | Mode::Vcs) => {
                let sections = self.sections(window, cx);
                let items = sections
                    .get(self.section)
                    .or_else(|| sections.first())
                    .map(|(_, items)| items.as_slice())
                    .unwrap_or(&[]);
                let mut rows = hits(items, &query);
                if self.mode == Some(Mode::Action) && self.section == 0 && !query.trim().is_empty()
                {
                    self.append_ext_docs(&mut rows);
                }
                rows
            }
            Some(Mode::Everywhere) if !query.is_empty() => {
                let branches = hits(&self.branches, &query).into_iter().take(10);
                let actions = actions(false).into_iter().take(10);
                let mut rows: Vec<Row> = self
                    .files
                    .iter()
                    .cloned()
                    .chain(branches)
                    .chain(actions)
                    .collect();
                self.append_ext_docs(&mut rows);
                rows
            }
            Some(Mode::Tabs) => {
                let items: Vec<_> = crate::dock::focused_tabs(cx)
                    .0
                    .into_iter()
                    .map(|(id, title)| Item::Tab(title, id))
                    .collect();
                hits(&items, &query)
            }
            Some(Mode::Checkout(_, writable)) => {
                let items: Vec<_> = Workspace::get(cx)
                    .session_repos()
                    .iter()
                    .filter(|repo| !writable || !repo.read_only)
                    .map(|repo| Item::Checkout {
                        name: repo.name.clone(),
                        path: repo.path.clone(),
                    })
                    .collect();
                hits(&items, &query)
            }
            Some(Mode::Session) => {
                let w = Workspace::get(cx);
                if let Some(id) = history_session(cx) {
                    return session_hits(&chat_items(id, cx), query.trim(), cx);
                }
                if let Some(mr) = &self.mr {
                    let Some(ids) = &mr.matches else {
                        return vec![];
                    };
                    let items: Vec<_> = w
                        .sessions()
                        .iter()
                        .filter(|s| (s.listed() || s.archived.is_some()) && ids.contains(&s.id))
                        .map(session_item)
                        .collect();
                    if !items.is_empty() {
                        return hits(&items, "");
                    }
                    return new_session(query.trim(), cx);
                }
                let query = query.trim();
                let waiting = Waiting::get(cx);
                let entries = waiting
                    .entries()
                    .filter(|entry| {
                        entry.scope.as_ref().map_or_else(
                            || {
                                w.scope().id().is_local()
                                    && crate::waiting::owner(entry, cx)
                                        .is_some_and(|(ws, _)| ws == w.scope().id().workspace)
                            },
                            |scope| scope == w.scope().id(),
                        )
                    })
                    .map(|entry| {
                        let (label, detail, _) = crate::waiting::label(entry, cx);
                        Item::Waiting(format!("{label} · {detail}"), entry.clone())
                    })
                    .collect::<Vec<_>>();
                let mut rows = hits(&entries, query);
                let has_ask = |session: &str, repo: &str, n| {
                    kernel::chat::find(w.scope().id(), session, repo, n, cx).is_some_and(|chat| {
                        chat.read(cx)
                            .sessions
                            .iter()
                            .any(|s| waiting.has_ask(s.entity_id()))
                    })
                };
                let recent = if query.is_empty() {
                    dock::recent_tabs(cx)
                } else {
                    vec![]
                };
                let tabs: Vec<_> = recent
                    .iter()
                    .filter(|tab| match &tab.doc {
                        Doc::Chat { repo, n } => !has_ask(&tab.session, repo, *n),
                        _ => true,
                    })
                    .cloned()
                    .map(|mut tab| {
                        if let Doc::Chat { repo, n } = &tab.doc
                            && let Some(chat) =
                                kernel::chat::find(w.scope().id(), &tab.session, repo, *n, cx)
                            && let Some(title) =
                                chat.read(cx).topic(cx).and_then(|t| t.lines().next())
                        {
                            tab.title = title.to_owned();
                        }
                        Item::Recent(tab)
                    })
                    .collect();
                rows.extend(hits(&tabs, ""));
                let mut items = vec![Item::Session(
                    detached_core::sessions::MAIN.into(),
                    "Main checkouts".into(),
                )];
                items.extend(
                    w.sessions()
                        .iter()
                        .filter(|s| s.visible())
                        .map(session_item),
                );
                items.extend(
                    dock::switchable_tabs(cx, query.is_empty())
                        .into_iter()
                        .map(|(id, title)| Item::Tab(title, id)),
                );
                for id in std::iter::once(detached_core::sessions::MAIN).chain(
                    w.sessions()
                        .iter()
                        .filter(|s| s.visible())
                        .map(|s| s.id.as_str()),
                ) {
                    items.extend(chat_items(id, cx).into_iter().filter(|item| {
                        let Item::Chat(_, _, c) = item else {
                            return false;
                        };
                        !query.is_empty()
                            || c.past_only
                            || (c.worker.is_some() && c.tab.chat.is_none())
                            || !(has_ask(id, &c.tab.repo, c.tab.n)
                                || recent.iter().any(|tab| {
                                    tab.session == id
                                        && matches!(&tab.doc, Doc::Chat { repo, n }
                                    if repo == &c.tab.repo && *n == c.tab.n)
                                }))
                    }));
                }
                items.extend(
                    w.sessions()
                        .iter()
                        .filter(|s| s.archived.is_some())
                        .map(session_item),
                );
                items.extend(
                    [
                        "mission.new",
                        "session.new",
                        "session.addRepo",
                        "session.archive",
                    ]
                    .into_iter()
                    .filter(|id| {
                        *id != "session.addRepo" || w.session_id() != detached_core::sessions::MAIN
                    })
                    .filter_map(|id| actions::find(id).map(|a| Item::Action(*a, None)))
                    // An untitled mission's chat already reads "New mission"; one row is enough.
                    .filter(|a| {
                        let shown = |t: &str| t == a.text();
                        !rows.iter().any(|r| shown(r.item.text()))
                            && !items.iter().any(|i| shown(i.text()))
                    })
                    .collect::<Vec<_>>(),
                );
                rows.extend(session_hits(&items, query, cx));
                if rows.is_empty() {
                    new_session(query, cx)
                } else {
                    rows
                }
            }
            Some(Mode::Everywhere) | None => vec![],
        }
    }

    fn step(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let n = rows.len();
        if n == 0 {
            return;
        }
        let dir = if by < 0 { -1isize } else { 1 };
        let steps = by.unsigned_abs().max(1);
        let mut cur = resolve_sel(&rows, self.sel);
        for _ in 0..steps {
            for _ in 0..n {
                cur = (cur as isize + dir).rem_euclid(n as isize) as usize;
                if rows[cur].item.selectable() {
                    break;
                }
            }
        }
        self.sel = cur;
        self.history_selection = None;
        self.scroll
            .scroll_to_item(self.sel, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let Some(row) = rows.into_iter().nth(i).filter(|r| r.item.selectable()) else {
            return;
        };
        self.choose_item(row.item, window, cx);
    }

    fn choose_item(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        if Workspace::get(cx).scope().id() != &self.scope {
            return;
        }
        if matches!(&item, Item::Action(_, Some(_))) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        let checkout = cx.global_mut::<Search>().checkout.take();
        let return_focus = self.return_focus.take();
        close(cx);
        match item {
            Item::Checkout { path, .. } => {
                if let Some(run) = checkout {
                    run(path, window, cx);
                }
            }
            Item::File(loc)
                if matches!(self.mode, Some(Mode::File | Mode::Recent))
                    && (self.mode == Some(Mode::Recent)
                        || self.input.read(cx).value().is_empty()) =>
            {
                let w = Workspace::get(cx);
                let session = w.session_id().to_owned();
                let scope = self.scope.clone();
                let ready = w.scope().available_files(cx, vec![loc.clone()]);
                kernel::spawn(cx, async move |cx| {
                    let ready = ready.await;
                    cx.update(|cx| {
                        let w = Workspace::get(cx);
                        if w.scope().id() != &scope || w.session_id() != session {
                            return;
                        }
                        let error = match ready {
                            Ok(files)
                                if !files.is_empty()
                                    && w.session_repos().iter().any(|r| r.path == loc.repo) =>
                            {
                                files::open(cx, loc);
                                return;
                            }
                            Ok(_) => "The recent file is outside the current session.".into(),
                            Err(error) => error.to_string(),
                        };
                        Activity::global(cx).update(cx, |a, cx| a.say(error, true, cx));
                    });
                })
                .detach();
            }
            Item::File(loc) => files::open(cx, loc),
            Item::Action(a, _) if a.id == "hints.open" => {
                crate::shell::show_labels_after_palette(window, cx);
            }
            Item::Action(a, _) => {
                actions::dispatch(window, cx, a.id);
                if cx.global::<Search>().mode.is_some() {
                    self.return_focus = return_focus;
                }
            }
            Item::DockApp { name, .. } => dock::open(name, window, cx),
            Item::Session(id, _) => crate::sessions::resume(&id, window, cx),
            Item::Archived(id, _) => {
                if let Some(set) = Workspace::get(cx)
                    .sessions()
                    .iter()
                    .find(|s| s.id == id && s.archived.is_some())
                    .cloned()
                {
                    crate::sessions::provision::resume(set, window, cx);
                }
            }
            Item::Tab(_, id) => dock::select_tab(id, window, cx),
            Item::Recent(tab) => {
                if matches!(tab.doc, Doc::Chat { .. }) {
                    crate::sessions::set_expanded(&tab.session, true, cx);
                }
                crate::shell::enter_session(window, cx);
                let w = Workspace::get(cx);
                if w.session_id() == tab.session {
                    dock::select_tab(tab.panel, window, cx);
                } else if w.id().is_some() {
                    let scope = w.scope().id().clone();
                    Workspace::global(cx).update(cx, |w, cx| {
                        w.show_in_scope(scope, tab.session, tab.doc, true, cx)
                    });
                }
            }
            Item::NewSession { name, .. } => {
                crate::sessions::provision::new_named(&name, window, cx)
            }
            Item::Chat(_, _, chat) => {
                if let Some((_, id)) = &chat.tab.owner {
                    crate::sessions::set_expanded(id, true, cx);
                }
                crate::shell::enter_session(window, cx);
                chat.open(cx);
            }
            Item::Waiting(_, entry) => {
                if let Some((_, id)) = crate::waiting::owner(&entry, cx) {
                    crate::sessions::set_expanded(&id, true, cx);
                }
                crate::waiting::open(&entry, cx);
            }
            Item::Branch { repo, target, .. } => {
                repos::checkout(cx, &repo, target).detach();
            }
            Item::ExternalDoc(hit) => {
                crate::plugins::open_ext_doc(hit, window, cx);
            }
            Item::SectionHeader(_) => {}
        }
    }

    fn row(
        &self,
        i: usize,
        row: &Row,
        mixed_history_roles: Option<bool>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let t = theme(cx);
        if let Item::SectionHeader(title) = &row.item {
            return div()
                .id(("palette.group", i))
                .test_support()
                .aria_label(title.clone())
                .w_full()
                .h(theme::scale(ROW))
                .px(space::MD)
                .flex()
                .items_center()
                .when(i > 0, |d| d.border_t_1().border_color(t.line))
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(title.clone())
                .into_any_element();
        }
        let chat_row = matches!(
            row.item,
            Item::Chat(..)
                | Item::Recent(RecentTab {
                    doc: Doc::Chat { .. },
                    ..
                })
        );
        let label = if chat_row {
            row.item
                .text()
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        } else {
            row.item.text().to_owned()
        };
        let (detail, off) = match &row.item {
            Item::File(l) => {
                let name = Workspace::get(cx).name_of(&l.repo);
                let at = |rev| format!("{name} @ {rev}");
                (l.rev.as_ref().map_or(name.to_string(), at), false)
            }
            Item::Branch { .. } => ("Checkout".to_string(), false),
            Item::Checkout { name, path } => {
                let home = Workspace::get(cx)
                    .scope()
                    .id()
                    .is_local()
                    .then(std::env::home_dir)
                    .flatten();
                (checkout_detail(name, path, home.as_deref()), false)
            }
            Item::Session(..) => ("Session".to_string(), false),
            Item::Archived(..) => ("Archived · Resume".to_string(), false),
            Item::Tab(..) => ("Tab".to_string(), false),
            Item::Chat(_, owner, chat) => (
                match mixed_history_roles {
                    Some(false) => String::new(),
                    Some(true) => chat_role(chat).into(),
                    None => owner.clone(),
                },
                false,
            ),
            Item::Recent(tab) => (session_name(&tab.session, Workspace::get(cx)).into(), false),
            Item::Waiting(..) => ("Needs you".to_string(), false),
            Item::NewSession { .. } => (String::new(), false),
            Item::Action(a, off) => (
                keymap::chord_for_context(a.id, self.from_terminal, cx),
                off.is_some(),
            ),
            Item::ExternalDoc(hit) => (hit.collection.clone().unwrap_or_default(), false),
            Item::SectionHeader(_) => (String::new(), false),
            Item::DockApp { action, .. } => (
                action
                    .filter(|id| {
                        !matches!(
                            *id,
                            "panel.mergeRequests"
                                | "panel.pipelines"
                                | "panel.council"
                                | "panel.docs"
                                | "panel.events"
                        )
                    })
                    .map(|id| keymap::chord_for_context(id, self.from_terminal, cx))
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| "App tab".into()),
                false,
            ),
        };
        let on = i == self.sel;
        let ring = BoxShadow::new(px(0.), px(0.), t.selected_ring)
            .spread_radius(px(1.))
            .inset();
        let name = |s: &str, hits: &[usize]| {
            div()
                .whitespace_nowrap()
                .font_weight(FontWeight::MEDIUM)
                .child(ui::highlighted(s.to_string(), hits, cx))
        };
        let icon = |i: Icon| {
            div()
                .flex()
                .flex_none()
                .text_color(t.muted)
                .child(i.size(theme::control::ICON))
        };
        let small = div()
            .id(("palette.row.detail", i))
            .test_support()
            .min_w_0()
            .max_w(gpui_kit::relative(0.4))
            .truncate()
            .when(chat_row, |s| s.text_ellipsis_middle())
            .when(detail.is_empty(), |s| s.hidden())
            .text_size(text::small())
            .text_color(t.muted);
        let jump = (i < 9
            && matches!(row.item, Item::Waiting(..) | Item::Recent(_))
            && self.input.read(cx).value().trim().is_empty())
        .then(|| {
            let prefix = if cx.platform_info().is_mac() {
                "⌘"
            } else {
                "Ctrl+"
            };
            ui::kbd(format!("{prefix}{}", i + 1), cx).text_color(t.muted)
        });
        let off_reason = match &row.item {
            Item::Action(_, reason) => *reason,
            _ => None,
        };
        let item = row.item.clone();
        let base = div()
            .id(("palette.row", i))
            .map(|d| {
                if chat_row {
                    ui::titled(d, label.clone())
                } else {
                    d.aria_label(label.clone())
                }
            })
            .role(Role::ListBoxOption)
            .aria_description(match off_reason {
                Some(reason) if reason == actions::UNAVAILABLE => {
                    "Unavailable in this view. Open the area where this command applies."
                        .to_string()
                }
                Some(reason) => reason.to_string(),
                None => detail.clone(),
            })
            .aria_selected(on)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(space::MD)
            .h(theme::scale(ROW))
            .px(space::MD)
            .rounded(radius::ITEM)
            .when(on, |r| r.bg(t.popover_selected).shadow(vec![ring]))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if this.mouse.replace(e.position) != Some(e.position) && this.sel != i {
                    this.sel = i;
                    this.history_selection = None;
                    cx.notify();
                }
            }))
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if matches!(&item, Item::Action(_, Some(_))) {
                    this.sel = i;
                }
                this.choose_item(item.clone(), window, cx);
            }));
        let scoped = self.in_chat_history(cx);
        let base = match &row.item {
            Item::Chat(_, _, chat) if scoped => {
                let key = history::ChatKey::new(chat, cx);
                base.on_aux_click(cx.listener(
                    move |this, event: &gpui_kit::ClickEvent, window, cx| {
                        if event.is_secondary() {
                            this.open_history_actions(&key, false, window, cx);
                            cx.stop_propagation();
                        }
                    },
                ))
            }
            Item::Chat(_, _, chat) => {
                let chat = chat.clone();
                base.on_aux_click(cx.listener(
                    move |this, event: &gpui_kit::ClickEvent, window, cx| {
                        if event.is_secondary() {
                            this.return_focus = None;
                            close(cx);
                            chat.menu(cx).show(event.position(), window, cx);
                        }
                    },
                ))
            }
            _ => base,
        };
        let row = match &row.item {
            Item::File(_) => {
                let [(file, file_hits), (dir, dir_hits)] = split(&label, &row.indices);
                base.child(icon(Icon::File))
                    .child(
                        name(file, &file_hits)
                            .max_w(gpui_kit::relative(0.55))
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(ui::highlighted(dir.to_string(), &dir_hits, cx)),
                    )
                    .child(small.child(detail))
            }
            Item::Branch { .. }
            | Item::Session(..)
            | Item::Archived(..)
            | Item::Tab(..)
            | Item::Chat(..)
            | Item::Recent(_)
            | Item::NewSession { .. } => {
                let branch_chip = match &row.item {
                    Item::Branch { repo, .. } => {
                        let w = Workspace::get(cx);
                        (w.session_repos().len() > 1).then(|| w.name_of(repo).to_owned())
                    }
                    _ => None,
                };
                base.child(icon(match &row.item {
                    Item::Session(id, _) if id == detached_core::sessions::MAIN => Icon::Home,
                    Item::Session(..) => Icon::Folder,
                    Item::Archived(..) => Icon::Archive,
                    Item::Chat(..) => Icon::Chat,
                    Item::Recent(tab) if matches!(tab.doc, Doc::Chat { .. }) => Icon::Chat,
                    Item::Recent(tab) if matches!(tab.doc, Doc::Terminal { .. }) => Icon::Terminal,
                    Item::Recent(_) => Icon::PanelBottom,
                    Item::Tab(..) => Icon::File,
                    Item::NewSession { .. } => Icon::Plus,
                    _ => Icon::Branch,
                }))
                .child(if chat_row {
                    ui::chat_title(&label, &row.indices, cx).flex_1()
                } else {
                    name(&label, &row.indices).flex_1().min_w_0().truncate()
                })
                .children(branch_chip.map(|r| ui::repo_chip(r, cx)))
                .child(small.child(detail))
                .children(jump)
                .when(scoped, |d| {
                    let Some(key) = row.item.chat_key(cx) else {
                        return d;
                    };
                    d.child(
                        ui::titled(
                            ui::icon_button(
                                ("palette.chat.actions", i),
                                Icon::More.size(theme::control::SMALL_ICON),
                                cx,
                            ),
                            format!("Actions for {label} (Shift+F10)"),
                        )
                        .test_support()
                        .tab_index(0)
                        .tab_stop(on)
                        .when(on, |b| b.track_focus(&self.history_action_focus))
                        .on_hint_click(cx.listener(
                            move |this, e: &gpui_kit::ClickEvent, window, cx| {
                                this.open_history_actions(&key, e.is_keyboard(), window, cx);
                                cx.stop_propagation();
                            },
                        )),
                    )
                })
            }
            Item::Waiting(_, entry) => base
                .child(ui::signal_dot(crate::waiting::label(entry, cx).2, cx))
                .child(name(&label, &row.indices).flex_1().min_w_0().truncate())
                .child(small.child(detail))
                .children(jump),
            Item::Checkout { path, .. } => {
                let full = SharedString::from(path.clone());
                base.tooltip(move |w, cx| {
                    let full = full.clone();
                    Tooltip::element(move |_, _| full.clone().test_text(full.clone())).build(w, cx)
                })
                .child(icon(Icon::Tree))
                .child(
                    name(&label, &row.indices)
                        .max_w(gpui_kit::relative(0.55))
                        .min_w_0()
                        .truncate(),
                )
                .child(
                    div()
                        .id(("palette.row.detail", i))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(detail),
                )
            }
            Item::ExternalDoc(hit) => {
                let attach_hit = hit.clone();
                base.child(icon(Icon::Book))
                    .child(name(&label, &row.indices).flex_1().min_w_0().truncate())
                    .child(small.child(detail))
                    .child(
                        ui::titled(
                            ui::icon_button(
                                ("palette.doc.attach", i),
                                Icon::Chat.size(theme::control::SMALL_ICON),
                                cx,
                            ),
                            "Attach to chat (Alt+Enter)",
                        )
                        .test_support()
                        .on_hint_click(cx.listener(
                            move |this, _, window, cx| {
                                this.attach_doc(attach_hit.clone(), window, cx);
                                cx.stop_propagation();
                            },
                        )),
                    )
            }
            Item::SectionHeader(_) => unreachable!(),
            Item::Action(..) | Item::DockApp { .. } => base
                .when_some(off_reason, |d, reason| {
                    d.tooltip(move |w, cx| Tooltip::new(reason).build(w, cx))
                })
                .child(div().flex_none().w(px(14.)))
                .child(
                    name(&label, &row.indices)
                        .id(("palette.row.title", i))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(off, |d| d.text_color(t.muted)),
                )
                .when(!detail.is_empty(), |r| {
                    r.child(
                        ui::kbd(detail, cx)
                            .id(("palette.row.kbd", i))
                            .test_support()
                            .text_color(t.muted),
                    )
                }),
        };
        ui::disabled(row, off).test_support().into_any_element()
    }
}

fn resolve_sel(rows: &[Row], sel: usize) -> usize {
    if rows.get(sel).is_some_and(|r| r.item.selectable()) {
        return sel;
    }
    rows.iter()
        .enumerate()
        .skip(sel)
        .chain(rows.iter().enumerate().take(sel))
        .find_map(|(i, r)| r.item.selectable().then_some(i))
        .unwrap_or(0)
}

fn session_hits(items: &[Item], query: &str, cx: &App) -> Vec<Row> {
    let mut rows = hits(items, query);
    if query.is_empty() {
        return rows;
    }
    let found: std::collections::HashSet<_> = rows
        .iter()
        .filter_map(|r| match &r.item {
            Item::Chat(_, _, c) => Some(std::rc::Rc::as_ptr(c)),
            _ => None,
        })
        .collect();
    let query = query.to_lowercase();
    let contains = |s: &str| s.to_lowercase().contains(&query);
    for item in items {
        let Item::Chat(_, owner, chat) = item else {
            continue;
        };
        if found.contains(&std::rc::Rc::as_ptr(chat)) {
            continue;
        }
        let matches = contains(owner)
            || contains(&chat.tab.place)
            || chat.tab.chat.as_ref().is_some_and(|entity| {
                let c = entity.read(cx);
                c.queued(cx).iter().any(|text| contains(text))
                    || c.feed(cx).any(|(_, item)| match item {
                        kernel::session::Item::User(text) | kernel::session::Item::Text(text) => {
                            contains(text)
                        }
                        _ => false,
                    })
            });
        if matches {
            rows.push(Row {
                item: item.clone(),
                indices: vec![],
            });
        }
    }
    rows
}

fn history_session(cx: &App) -> Option<&str> {
    let search = cx.global::<Search>();
    search
        .chat_session
        .as_ref()
        .filter(|(scope, _)| {
            search.mode == Some(Mode::Session) && scope == Workspace::get(cx).scope().id()
        })
        .map(|(_, id)| id.as_str())
}

fn session_name<'a>(id: &str, w: &'a Workspace) -> &'a str {
    w.sessions()
        .iter()
        .find(|s| s.id == id)
        .map_or("Main checkouts", |s| &s.name)
}

fn chat_items(id: &str, cx: &App) -> Vec<Item> {
    let w = Workspace::get(cx);
    let owner = session_name(id, w);
    crate::chat::chats_of(w.scope().id(), id, cx)
        .into_iter()
        .map(|c| {
            let role = chat_role(&c);
            let title = c.topic(cx);
            let title = if title == "New chat" {
                c.tab.place.clone()
            } else {
                title.into()
            };
            Item::Chat(title, format!("{owner} · {role}"), std::rc::Rc::new(c))
        })
        .collect()
}

fn chat_role(c: &crate::chat::SessionChat) -> &'static str {
    if c.worker.is_some() {
        "Worker"
    } else if c.conductor {
        "Conductor"
    } else if c.past_only {
        "Earlier chat"
    } else {
        "Chat"
    }
}

fn mr_number(query: &str) -> Option<u64> {
    let digits = query.trim().strip_prefix(['!', '#'])?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().filter(|n| *n > 0)
}

fn new_session(name: &str, cx: &App) -> Vec<Row> {
    if name.is_empty() || Workspace::get(cx).id().is_none() {
        return vec![];
    }
    vec![Row {
        item: Item::NewSession {
            title: format!("New Session “{name}”"),
            name: name.to_owned(),
        },
        indices: vec![],
    }]
}

fn session_item(set: &detached_core::sessions::Workset) -> Item {
    if set.archived.is_some() {
        Item::Archived(set.id.clone(), set.name.clone())
    } else {
        Item::Session(set.id.clone(), set.name.clone())
    }
}

/// Shortens a checkout path for the picker row, dropping a trailing copy of `name`.
fn checkout_detail(name: &str, path: &str, home: Option<&Path>) -> String {
    let unix = std::path::MAIN_SEPARATOR == '/';
    let win = unix && path.contains('\\');
    let to_path = |s: &str| {
        if unix && s.contains('\\') {
            PathBuf::from(s.replace('\\', "/"))
        } else {
            PathBuf::from(s)
        }
    };
    let mut base = to_path(path);
    let name_path = to_path(name);
    let count = name_path.components().count();
    if count > 0
        && name_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && base.ends_with(&name_path)
    {
        let mut popped = base.clone();
        if (0..count).all(|_| popped.pop()) && !popped.as_os_str().is_empty() {
            base = popped;
        }
    }
    let mut display = base.to_string_lossy().into_owned();
    if win {
        display = display.replace('/', "\\");
        if matches!(display.as_bytes(), [d, b':'] if d.is_ascii_alphabetic()) {
            display.push('\\');
        }
    }
    crate::util::shorten_path(&display, home)
}

/// The name after the last `/` and the folder up to it, each with its share of the char `indices`.
fn split<'a>(path: &'a str, indices: &[usize]) -> [(&'a str, Vec<usize>); 2] {
    let at = path.rfind('/').map_or(0, |b| b + 1);
    let k = path[..at].chars().count();
    let name = indices.iter().filter(|&&i| i >= k).map(|i| i - k).collect();
    let dir = indices.iter().copied().filter(|&i| i < k).collect();
    [(&path[at..], name), (&path[..at], dir)]
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mode) = self.mode else {
            return div();
        };
        let t = theme(cx);
        let repo_scope = cx.global::<Search>().scope.clone();
        let rows = self.rows(window, cx);
        self.sel = resolve_sel(&rows, self.sel);
        let scoped = self.in_chat_history(cx);
        if scoped {
            self.restore_history_selection(&rows, window, cx);
            if let Some(page) = &self.history_page
                && let Some(row) = rows.get(self.sel)
            {
                return self.history_dialog(page, row, window, cx);
            }
        }
        let source = matches!(mode, Mode::File | Mode::Everywhere).then(|| {
            let active = if mode == Mode::Everywhere {
                RepoScope::All
            } else {
                repo_scope.clone()
            };
            let (repos, revision) = super::source(&active, cx);
            super::source_label(&repos, revision.as_deref(), cx)
        });
        let n = rows.len();
        let title = match &cx.global::<Search>().chat_session {
            Some((_, id)) if scoped => {
                format!("Chat history · {}", session_name(id, Workspace::get(cx)))
            }
            _ => mode.title().to_owned(),
        };
        let picker = (mode == Mode::File)
            .then(|| {
                let entity = cx.entity();
                repos::repo_picker(
                    "palette.repo",
                    &repo_scope,
                    true,
                    move |next, window, cx| {
                        cx.global_mut::<Search>().scope = next;
                        entity.update(cx, |this, cx| {
                            this.input.update(cx, |s, cx| s.focus(window, cx));
                        });
                    },
                    window,
                    cx,
                )
            })
            .flatten();
        let has_source = source.is_some();
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::MD)
            .pt(space::MD)
            .px(space::XL)
            .pb(space::XS)
            .child(
                div()
                    .map(|d| {
                        if has_source {
                            d.flex_none()
                        } else {
                            d.flex_1()
                        }
                    })
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            )
            .when_some(source, |d, source| {
                let tip = SharedString::from(source.clone());
                d.child(
                    div()
                        .id("palette.source")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .aria_label(source.clone())
                        .text_color(t.muted)
                        .text_size(text::small())
                        .tooltip(move |w, cx| {
                            let tip = tip.clone();
                            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                .build(w, cx)
                        })
                        .child(source),
                )
            })
            .children(picker);
        // `Input::h` sizes only multi-line inputs.
        let query = Styled::h(
            Input::new(&self.input).id("palette.query"),
            theme::search::palette_query(),
        )
        .px(space::LG)
        .text_size(text::title())
        .rounded(radius::FIELD)
        .bg(t.input);
        let mixed_history_roles = scoped.then(|| {
            let mut roles = rows.iter().filter_map(|row| match &row.item {
                Item::Chat(_, _, chat) => Some(chat_role(chat)),
                _ => None,
            });
            let first = roles.next();
            roles.any(|role| Some(role) != first)
        });
        let hint = rows.get(self.sel).and_then(|r| match r.item {
            Item::Action(_, Some(reason)) => Some(reason),
            Item::ExternalDoc(_) => Some("Enter to open · Alt+Enter to attach to chat"),
            _ => None,
        });
        let list = uniform_list(
            "palette.list",
            n,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        rows.get(i)
                            .map(|row| this.row(i, row, mixed_history_roles, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .test_support()
        .flex_initial()
        .h((theme::scale(ROW) * n as f32 + space::MD).min(px(420.)))
        .min_h_0()
        .px(space::MD)
        .pb(space::MD);
        let query_text = self.input.read(cx).value();
        let sections = self.sections(window, cx);
        let has_sections = sections.len() > 1;
        let sections_bar = has_sections.then(|| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(space::XS)
                .px(space::XL)
                .pb(space::SM)
                .children(sections.iter().enumerate().map(|(i, (title, items))| {
                    let active = i == self.section;
                    let count = hits(items, &query_text).len();
                    div()
                        .id(("palette.section", i))
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(*title)
                        .aria_selected(active)
                        .tab_index(0)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .px(space::MD)
                        .py(space::XS)
                        .rounded(radius::ITEM)
                        .text_size(text::small())
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .bg(if active { t.active_bg } else { t.card })
                        .text_color(if active { t.fg } else { t.muted })
                        .hover(|s| s.bg(t.hover).text_color(t.fg))
                        .on_hint_click(cx.listener(move |this, _, window, cx| {
                            this.section = i;
                            this.sel = 0;
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            this.search_ext_docs(cx);
                            this.input.update(cx, |s, cx| s.focus(window, cx));
                            cx.notify();
                        }))
                        .child(*title)
                        .child(
                            div()
                                .font_family(ui::theme::mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(count.to_string()),
                        )
                }))
        });
        let query_empty = query_text.trim().is_empty();
        let empty = match (mode, query_empty) {
            (Mode::Everywhere, true) => "Search files, branches and actions",
            (Mode::File | Mode::Recent, true) => "No recent files",
            (Mode::Session, _) if self.mr.as_ref().is_some_and(|mr| mr.matches.is_none()) => {
                "Looking up merge request…"
            }
            _ => "Nothing found",
        };
        let empty = div()
            .id("palette.empty")
            .test_support()
            .aria_label(empty)
            .flex()
            .items_center()
            .gap(space::MD)
            .px(space::XL)
            .pt(space::LG)
            .pb(space::XXL)
            .text_color(t.muted)
            .child(Icon::Search.size(theme::control::ICON))
            .child(empty);
        let key_ctx = if mode == Mode::Session && !scoped {
            "Palette SessionPalette"
        } else if has_sections {
            "Palette PaletteSections"
        } else {
            "Palette"
        };
        let dialog = div()
            .id("palette")
            .key_context(key_ctx)
            .when(mode == Mode::Session && !scoped, |d| {
                d.on_action(cx.listener(|this, _: &HandoverPlaces, window, cx| {
                    let query = this.input.read(cx).value().to_string();
                    let trigger = this.return_focus.take().and_then(|f| f.upgrade());
                    close(cx);
                    if let Some(trigger) = trigger {
                        window.focus(&trigger, cx);
                    }
                    crate::repos::open_places_sessions(query, window, cx);
                    cx.stop_propagation();
                }))
            })
            .on_action(cx.listener(|this, _: &PaletteMoveDown, w, cx| {
                this.step(1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PaletteMoveUp, w, cx| {
                this.step(-1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &NextSection, w, cx| {
                this.step_section(1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PrevSection, w, cx| {
                this.step_section(-1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &AttachExternalDoc, w, cx| {
                this.attach_selected_doc(w, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, jump: &actions::JumpRecent, w, cx| {
                this.choose(jump.0, w, cx);
                cx.stop_propagation();
            }))
            .on_modifiers_changed(cx.listener(
                |this, e: &gpui_kit::ModifiersChangedEvent, w, cx| {
                    if !e.modifiers.control && this.mode == Some(Mode::Tabs) {
                        this.choose(this.sel, w, cx);
                    }
                },
            ))
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .when(scoped, |d| {
                d.capture_key_down(cx.listener(
                    |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        let button = this.history_action_focus.is_focused(window);
                        if history::menu_key(event)
                            && let Some(key) =
                                this.history_selection.as_ref().map(|s| s.key.clone())
                        {
                            this.open_history_actions(&key, button, window, cx);
                        } else if event.keystroke.key == "tab"
                            && [Modifiers::default(), Modifiers::shift()]
                                .contains(&event.keystroke.modifiers)
                        {
                            if button || this.history_selection.is_none() {
                                this.input.update(cx, |s, cx| s.focus(window, cx));
                            } else {
                                window.focus(&this.history_action_focus, cx);
                            }
                        } else if event.keystroke.key == "escape" {
                            close(cx);
                        } else {
                            return;
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    },
                ))
            })
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                close(cx);
                cx.stop_propagation();
            }))
            .on_key_down(|e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    close(cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                let sel = resolve_sel(&this.rows(window, cx), this.sel);
                this.choose(sel, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, w, cx| {
                this.step(-1, w, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, w, cx| {
                this.step(1, w, cx);
                cx.stop_propagation();
            }))
            .child(head)
            .children(sections_bar)
            .child(
                div()
                    .flex_none()
                    .pt(space::XS)
                    .px(space::MD)
                    .pb(space::SM)
                    .child(query),
            )
            .map(|d| {
                if n == 0 {
                    d.child(empty)
                } else {
                    d.child(list)
                }
            })
            .when_some(hint, |d, hint| {
                d.child(
                    div()
                        .id("palette.hint")
                        .test_support()
                        .aria_label(hint)
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(theme::control::height())
                        .px(space::XL)
                        .border_t_1()
                        .border_color(t.line)
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(hint),
                        ),
                )
            });
        ui::modal(
            px(680.).min(window.viewport_size().width * 0.9),
            0.12,
            radius::PALETTE,
            |_, cx| close(cx),
            dialog,
            None,
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exact_mr_numbers() {
        assert_eq!(mr_number(" !123 "), Some(123));
        assert_eq!(mr_number("#123"), Some(123));
        for query in ["123", "!0", "#", "!+123", "#123 fix", "!１２３"] {
            assert_eq!(mr_number(query), None, "{query}");
        }
    }

    #[test]
    fn checkout_detail_strips_repeated_name_and_shortens_home() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(
            checkout_detail(
                "console/api",
                "/Users/me/dev/work/typescript/console/api",
                home,
            ),
            "~/dev/work/typescript"
        );
        assert_eq!(checkout_detail("detached", "/Users/me/detached", home), "~");
        assert_eq!(
            checkout_detail("console/api", "/Users/me/worktrees/console/api/feat", home),
            "~/worktrees/console/api/feat"
        );
        assert_eq!(
            checkout_detail("console/api", "/srv/work/console/api", None),
            "/srv/work"
        );
        assert_eq!(
            checkout_detail("console/api", r"C:\Users\me\dev\console\api", None),
            r"C:\Users\me\dev"
        );
        assert_eq!(
            checkout_detail("console/api", r"C:\console\api", None),
            r"C:\"
        );
        assert_eq!(
            checkout_detail("console/api", r"\\files\share\work\console\api", None),
            r"\\files\share\work"
        );
        assert_eq!(
            checkout_detail(
                "console/api",
                r"C:\Users\me\dev\console\api",
                Some(Path::new(r"C:\Users\me")),
            ),
            "~/dev"
        );
    }

    #[test]
    fn split_maps_char_indices_to_the_name_and_the_folder() {
        assert_eq!(
            split("src/comp-07.ts", &[0, 4, 5, 13]),
            [("comp-07.ts", vec![0, 1, 9]), ("src/", vec![0])]
        );
        assert_eq!(split("a.ts", &[0]), [("a.ts", vec![0]), ("", vec![])]);
        // Indices count chars, not bytes.
        assert_eq!(
            split("é/ü/ö.ts", &[0, 2, 4, 5]),
            [("ö.ts", vec![0, 1]), ("é/ü/", vec![0, 2])]
        );
    }
}
