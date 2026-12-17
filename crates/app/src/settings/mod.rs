//! The Settings layer: a modal over the window with App, Workspace, and Projects scopes.

mod agents;
mod api;
mod cli;
mod env;
mod project;
mod remote;
mod sharing;
mod skills;
mod updates;
mod workspace;
mod worktrees;

pub(super) const PROJECT_PAGE: &str = "project";

use std::collections::{HashMap, HashSet};

use kernel::calls::{Scope, ScopeId};
use kernel::workspace::Workspace;

pub use api::*;
pub use remote::open_network_check as open_remote_network_check;

use gpui_kit::base::{FocusTrapElement, POPUP_PRIORITY, TestSupportExt};
use gpui_kit::component::input::{
    Enter as InputEnter, Escape as InputEscape, InputEvent, InputState, MoveDown as InputMoveDown,
    MoveUp as InputMoveUp,
};
use gpui_kit::{
    AnyView, App, AppContext, ClickEvent, Context, DismissEvent, Entity, EntityId, EventEmitter,
    FocusHandle, Focusable, FontWeight, Global, InteractiveElement, IntoElement, KeyBinding,
    KeyDownEvent, ParentElement, Pixels, Point, Render, Role, ScrollHandle,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowId, anchored, deferred, div,
    point, prelude::FluentBuilder, px,
};

gpui_kit::actions!(settings_nav, [NextPage, PrevPage, FocusFilter]);

use crate::actions::Registration;
use crate::{keymap, shell};
use ui::key_hints::HintClick;
use ui::{self, Edge, Icon, page, radius, text, theme};

#[derive(Clone)]
struct Page {
    id: &'static str,
    title: &'static str,
    group: Group,
    view: View,
}

/// The pages in the order they were registered.
#[derive(Default)]
struct Pages(Vec<Page>);

impl Global for Pages {}

/// Asks for the layer at a page, opening it if needed.
struct Open(&'static str, Option<WindowId>, Option<OpenTarget>);

enum OpenTarget {
    Repo(String),
    KeepRepo,
    Agent {
        scope: Scope,
        provider: &'static str,
    },
    SharingCheck(sharing::CheckLink),
    SharedSkill(sharing::ItemFocus),
}

pub(crate) fn open_sharing_check(repo: String, cx: &mut App) {
    let window = shell::main_window(cx).map(|w| w.window_id());
    let scope = Workspace::get(cx).scope().id().clone();
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        let target = OpenTarget::SharingCheck(sharing::CheckLink { scope, repo });
        o.0.clone()
            .update(cx, |_, cx| cx.emit(Open("sharing", window, Some(target))));
    }
}

struct Close(Option<WindowId>);

struct Opener;

impl EventEmitter<Open> for Opener {}

impl EventEmitter<Close> for Opener {}

#[derive(Default)]
struct OpenWindows(HashSet<WindowId>);

impl Global for OpenWindows {}

pub(crate) fn is_open(window: &Window, cx: &App) -> bool {
    cx.try_global::<OpenWindows>()
        .is_some_and(|w| w.0.contains(&window.window_handle().window_id()))
}

struct GlobalOpener(Entity<Opener>);

impl Global for GlobalOpener {}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum RepoTarget {
    Closed,
    Unpinned,
    Pinned(String),
}

pub(super) struct PinnedRepo {
    pub(super) target: RepoTarget,
    pub(super) active_pages: HashSet<EntityId>,
}

struct GlobalPinnedRepo(Entity<PinnedRepo>);

impl Global for GlobalPinnedRepo {}

fn current_repo_target(cx: &App) -> Option<RepoTarget> {
    Some(
        cx.try_global::<GlobalPinnedRepo>()?
            .0
            .read(cx)
            .target
            .clone(),
    )
}

