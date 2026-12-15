//! The Settings layer: a modal over the window with the pages features register, listed by group.

mod agents;
mod api;
mod cli;
mod env;
mod remote;
mod sharing;
mod skills;
mod updates;
mod worktrees;

use std::collections::{HashMap, HashSet};

use kernel::calls::{Scope, ScopeId};
use kernel::workspace::Workspace;

pub use api::*;
pub use remote::open_network_check as open_remote_network_check;

use gpui_kit::base::{POPUP_PRIORITY, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, ClickEvent, Context, DismissEvent, Entity, EntityId, EventEmitter,
    FocusHandle, FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Point, Render, Role, ScrollHandle, StatefulInteractiveElement, Styled, Subscription,
    Window, WindowId, anchored, deferred, div, point, prelude::FluentBuilder, px,
};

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
    register_page(cx, "sharing", "Sharing", Group::Repo, sharing::page);
    register_page(cx, "skills", "Skills", Group::Repo, skills::page);
    register_page(cx, "worktrees", "Worktrees", Group::Repo, worktrees::page);
    crate::appearance::register(cx)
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
        set_active_pages(dialog.read(cx).page_ids(), cx);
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

struct Dialog {
    context: DraftContext,
    repo_scope: ui::RepoScope,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    offsets: HashMap<&'static str, Point<Pixels>>,
    page: &'static str,
    /// By group, each page's view made when the dialog opened.
    pages: Vec<(Page, AnyView)>,
    agent_pages: HashMap<AgentPageKey, AnyView>,
    agent_target: Option<AgentPageKey>,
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
        let known = pages.iter().find(|p| p.0.id == id);
        let repo_scope = match current_repo_target(cx) {
            Some(RepoTarget::Pinned(repo)) => ui::RepoScope::Pinned(repo),
            _ => ui::RepoScope::Follow,
        };
        let _workspace = Workspace::observe(cx, |_, cx| cx.notify());
        Dialog {
            context,
            repo_scope,
            focus,
            return_focus,
            scroll: ScrollHandle::new(),
            offsets: HashMap::new(),
            page: known.or(pages.first()).map_or(id, |p| p.0.id),
            pages,
            agent_pages: drafts.agents,
            agent_target: None,
            _workspace,
        }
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

    fn page_ids(&self) -> HashSet<EntityId> {
        self.pages.iter().map(|(_, v)| v.entity_id()).collect()
    }

    fn sharing(&self) -> Option<Entity<sharing::Page>> {
        let (_, view) = self.pages.iter().find(|(p, _)| p.id == "sharing")?;
        view.clone().downcast().ok()
    }

    fn open(&mut self, request: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.show(request.0, cx);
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

    fn nav(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let mut nav = div()
            .id("settings.nav")
            .overflow_y_scroll()
            .size_full()
            .flex()
            .flex_col()
            .gap(ui::space::XXS)
            .py(ui::space::XL)
            .px(ui::space::MD)
            .child(
                div()
                    .px(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(text::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            );
        let mut group = None;
        for (p, _) in &self.pages {
            if group != Some(p.group) {
                let title = p.group.title();
                let id = ("settings.group", p.group as usize);
                let top = if group.is_some() {
                    ui::space::XL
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
                if p.group == Group::Repo
                    && let Some(picker) = ui::repo_picker(
                        "settings.repoPicker",
                        &self.repo_scope,
                        false,
                        {
                            let this = cx.weak_entity();
                            move |next, _, cx| {
                                if let ui::RepoScope::Pinned(repo) = &next {
                                    let repo = repo.clone();
                                    let _ = this.update(cx, |this, cx| {
                                        this.repo_scope = next;
                                        this.context.1 = Some(repo.clone());
                                        set_repo_target(RepoTarget::Pinned(repo), cx);
                                        cx.notify();
                                    });
                                }
                            }
                        },
                        window,
                        cx,
                    )
                {
                    nav = nav.child(div().px(ui::space::MD).pb(ui::space::XS).child(picker));
                }
            }
            let (id, title, on) = (p.id, p.title, self.page == p.id);
            nav = nav.child(
                ui::row(format!("settings.nav.{id}"), on, cx)
                    .test_support()
                    .flex_none()
                    .h(ui::theme::control::height())
                    .role(Role::Tab)
                    .aria_label(title)
                    .aria_selected(on)
                    .when(on, |r| r.font_weight(FontWeight::SEMIBOLD))
                    .on_hint_click(cx.listener(move |this, _, _, cx| this.show(id, cx)))
                    .child(title),
            );
        }
        ui::pane("settings.nav", Edge::Right, 200., 160., 320.)
            .named("Settings navigation divider")
            .bg(t.header_bg)
            .border_r_1()
            .border_color(t.line)
            .child(nav)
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
        let shown = self
            .agent_target
            .as_ref()
            .filter(|_| self.page == "agents")
            .and_then(|key| self.agent_pages.get(key))
            .or_else(|| {
                self.pages
                    .iter()
                    .find(|(p, _)| p.id == self.page)
                    .map(|(_, view)| view)
            });
        let page = div()
            .id("settings.body")
            .test_support()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .size_full()
            .pt(ui::space::XXL)
            .pr(ui::space::PAGE + ui::space::XXL)
            .pb(ui::space::PAGE + ui::space::MD)
            .pl(ui::space::PAGE)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .max_w(px(660.))
                    .children(shown.cloned()),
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
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Settings")
            .absolute()
            .top(vp.height * 0.08)
            .left((vp.width - w) / 2.)
            .w(w)
            .h(vp.height * 0.84)
            .bg(t.panel_bg)
            .flex()
            .overflow_hidden()
            .rounded(radius::DIALOG)
            .occlude()
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                }
            }))
            .child(self.nav(window, cx))
            .child(content);
        let all = div().w(vp.width).h(vp.height).child(scrim).child(dialog);
        // After the top bar's popups at their priority; its own selects nest, so they draw over it.
        deferred(anchored().position(point(px(0.), px(0.))).child(all))
            .with_priority(POPUP_PRIORITY)
    }
}
