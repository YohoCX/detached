//! One list over the window for missions, actions, files, branches and merge requests.

mod items;
mod render;
mod row;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::ext_docs::DocHit;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, FocusHandle, KeyBinding, Pixels, Point,
    Subscription, Task, UniformListScrollHandle, Window,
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
use crate::util::{Chosen, fuzzy};
use items::mr_number;
pub(super) use items::{GROUPS, action_group, action_icon};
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

    /// Tells it from the others, as the rows are made anew at each draw.
    fn key(&self, cx: &App) -> String {
        let id = match self {
            Item::File(l) => format!("{}\0{:?}\0{}", l.repo, l.rev, l.path),
            Item::Branch { repo, label, .. } => format!("{repo}\0{label}"),
            Item::Mr { repo, number, .. } => format!("{repo}\0{number}"),
            Item::Action(a, _) => a.id.into(),
            Item::DockApp { name: id, .. } | Item::Settings { id, .. } => (*id).into(),
            Item::Page { id, .. } => id.to_string(),
            Item::Tab(_, id) => format!("{id:?}"),
            Item::Recent(tab) => format!("{}\0{:?}", tab.session, tab.panel),
            Item::Chat(_, _, chat) => chat.key(cx),
            Item::Waiting(_, entry) => crate::waiting::key(entry),
            Item::ExternalDoc(hit) => format!("{}\0{}", hit.provider, hit.id),
            Item::Session(id, _)
            | Item::Archived(id, _)
            | Item::NewSession { name: id, .. }
            | Item::Checkout { path: id, .. }
            | Item::Group(id)
            | Item::ExternalDocError(id) => id.clone(),
        };
        format!("{:?}\0{id}", std::mem::discriminant(self))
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

/// The words last looked for in open chats, and by chat how far it was read and whether it has them.
type Said = (String, HashMap<EntityId, (Vec<Seen>, bool)>);
/// A session and the writes to its rows until they were read.
type Seen = (EntityId, u64);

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
    /// The row that is lit now.
    sel: usize,
    /// The row somebody lit; without one the first is.
    picked: Option<Chosen<String>>,
    /// Those that Switch tab goes through.
    tabs: Vec<Item>,
    return_focus: Option<FocusHandle>,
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
    mr: Option<MrSearch>,
    said: RefCell<Said>,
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
                    this.picked = None;
                    this.scroll = UniformListScrollHandle::new();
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
            actions::register(cx, "tabs.switcher", |w, cx| open_tabs(1, w, cx)),
            actions::register(cx, "tabs.switcherBack", |w, cx| open_tabs(-1, w, cx)),
        ];
        Palette {
            scope: Workspace::get(cx).scope().id().clone(),
            mode: None,
            input,
            sel: 0,
            picked: None,
            tabs: Vec::new(),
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
            mr: None,
            said: RefCell::default(),
            scroll: UniformListScrollHandle::new(),
            spot: Spot::default(),
            mouse: None,
            _subscriptions: subscriptions,
            _actions: actions,
        }
    }

    /// A new mode resets the selection, opening clears the query and the scroll; the query field
    /// keeps focus.
    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = mode(cx);
        if self.mode.is_none() && mode.is_some() {
            crate::window::sink(window, cx);
            self.return_focus = window.focused(cx);
            self.from_terminal = keymap::in_terminal(window, cx);
        } else if mode.is_none() {
            self.from_terminal = false;
            self.ext_docs_notified.clear();
        }
        let previous = self.mode;
        if mode != self.mode {
            // The words that found a command are not for what it opens.
            if matches!(self.mode, None | Some(Mode::Action))
                || matches!(
                    mode,
                    Some(Mode::Checkout(..) | Mode::Session | Mode::Tabs | Mode::Vcs)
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
            self.picked = None;
        }
        if previous.is_some() && mode.is_some() {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
        if mode == Some(Mode::Tabs) {
            if previous != mode {
                let (tabs, at) = crate::dock::tabs_at_hand(window, cx);
                let tabs = tabs.into_iter().map(|(id, title)| Item::Tab(title, id));
                self.tabs = tabs.collect();
                let rows = self.rows(window, cx);
                self.pick(at, &rows, cx);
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
            self.mr = None;
            self.picked = None;
        }
        let (repos, rev) = super::source(&repo_scope, cx);
        if matches!(
            self.mode,
            Some(Mode::File | Mode::Recent | Mode::Everywhere)
        ) {
            let only = (self.mode == Some(Mode::File)).then(|| repos.clone());
            let recent = nav::recent(cx);
            self.recent_load = Some(cx.spawn(async move |this, cx| {
                let recent = recent
                    .await
                    .into_iter()
                    .filter(|l| only.as_ref().is_none_or(|all| all.contains(&l.repo)))
                    .map(Item::File)
                    .collect();
                _ = this.update(cx, |this, cx| {
                    this.recent = recent;
                    cx.notify();
                });
            }));
        }
        let w = Workspace::get(cx);
        let placeholder = match (self.mode, repos.as_slice()) {
            (Some(Mode::File), [repo]) => {
                format!("Files in {}", at_rev(w.name_of(repo), rev.as_deref()))
            }
            (Some(Mode::File), _) if repo_scope.is_workspace() => "Files in all repos".into(),
            (Some(Mode::File), _) => format!("Files in {}", w.session_name()),
            (Some(Mode::Recent), _) => "Recent files".into(),
            (Some(Mode::Everywhere), _) => format!("Search in {}", w.session_name()),
            (Some(Mode::Action), _) => "Find an action".into(),
            (Some(Mode::Vcs), _) => "Find a git action".into(),
            (Some(Mode::Session), _) => "Go to a mission, chat, tab or !123".into(),
            (Some(Mode::Tabs), _) => "Switch to a tab".into(),
            (Some(Mode::Checkout(title, _)), _) => (*title).into(),
            (None, _) => String::new(),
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
            self.picked = None;
        }
        self.asked = ask.clone();
        self.seq += 1;
        let seq = self.seq;
        self.file_load = None;
        let Some((query, repos, rev, limit)) = ask else {
            self.files.clear();
            return;
        };
        // Until the answer comes, only what fits the new words stays.
        let had: Vec<_> = self.files.iter().map(|row| row.item.clone()).collect();
        self.files = hits(&had, &query);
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
        self.ext_docs.clear();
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

    fn attach_doc(&mut self, hit: DocHit, window: &mut Window, cx: &mut Context<Self>) {
        if Workspace::get(cx).scope().id() != &self.scope {
            return;
        }
        self.restore_focus(window, cx);
        let scope = Workspace::get(cx).scope().clone();
        close(cx);
        crate::plugins::attach_ext_doc_hit(scope, hit, window, cx);
    }

    fn attach_selected_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let sel = self.lit(&rows, cx);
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
                        cx.notify();
                    }
                });
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::items::mr_number;
    use super::row::{checkout_detail, split};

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
                "catalog/api",
                "/Users/me/dev/code/javascript/catalog/api",
                home,
            ),
            "~/dev/code/javascript"
        );
        assert_eq!(checkout_detail("detached", "/Users/me/detached", home), "~");
        assert_eq!(
            checkout_detail("catalog/api", "/Users/me/worktrees/catalog/api/feat", home),
            "~/worktrees/catalog/api/feat"
        );
        assert_eq!(
            checkout_detail("catalog/api", "/srv/work/catalog/api", None),
            "/srv/work"
        );
        assert_eq!(
            checkout_detail("catalog/api", r"C:\Users\me\dev\catalog\api", None),
            r"C:\Users\me\dev"
        );
        assert_eq!(
            checkout_detail("catalog/api", r"C:\catalog\api", None),
            r"C:\"
        );
        assert_eq!(
            checkout_detail("catalog/api", r"\\files\share\work\catalog\api", None),
            r"\\files\share\work"
        );
        assert_eq!(
            checkout_detail(
                "catalog/api",
                r"C:\Users\me\dev\catalog\api",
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