fn set_repo_target(target: RepoTarget, cx: &mut App) {
    if let Some(p) = cx.try_global::<GlobalPinnedRepo>().map(|p| p.0.clone()) {
        p.update(cx, |p, cx| {
            if p.target != target {
                p.target = target;
                cx.notify();
            }
        });
    }
}

fn set_active_pages(pages: HashSet<EntityId>, cx: &mut App) {
    if let Some(p) = cx.try_global::<GlobalPinnedRepo>().map(|p| p.0.clone()) {
        p.update(cx, |p, _| p.active_pages = pages);
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    const NAV: &str = "Settings && !Input && !DrawnMenu && !SettingsBody";
    cx.bind_keys([
        KeyBinding::new("j", NextPage, Some(NAV)),
        KeyBinding::new("k", PrevPage, Some(NAV)),
        KeyBinding::new("down", NextPage, Some(NAV)),
        KeyBinding::new("up", PrevPage, Some(NAV)),
        KeyBinding::new("ctrl-n", NextPage, Some(NAV)),
        KeyBinding::new("ctrl-p", PrevPage, Some(NAV)),
        KeyBinding::new("ctrl-n", NextPage, Some("SettingsFilter > Input")),
        KeyBinding::new("ctrl-p", PrevPage, Some("SettingsFilter > Input")),
        KeyBinding::new("/", FocusFilter, Some(NAV)),
    ]);
    let opener = cx.new(|_| Opener);
    cx.set_global(GlobalOpener(opener));
    let pinned = cx.new(|_| PinnedRepo {
        target: RepoTarget::Closed,
        active_pages: HashSet::new(),
    });
    cx.set_global(GlobalPinnedRepo(pinned));
    shell::overlay(cx, layer);
    register_page(
        cx,
        "appearance",
        "Appearance",
        Group::App,
        crate::appearance::page,
    );
    register_page(cx, "keymap", "Keymap", Group::App, keymap::page);
    register_page(cx, "updates", "Updates", Group::App, updates::page);
    register_page(cx, "agents", "Agents", Group::App, agents::page);
    register_page(cx, "remote", "Remote", Group::App, remote::page);
    register_page(cx, "cli", "Command line", Group::App, cli::page);
    register_page(cx, "env", "Env profiles", Group::App, env::page);
    register_page(
        cx,
        "workspace",
        "Workspace settings",
        Group::Workspace,
        workspace::page,
    );
    register_page(cx, "sharing", "Sharing", Group::Repo, sharing::page);
    register_page(cx, "skills", "Skills", Group::Repo, skills::page);
    register_page(cx, "worktrees", "Worktrees", Group::Repo, worktrees::page);
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "settings",
            since: "0.9.0",
            welcome: true,
            order: 110,
            title: "Settings",
            steps: vec![crate::tour::Step {
                target: "rail.settings",
                title: "Settings & Help",
                body: "Configure themes, keymaps, agents, remote hosts, and restart tours anytime from Help.",
                chord: Some(crate::tour::Chord::Action("app.settings")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "antigravity-usage",
            since: "0.9.3",
            welcome: false,
            order: 60,
            title: "Antigravity (Gemini) usage",
            steps: vec![
                crate::tour::Step {
                    target: "rail.quota",
                    title: "Antigravity (Gemini) usage",
                    body: "When Antigravity is enabled and signed in, your Gemini 5-hour, weekly, or per-model quota meters appear here in the sidebar alongside Claude.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_overview(w, cx);
                        shell::preview_side(shell::Side::Sessions, true, w, cx);
                    }),
                },
                crate::tour::Step {
                    target: "agents.antigravity.name",
                    title: "Enable Antigravity",
                    body: "Turn on Antigravity and sign in to agy here so Detached reads your Gemini usage limits in the sidebar and chat bar.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        shell::close_overlay(w, cx);
                        let scope = Workspace::get(cx).scope().clone();
                        open_agent(scope, "antigravity", w, cx);
                    }),
                },
            ],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "project-settings",
            since: "0.9.4",
            welcome: false,
            order: 30,
            title: "Project and workspace settings",
            steps: vec![
                crate::tour::Step {
                    target: "settings.nav.workspace",
                    title: "One workspace page",
                    body: "Workspace settings gathers repositories, knowledge base repos, and defaults for the current workspace in one page.",
                    chord: Some(crate::tour::Chord::Action("app.settings")),
                    prepare: Some(|w, cx| crate::tour::prepare_settings("workspace", w, cx)),
                },
                crate::tour::Step {
                    target: "settings.nav.filter",
                    title: "Projects in Settings",
                    body: "Each repository appears under Projects in the sidebar. Filter here by page or repository name, or run \"Project Settings…\" from Find Action.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("project", w, cx)),
                },
                crate::tour::Step {
                    target: "project.overview",
                    title: "Everything for one project",
                    body: "Accounts, worktrees, env profiles, processes, hidden files, skills, and sharing live together on the project page, with a Changed badge on sections that differ from defaults.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("project", w, cx)),
                },
            ],
        },
    );
    let mut regs = crate::appearance::register(cx);
    regs.push(crate::actions::register_when(
        cx,
        "settings.project",
        "Project Settings…",
        crate::actions::Group::View,
        |cx| {
            crate::dock::active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty()
        },
        |w, cx| {
            ui::overlay::close(w, cx);
            crate::dock::with_active_repo(
                "Choose project for settings",
                |repo, _, cx| open_project(cx, repo),
                w,
                cx,
            );
        },
    ));
    regs
}

