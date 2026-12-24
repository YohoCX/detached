//! Settings as they are on the screen: the groups at the top, the pages of one at the left, one page.

use std::collections::{HashMap, HashSet};

use detached_core::settings::repo_defaults::Resolver;
use gpui_kit::base::{FocusTrapElement, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, Context, DismissEvent, Entity, EntityId, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render,
    Role, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window, anchored,
    deferred, div, point, prelude::FluentBuilder, px,
};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, row};
use kit::controls::icon_button;
use kit::frame::{Over, frame, narrow};
use kit::input::{Enter, Escape, InputEvent, InputState, MoveDown, MoveUp};
use kit::patterns::Sought;
use kit::tokens::{space, width};

use super::host::{AgentPageKey, DraftContext, Drafts};
use super::{Open, OpenTarget, Page, Pages, REPOSITORIES_PAGE, agents, nav, project, sharing};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum NavTarget {
    Page(&'static str),
    Exception(String),
}

pub(super) struct Screen {
    pub(super) context: DraftContext,
    pub(super) focus: FocusHandle,
    pub(super) return_focus: Option<FocusHandle>,
    pub(super) filter: Entity<InputState>,
    scroll: ScrollHandle,
    offsets: HashMap<&'static str, Point<Pixels>>,
    pub(super) page: &'static str,
    selected_exception: Option<String>,
    /// By group, each page's view made when the screen opened.
    pub(super) pages: Vec<(Page, AnyView)>,
    pub(super) agent_pages: HashMap<AgentPageKey, AnyView>,
    agent_target: Option<AgentPageKey>,
    /// Whether the menu is over the page of a narrow window.
    pub(super) menu: bool,
    _filter: Subscription,
    _workspace: Subscription,
    _settings: Subscription,
    _lost: Subscription,
}

impl EventEmitter<DismissEvent> for Screen {}

impl Screen {
    pub(super) fn new(
        id: &'static str,
        context: DraftContext,
        mut drafts: Drafts,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let _filter = cx.subscribe(&filter, |this: &mut Self, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let query = this.filter.read(cx).value().trim().to_owned();
                cx.set_global(Sought(query.into()));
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
        pages.sort_by_key(|p| (p.group, nav::place(p.id)));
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
        let initial_page = known.or(pages.first()).map_or(id, |p| p.0.id);
        let _workspace = Workspace::observe(cx, |_, cx| cx.notify());
        let _settings = cx.observe(&Settings::global(cx), |_, _, cx| cx.notify());
        // A form that closes takes the keyboard with it, and Escape would not close Settings.
        let _lost = cx.on_focus_lost(window, |s, window, cx| s.focus.focus(window, cx));
        Screen {
            context,
            focus,
            return_focus,
            filter,
            scroll: ScrollHandle::new(),
            offsets: HashMap::new(),
            page: initial_page,
            selected_exception: None,
            pages,
            agent_pages: drafts.agents,
            agent_target: None,
            menu: false,
            _filter,
            _workspace,
            _settings,
            _lost,
        }
    }

    pub(super) fn exception_repos(&self, cx: &App) -> Vec<detached_core::types::RepoInfo> {
        let w = Workspace::get(cx);
        let scope = w.scope().id();
        let Some(saved) = Settings::in_scope(cx, scope) else {
            return Vec::new();
        };
        let saved = Resolver::new(saved, &scope.workspace);
        w.repos()
            .iter()
            .filter(|r| r.worktree_of.is_none() && saved.of(&r.path).has_own())
            .cloned()
            .collect()
    }

    pub(super) fn selected_nav(&self, cx: &App) -> Option<NavTarget> {
        if self.page == REPOSITORIES_PAGE
            && !self.filter.read(cx).value().trim().is_empty()
            && let Some(repo) = &self.selected_exception
        {
            return Some(NavTarget::Exception(repo.clone()));
        }
        Some(NavTarget::Page(self.page))
    }

    pub(super) fn select_nav(&mut self, target: NavTarget, cx: &mut Context<Self>) {
        match target {
            NavTarget::Page(id) => {
                self.selected_exception = None;
                self.show(id, cx);
            }
            NavTarget::Exception(repo) => {
                self.selected_exception = Some(repo.clone());
                self.show(REPOSITORIES_PAGE, cx);
                if let Some(page) = self.repositories() {
                    page.update(cx, |p, cx| p.open_exception(repo, cx));
                }
            }
        }
    }

    pub(super) fn step_page(&mut self, delta: isize, cx: &mut Context<Self>) {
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

    pub(super) fn filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn show(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id != self.page && self.pages.iter().any(|p| p.0.id == id) {
            self.offsets.insert(self.page, self.scroll.offset());
            self.page = id;
            self.scroll
                .set_offset(self.offsets.get(id).copied().unwrap_or_default());
            cx.notify();
        }
    }

    pub(super) fn page_ids(&self, _cx: &App) -> HashSet<EntityId> {
        self.pages.iter().map(|(_, v)| v.entity_id()).collect()
    }

    pub(super) fn sharing(&self) -> Option<Entity<sharing::Page>> {
        let (_, view) = self.pages.iter().find(|(p, _)| p.id == "sharing")?;
        view.clone().downcast().ok()
    }

    fn repositories(&self) -> Option<Entity<project::Page>> {
        let (_, view) = self.pages.iter().find(|(p, _)| p.id == REPOSITORIES_PAGE)?;
        view.clone().downcast().ok()
    }

    pub(super) fn open(&mut self, request: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        self.selected_exception = None;
        self.show(request.0, cx);
        if request.0 == REPOSITORIES_PAGE
            && let Some(OpenTarget::Repo(repo)) = &request.2
            && let Some(page) = self.repositories()
        {
            page.update(cx, |p, cx| p.open_exception(repo.clone(), cx));
        }
        match &request.2 {
            Some(OpenTarget::Agent {
                scope,
                provider,
                log_in,
            }) => {
                let key = (scope.id().clone(), *provider);
                if *log_in {
                    self.agent_pages.remove(&key);
                }
                self.agent_pages.entry(key.clone()).or_insert_with(|| {
                    agents::agent_page(scope.clone(), Some(*provider), *log_in, window, cx)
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

    fn shown(&self) -> Option<AnyView> {
        let agent = (self.agent_target.as_ref())
            .filter(|_| self.page == "agents")
            .and_then(|key| self.agent_pages.get(key));
        let page = || self.pages.iter().find(|(p, _)| p.id == self.page);
        agent.or_else(|| page().map(|(_, view)| view)).cloned()
    }

    /// The keys that walk the menu while its search is typed into.
    fn searching<E: InteractiveElement>(place: E, cx: &mut Context<Self>) -> E {
        place
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.filter_focused(window, cx) {
                    this.step_page(1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.filter_focused(window, cx) {
                    this.step_page(-1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.filter_focused(window, cx) {
                    this.menu = false;
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.filter_focused(window, cx) {
                    match this.filter.read(cx).value().is_empty() {
                        true => cx.emit(DismissEvent),
                        false => (this.filter).update(cx, |f, cx| f.set_value("", window, cx)),
                    }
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
    }
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let small = narrow(window);
        let show = cx.listener(|this, _, _, cx| {
            this.menu = true;
            cx.notify();
        });
        let menu = (small && !self.menu).then(|| {
            icon_button("settings.menu", Icon::PanelLeft, "Settings menu")
                .on_click(show)
                .into_any_element()
        });
        let head = self.head(menu, window, cx);
        let inner = column()
            .w_full()
            .max_w(width::page())
            .children(self.shown());
        let body = div()
            .id("settings.body")
            .test_support()
            .key_context("SettingsBody")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .child(
                row()
                    .items_start()
                    .justify_center()
                    .px(space::XL)
                    .pt(space::LG)
                    .pb(space::XL)
                    .child(inner),
            );
        let page = frame(column().size_full().gap_0().child(head).child(body));
        let page = if !small || self.menu {
            let this = cx.weak_entity();
            page.rail(self.nav(cx), move |_, cx| {
                let hide = |this: &mut Self, cx: &mut Context<Self>| {
                    this.menu = false;
                    cx.notify();
                };
                this.update(cx, hide).ok();
            })
        } else {
            page
        };
        let screen = div()
            .id("settings")
            .test_support()
            .key_context("Settings")
            .track_focus(&self.focus)
            .tab_group()
            .role(Role::Dialog)
            .aria_label("Settings")
            .size_full()
            .occlude()
            .map(|screen| nav::actions(screen, cx))
            .map(|screen| Self::searching(screen, cx))
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                }
            }))
            .child(super::ground::on_ground(page, Over::Chat, false, cx));
        let all = div().w(vp.width).h(vp.height).child(
            div()
                .size_full()
                .child(screen)
                .focus_trap("settings.trap", &self.focus),
        );
        // Over the window, under every sheet and menu, which open over Settings too.
        deferred(anchored().position(point(px(0.), px(0.))).child(all)).with_priority(1)
    }
}