/// Holds the dialog while it is open; it takes no room.
fn layer(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let id = window.window_handle().window_id();
        let opener = cx.global::<GlobalOpener>().0.clone();
        let _open = cx.subscribe_in(
            &opener,
            window,
            move |host: &mut Host, _, e: &Open, window, cx| host.open(e, window, cx),
        );
        let _close = cx.subscribe_in(
            &opener,
            window,
            move |host: &mut Host, _, e: &Close, window, cx| {
                if e.0.is_none_or(|target| target == id) {
                    let focus = host.dialog.as_ref().and_then(|(dialog, _)| {
                        let dialog = dialog.read(cx);
                        dialog
                            .focus
                            .contains_focused(window, cx)
                            .then(|| dialog.return_focus.clone())
                            .flatten()
                    });
                    if let Some(focus) = focus {
                        focus.focus(window, cx);
                    }
                    host.close(cx);
                }
            },
        );
        Host {
            window: id,
            dialog: None,
            drafts: HashMap::new(),
            _open,
            _close,
        }
    })
    .into()
}

type DraftContext = (ScopeId, Option<String>);
type AgentPageKey = (ScopeId, &'static str);

#[derive(Default)]
struct Drafts {
    pages: HashMap<&'static str, AnyView>,
    agents: HashMap<AgentPageKey, AnyView>,
}

struct Host {
    window: WindowId,
    drafts: HashMap<DraftContext, Drafts>,
    dialog: Option<(Entity<Dialog>, Subscription)>,
    _open: Subscription,
    _close: Subscription,
}

impl Host {
    fn open(&mut self, e: &Open, window: &mut Window, cx: &mut Context<Self>) {
        if e.1.is_some_and(|target| target != self.window) {
            return;
        }
        let keep_repo = matches!(
            e.2,
            Some(OpenTarget::KeepRepo | OpenTarget::Agent { .. } | OpenTarget::SharedSkill(_))
        );
        if let Some((dialog, _)) = &self.dialog
            && keep_repo
        {
            return dialog.update(cx, |d, cx| d.open(e, window, cx));
        }
        let target = match &e.2 {
            Some(OpenTarget::Repo(repo)) => RepoTarget::Pinned(repo.clone()),
            Some(OpenTarget::SharingCheck(check)) => RepoTarget::Pinned(check.repo.clone()),
            _ => match crate::dock::active_repo(cx) {
                Some(repo) if Some(repo.as_str()) != Workspace::get(cx).session_current() => {
                    RepoTarget::Pinned(repo)
                }
                _ => RepoTarget::Unpinned,
            },
        };
        let key_repo = match &target {
            RepoTarget::Pinned(repo) => Some(repo.clone()),
            _ => crate::dock::active_repo(cx),
        };
        let key = (Workspace::get(cx).scope().id().clone(), key_repo);
        if let Some((dialog, _)) = &self.dialog
            && dialog.read(cx).context == key
            && current_repo_target(cx).as_ref() == Some(&target)
        {
            return dialog.update(cx, |d, cx| d.open(e, window, cx));
        }
        let return_focus = self.save_open(cx).or_else(|| window.focused(cx));
        set_active_pages(HashSet::new(), cx);
        set_repo_target(target, cx);
        let drafts = self.drafts.remove(&key).unwrap_or_default();
        let dialog = cx.new(|cx| Dialog::new(e.0, key, drafts, return_focus, window, cx));
        set_active_pages(dialog.read(cx).page_ids(cx), cx);
        dialog.update(cx, |d, cx| d.open(e, window, cx));
        let closed = cx.subscribe_in(
            &dialog,
            window,
            |host: &mut Host, dialog, _: &DismissEvent, window, cx| {
                if let Some(focus) = dialog.read(cx).return_focus.clone() {
                    focus.focus(window, cx);
                }
                host.close(cx);
            },
        );
        self.dialog = Some((dialog, closed));
        cx.default_global::<OpenWindows>().0.insert(self.window);
        cx.notify();
    }

    fn save_open(&mut self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let (dialog, _) = self.dialog.take()?;
        let (context, pages, agents, sharing, return_focus) = {
            let dialog = dialog.read(cx);
            let pages = dialog
                .pages
                .iter()
                .filter(|(p, _)| {
                    matches!(
                        p.id,
                        "accounts" | "git" | "chat" | "agents" | "env" | "files" | "sharing"
                    )
                })
                .map(|(p, view)| (p.id, view.clone()))
                .collect();
            (
                dialog.context.clone(),
                pages,
                dialog.agent_pages.clone(),
                dialog.sharing(),
                dialog.return_focus.clone(),
            )
        };
        self.drafts.insert(context, Drafts { pages, agents });
        if let Some(sharing) = sharing {
            sharing.update(cx, |p, cx| p.clear_check(cx));
        }
        return_focus
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            set_active_pages(HashSet::new(), cx);
            set_repo_target(RepoTarget::Closed, cx);
            self.save_open(cx);
            cx.default_global::<OpenWindows>().0.remove(&self.window);
            cx.notify();
        }
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .children(self.dialog.as_ref().map(|d| d.0.clone()))
    }
}

#[derive(Clone, PartialEq, Eq)]
enum NavTarget {
    Page(&'static str),
    Project(String),
}

struct Dialog {
    context: DraftContext,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    filter: Entity<InputState>,
    scroll: ScrollHandle,
    offsets: HashMap<&'static str, Point<Pixels>>,
    page: &'static str,
    /// By group, each page's view made when the dialog opened.
    pages: Vec<(Page, AnyView)>,
    project: Entity<project::Page>,
    agent_pages: HashMap<AgentPageKey, AnyView>,
    agent_target: Option<AgentPageKey>,
    _filter: Subscription,
    _workspace: Subscription,
}

impl EventEmitter<DismissEvent> for Dialog {}

impl Dialog {
    fn new(
        id: &'static str,
        context: DraftContext,
        mut drafts: Drafts,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter pages & projects…"));
        let _filter = cx.subscribe(&filter, |this: &mut Self, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let visible = this.visible_nav(cx);
                let cur = this.selected_nav(cx);
                if cur.as_ref().is_none_or(|c| !visible.contains(c))
                    && let Some(first) = visible.first().cloned()
                {
                    this.select_nav(first, cx);
                } else {
                    cx.notify();
                }
            }
        });
        let mut pages = cx.default_global::<Pages>().0.clone();
        pages.sort_by_key(|p| p.group);
        let pages: Vec<_> = pages
            .into_iter()
            .map(|p| {
                let view = drafts
                    .pages
                    .remove(p.id)
                    .unwrap_or_else(|| (p.view)(window, cx));
                (p, view)
            })
            .collect();
        let view_of = |id: &str| {
            pages
                .iter()
                .find(|(p, _)| p.id == id)
                .map(|(_, v)| v.clone())
        };
        let embedded = project::Embedded {
            repository: view_of("repository"),
            worktrees: view_of("worktrees"),
            env: env::project_page(window, cx),
            files: view_of("files"),
            skills: view_of("skills"),
            sharing: view_of("sharing"),
        };
        let project = cx.new(|cx| project::Page::new(embedded, cx));
        let known = pages.iter().find(|p| p.0.id == id);
        let initial_page = if id == PROJECT_PAGE {
            PROJECT_PAGE
        } else {
            known.or(pages.first()).map_or(id, |p| p.0.id)
        };
        let _workspace = Workspace::observe(cx, |_, cx| cx.notify());
        Dialog {
            context,
            focus,
            return_focus,
            filter,
            scroll: ScrollHandle::new(),
            offsets: HashMap::new(),
            page: initial_page,
            pages,
            project,
            agent_pages: drafts.agents,
            agent_target: None,
            _filter,
            _workspace,
        }
    }

    fn projects(&self, cx: &App) -> Vec<detached_core::types::RepoInfo> {
        Workspace::get(cx)
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .cloned()
            .collect()
    }

    fn is_repo_page(&self, id: &str) -> bool {
        self.pages
            .iter()
            .any(|(p, _)| p.id == id && p.group == Group::Repo)
    }

    fn active_project(&self, cx: &App) -> Option<String> {
        Some(project_of(target_repo(cx)?, cx))
    }

    fn selected_nav(&self, cx: &App) -> Option<NavTarget> {
        if self.page == PROJECT_PAGE {
            self.active_project(cx).map(NavTarget::Project)
        } else {
            Some(NavTarget::Page(self.page))
        }
    }

    fn visible_nav(&self, cx: &App) -> Vec<NavTarget> {
        let query = self.filter.read(cx).value();
        let query = query.trim();
        let nav_pages: Vec<_> = self
            .pages
            .iter()
            .filter(|(p, _)| p.group != Group::Repo)
            .collect();
        let projects = self.projects(cx);
        if query.is_empty() {
            return nav_pages
                .into_iter()
                .map(|(p, _)| NavTarget::Page(p.id))
                .chain(projects.into_iter().map(|r| NavTarget::Project(r.path)))
                .collect();
        }
        let matched_pages: HashSet<&'static str> =
            ui::fuzzy::filter(&nav_pages, query, |(p, _)| p.title)
                .into_iter()
                .map(|hit| hit.item.0.id)
                .collect();
        let matched_projects: HashSet<String> =
            ui::fuzzy::filter(&projects, query, |r| r.name.as_str())
                .into_iter()
                .map(|hit| hit.item.path.clone())
                .collect();
        nav_pages
            .into_iter()
            .filter(|(p, _)| matched_pages.contains(p.id))
            .map(|(p, _)| NavTarget::Page(p.id))
            .chain(
                projects
                    .into_iter()
                    .filter(|r| matched_projects.contains(&r.path))
                    .map(|r| NavTarget::Project(r.path)),
            )
            .collect()
    }

    fn select_nav(&mut self, target: NavTarget, cx: &mut Context<Self>) {
        match target {
            NavTarget::Page(id) => self.show(id, cx),
            NavTarget::Project(repo) => self.select_project(repo, None, cx),
        }
    }

    fn select_project(
        &mut self,
        repo: String,
        focus_section: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.offsets.insert(self.page, self.scroll.offset());
        self.context.1 = Some(repo.clone());
        set_repo_target(RepoTarget::Pinned(repo), cx);
        self.page = PROJECT_PAGE;
        self.project
            .update(cx, |p, cx| p.set_focus_section(focus_section, cx));
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn step_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let visible = self.visible_nav(cx);
        if visible.is_empty() {
            return;
        }
        let cur = self
            .selected_nav(cx)
            .and_then(|c| visible.iter().position(|t| *t == c))
            .unwrap_or(0);
        let next = cur
            .saturating_add_signed(delta)
            .min(visible.len().saturating_sub(1));
        self.select_nav(visible[next].clone(), cx);
    }

    fn filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    fn show(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id != self.page && self.pages.iter().any(|p| p.0.id == id) {
            self.offsets.insert(self.page, self.scroll.offset());
            self.page = id;
            self.scroll
                .set_offset(self.offsets.get(id).copied().unwrap_or_default());
            cx.notify();
        }
    }

    fn page_ids(&self, cx: &App) -> HashSet<EntityId> {
        let mut ids: HashSet<_> = self.pages.iter().map(|(_, v)| v.entity_id()).collect();
        ids.insert(self.project.entity_id());
        ids.insert(self.project.read(cx).env_entity_id());
        ids
    }

    fn sharing(&self) -> Option<Entity<sharing::Page>> {
        let (_, view) = self.pages.iter().find(|(p, _)| p.id == "sharing")?;
        view.clone().downcast().ok()
    }

    fn open(&mut self, request: &Open, window: &mut Window, cx: &mut Context<Self>) {
        if request.0 == PROJECT_PAGE {
            let repo = self
                .active_project(cx)
                .or_else(|| self.projects(cx).first().map(|r| r.path.clone()));
            if let Some(repo) = repo {
                self.select_project(repo, None, cx);
            } else {
                self.page = PROJECT_PAGE;
                self.project
                    .update(cx, |p, cx| p.set_focus_section(None, cx));
            }
        } else if self.is_repo_page(request.0) {
            if let Some(repo) = target_repo(cx) {
                self.offsets.insert(self.page, self.scroll.offset());
                self.context.1 = Some(repo);
                self.page = PROJECT_PAGE;
                self.project
                    .update(cx, |p, cx| p.set_focus_section(Some(request.0), cx));
                self.scroll.set_offset(point(px(0.), px(0.)));
            } else {
                self.show(request.0, cx);
            }
        } else {
            self.show(request.0, cx);
        }
        match &request.2 {
            Some(OpenTarget::Agent { scope, provider }) => {
                let key = (scope.id().clone(), *provider);
                self.agent_pages.entry(key.clone()).or_insert_with(|| {
                    agents::provider_page(scope.clone(), Some(*provider), window, cx)
                });
                self.agent_target = Some(key);
            }
            Some(OpenTarget::SharingCheck(check)) => {
                if let Some(page) = self.sharing() {
                    page.update(cx, |p, cx| p.focus_check(check.clone(), cx));
                }
            }
            Some(OpenTarget::SharedSkill(item)) => {
                if let Some(page) = self.sharing() {
                    page.update(cx, |p, cx| p.focus_item(item.clone(), cx));
                }
            }
            Some(OpenTarget::Repo(_) | OpenTarget::KeepRepo) | None if request.0 == "agents" => {
                self.agent_target = None
            }
            Some(OpenTarget::Repo(_) | OpenTarget::KeepRepo) | None => {}
        }
        if request.2.is_some() && !matches!(request.2, Some(OpenTarget::KeepRepo)) {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    fn nav(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let visible = self.visible_nav(cx);
        let visible_pages: HashSet<&'static str> = visible
            .iter()
            .filter_map(|t| match t {
                NavTarget::Page(id) => Some(*id),
                NavTarget::Project(_) => None,
            })
            .collect();
        let visible_projects: HashSet<&str> = visible
            .iter()
            .filter_map(|t| match t {
                NavTarget::Project(path) => Some(path.as_str()),
                NavTarget::Page(_) => None,
            })
            .collect();
        let header = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(ui::space::SM)
            .pt(ui::space::XL)
            .px(ui::space::MD)
            .pb(ui::space::SM)
            .child(
                div()
                    .px(ui::space::MD)
                    .text_size(text::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .child(
                div()
                    .relative()
                    .key_context("SettingsFilter")
                    .px(ui::space::XS)
                    .child(ui::input(&self.filter, cx).id("settings.nav.filter"))
                    .child(ui::anchor("settings.nav.filter")),
            );
        let mut nav = div()
            .id("settings.nav")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(ui::space::XXS)
            .pb(ui::space::XL)
            .px(ui::space::MD);
        let mut group = None;
        for (p, _) in &self.pages {
            if p.group == Group::Repo || !visible_pages.contains(p.id) {
                continue;
            }
            if group != Some(p.group) {
                let title = p.group.title();
                let id = ("settings.group", p.group as usize);
                let top = if group.is_some() {
                    ui::space::LG
                } else {
                    ui::space::XS
                };
                group = Some(p.group);
                nav = nav.child(
                    page::heading(title, cx)
                        .id(id)
                        .test_support()
                        .aria_label(title)
                        .pt(top)
                        .pb(ui::space::XS)
                        .px(ui::space::MD),
                );
            }
            let (id, title, on) = (p.id, p.title, self.page == p.id);
            nav = nav.child(
                ui::row(format!("settings.nav.{id}"), on, cx)
                    .test_support()
                    .flex_none()
                    .h(ui::theme::control::height())
                    .tab_index(0)
                    .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                    .role(Role::Tab)
                    .aria_label(title)
                    .aria_selected(on)
                    .when(on, |r| r.font_weight(FontWeight::SEMIBOLD))
                    .when(id == "workspace", |r| {
                        r.relative().child(ui::anchor("settings.nav.workspace"))
                    })
                    .on_hint_click(cx.listener(move |this, _, _, cx| this.show(id, cx)))
                    .child(title),
            );
        }
        let projects = self.projects(cx);
        let active_project = (self.page == PROJECT_PAGE)
            .then(|| self.active_project(cx))
            .flatten();
        let shown_projects: Vec<_> = projects
            .iter()
            .enumerate()
            .filter(|(_, r)| visible_projects.contains(r.path.as_str()))
            .collect();
        if !shown_projects.is_empty() {
            let top = if group.is_some() {
                ui::space::LG
            } else {
                ui::space::XS
            };
            nav = nav.child(
                page::heading("Projects", cx)
                    .id(("settings.group", Group::Repo as usize))
                    .test_support()
                    .aria_label("Projects")
                    .pt(top)
                    .pb(ui::space::XS)
                    .px(ui::space::MD),
            );
            for (i, repo) in shown_projects {
                let path = repo.path.clone();
                let on = active_project.as_deref() == Some(repo.path.as_str());
                nav = nav.child(
                    ui::row(("settings.nav.project", i), on, cx)
                        .test_support()
                        .flex_none()
                        .h(ui::theme::control::height())
                        .tab_index(0)
                        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                        .role(Role::Tab)
                        .aria_label(repo.name.clone())
                        .aria_description(repo.path.clone())
                        .aria_selected(on)
                        .when(on, |r| r.font_weight(FontWeight::SEMIBOLD))
                        .on_hint_click(cx.listener(move |this, _, _, cx| {
                            this.select_project(path.clone(), None, cx);
                        }))
                        .when(repo.read_only, |r| {
                            r.child(
                                div()
                                    .flex_none()
                                    .text_color(t.muted)
                                    .child(Icon::Book.size(ui::theme::control::SMALL_ICON)),
                            )
                        })
                        .child(div().min_w_0().truncate().child(repo.name.clone())),
                );
            }
        }
        if visible.is_empty() {
            nav = nav.child(
                div()
                    .px(ui::space::MD)
                    .py(ui::space::SM)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("No matching pages or projects"),
            );
        }
        ui::pane("settings.nav", Edge::Right, 200., 160., 320.)
            .named("Settings navigation divider")
            .bg(t.header_bg)
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .child(header)
                    .child(nav),
            )
    }
}

fn dismiss(cx: &Context<Dialog>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
    let this = cx.weak_entity();
    move |_, _, cx| {
        this.update(cx, |_, cx| cx.emit(DismissEvent)).ok();
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let vp = window.viewport_size();
        let w = px(980.).min(vp.width * 0.92);
        let shown: Option<AnyView> = if self.page == PROJECT_PAGE {
            Some(self.project.clone().into())
        } else {
            self.agent_target
                .as_ref()
                .filter(|_| self.page == "agents")
                .and_then(|key| self.agent_pages.get(key))
                .or_else(|| {
                    self.pages
                        .iter()
                        .find(|(p, _)| p.id == self.page)
                        .map(|(_, view)| view)
                })
                .cloned()
        };
        let page = div()
            .id("settings.body")
            .test_support()
            .key_context("SettingsBody")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .size_full()
            .p(ui::space::XL)
            .pr(ui::space::XXL)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .max_w(ui::theme::settings::CONTENT_MAX)
                    .children(shown),
            );
        let close = ui::titled(ui::icon_button("settings.close", Icon::Close, cx), "Close")
            .test_support()
            .absolute()
            .top(px(14.))
            .right(px(14.))
            .on_hint_click(dismiss(cx));
        let content = div().relative().flex_1().min_w_0().child(page).child(close);
        let scrim = div()
            .id("settings.scrim")
            .test_support()
            .absolute()
            .size_full()
            .occlude()
            .bg(t.scrim)
            .on_click(dismiss(cx));
        let dialog = ui::glass(div(), cx)
            .id("settings")
            .test_support()
            .key_context("Settings")
            .track_focus(&self.focus)
            .tab_group()
            .role(Role::Dialog)
            .aria_label("Settings")
            .w(w)
            .h(vp.height * 0.84)
            .bg(t.panel_bg)
            .flex()
            .overflow_hidden()
            .rounded(radius::DIALOG)
            .occlude()
            .on_action(cx.listener(|this, _: &NextPage, _, cx| {
                this.step_page(1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PrevPage, _, cx| {
                this.step_page(-1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                this.filter.update(cx, |f, cx| f.focus(window, cx));
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveDown, window, cx| {
                if this.filter_focused(window, cx) {
                    this.step_page(1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveUp, window, cx| {
                if this.filter_focused(window, cx) {
                    this.step_page(-1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputEnter, window, cx| {
                if this.filter_focused(window, cx) {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputEscape, window, cx| {
                if this.filter_focused(window, cx) {
                    cx.emit(DismissEvent);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && this.filter_focused(window, cx)
                    && this.filter.read(cx).value().is_empty()
                {
                    window.focus(&this.focus, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                }
            }))
            .child(self.nav(window, cx))
            .child(content);
        let dialog = div()
            .absolute()
            .top(vp.height * 0.08)
            .left((vp.width - w) / 2.)
            .child(div().child(dialog).focus_trap("settings.trap", &self.focus));
        let all = div().w(vp.width).h(vp.height).child(scrim).child(dialog);
        // After the top bar's popups at their priority; its own selects nest, so they draw over it.
        deferred(anchored().position(point(px(0.), px(0.))).child(all))
            .with_priority(POPUP_PRIORITY)
    }
}
