//! The Issues page and panel tool: search, keyboard-navigable issue list, Kanban board, and detail pane.

mod avatars;
mod detail;
mod keys;
mod list;

pub(super) use list::{issue_menu, status_tone};

use detached_core::capped::CapMap;
use detached_core::jira::DEFAULT_JQL;
use detached_core::tracker::{Issue, SearchPage, TrackerInfo, TrackerSource};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::{JiraIssueDetail, Scope, ScopeId};
use kernel::jira as kernel_jira;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, filter_keys, list_keys, row, scroll, title};
use kit::controls::{
    FieldEvent, FieldState, button, icon_button, item, menu, menu_button, search, segmented,
};
use kit::frame::split;
use kit::markdown::Markdown;
use kit::patterns::empty;
use kit::tokens::{space, width};

use super::board::{BoardState, VIEW_STATE_KEY};
use crate::actions::{self, Registration};
use crate::settings;
use avatars::{AVATAR_CAP, AvatarKey, AvatarState};

type DetailKey = (ScopeId, Option<TrackerSource>, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewMode {
    List,
    Board,
}

pub(super) fn tagged(id: impl Into<ElementId>) -> ObservedElement<Stateful<Div>> {
    div().id(id).test_support()
}

pub(super) fn middle(inner: impl IntoElement) -> Div {
    let inner = div().w_full().min_w_0().max_w(width::page()).child(inner);
    row().w_full().justify_center().px(space::XL).child(inner)
}

pub struct JiraView {
    pub(super) scope: Scope,
    sources_res: Option<(Interest<Vec<TrackerInfo>>, Subscription)>,
    pub(super) source: Option<TrackerSource>,
    pub(super) mode: ViewMode,
    jql_input: Entity<FieldState>,
    pub(super) active_jql: String,
    pending_query_sync: Option<String>,
    pub(super) page_offset: u32,
    pub(super) cursor: Option<String>,
    pub(super) page_history: Vec<(u32, Option<String>)>,
    pub(super) search: Option<(Interest<SearchPage>, Subscription)>,
    pub(super) selected_key: Option<String>,
    pub(super) detail: Option<(DetailKey, Interest<JiraIssueDetail>)>,
    description_md: Option<(String, Entity<Markdown>)>,
    comment_mds: Vec<(String, Entity<Markdown>)>,
    avatars: CapMap<AvatarKey, AvatarState, AVATAR_CAP>,
    pub(super) board: BoardState,
    list_width: Option<Pixels>,
    pub(super) focus: FocusHandle,
    _actions: Vec<Registration>,
    _settings: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl JiraView {
    pub fn new(
        initial_key: Option<String>,
        initial_source: Option<TrackerSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_query = Self::default_query_for(initial_source.as_ref());
        let placeholder = Self::placeholder_for(initial_source.as_ref());
        let jql_input = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder(placeholder)
                .default_value(initial_query.clone())
        });
        let focus = cx.focus_handle().tab_stop(true);
        let mode = match ui_state::get::<String>(VIEW_STATE_KEY, cx).as_deref() {
            Some("board") => ViewMode::Board,
            _ => ViewMode::List,
        };
        let board = BoardState::new(initial_key.is_some() && mode == ViewMode::Board, window, cx);
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| this.sync(cx)),
            cx.subscribe(&jql_input, |this, _, e: &FieldEvent, cx| match e {
                FieldEvent::PressEnter { .. } => this.run_jql(cx),
                FieldEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.on_focus_in(&board.focus, window, |this, _, cx| {
                actions::raise(&this._actions, cx);
            }),
        ];
        let scope = Workspace::get(cx).scope().clone();
        let _settings = Settings::entity_in(cx, scope.id())
            .map(|e| cx.observe(&e, |this, _, cx| this.sync(cx)));
        let _actions = Self::register_board_actions(cx);
        let mut this = Self {
            scope,
            sources_res: None,
            source: initial_source,
            mode,
            jql_input,
            active_jql: initial_query,
            pending_query_sync: None,
            page_offset: 0,
            cursor: None,
            page_history: Vec::new(),
            search: None,
            selected_key: initial_key,
            detail: None,
            description_md: None,
            comment_mds: Vec::new(),
            avatars: CapMap::default(),
            board,
            list_width: None,
            focus,
            _actions,
            _settings,
            _subscriptions: subscriptions,
        };
        this.watch_sources(cx);
        this.sync(cx);
        this
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        match self.mode {
            ViewMode::Board => self.board.focus.clone(),
            ViewMode::List => self.focus.clone(),
        }
    }

    fn watch_sources(&mut self, cx: &mut Context<Self>) {
        let res = kernel_jira::sources(cx, self.scope.clone());
        let watch = cx.observe(&res, |this, _, cx| this.sync(cx));
        self.sources_res = Some((Interest::view(res, cx), watch));
    }

    pub(super) fn sources(&self, cx: &App) -> Vec<TrackerInfo> {
        self.sources_res
            .as_ref()
            .and_then(|(s, _)| s.read(cx).value.clone())
            .unwrap_or_default()
    }

    fn sources_loading(&self, cx: &App) -> bool {
        self.sources_res
            .as_ref()
            .is_some_and(|(s, _)| s.read(cx).value.is_none() && s.read(cx).loading())
    }

    pub(super) fn is_jira_source(&self) -> bool {
        self.source.as_ref().is_none_or(TrackerSource::is_jira)
    }

    fn default_query_for(source: Option<&TrackerSource>) -> String {
        source
            .map_or(DEFAULT_JQL, TrackerSource::default_query)
            .into()
    }

    fn placeholder_for(source: Option<&TrackerSource>) -> &'static str {
        if source.is_none_or(TrackerSource::is_jira) {
            "JQL (default: my open issues)"
        } else {
            "Filter issues…"
        }
    }

    fn reset_page(&mut self) {
        self.page_offset = 0;
        self.cursor = None;
        self.page_history.clear();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let scope_changed = scope.id() != self.scope.id();
        self.scope = scope;
        if scope_changed || self._settings.is_none() {
            self._settings = Settings::entity_in(cx, self.scope.id())
                .map(|e| cx.observe(&e, |this, _, cx| this.sync(cx)));
        }
        if scope_changed || self.sources_res.is_none() {
            self.watch_sources(cx);
        }
        if self.sources_loading(cx) {
            if scope_changed {
                self.search = None;
                self.detail = None;
                self.board.reset_account();
                self.reset_page();
            }
            cx.notify();
            return;
        }
        let sources = self.sources(cx);
        let prev_source = self.source.clone();
        if self
            .source
            .as_ref()
            .is_none_or(|src| !sources.iter().any(|info| info.source == *src))
        {
            self.source = sources.first().map(|info| info.source.clone());
        }
        let source_changed = self.source != prev_source;
        if source_changed {
            let next_default = Self::default_query_for(self.source.as_ref());
            if self.active_jql == DEFAULT_JQL || self.active_jql.is_empty() {
                self.active_jql = next_default.clone();
                self.pending_query_sync = Some(next_default);
            }
        }
        if sources.is_empty() {
            self.search = None;
            self.detail = None;
            self.board.reset_account();
            self.reset_page();
            cx.notify();
            return;
        }
        if scope_changed || source_changed || self.search.is_none() {
            if scope_changed || source_changed {
                self.reset_page();
                self.detail = None;
                self.board.reset_account();
            }
            self.watch_search(cx);
            if let Some(key) = self.selected_key.clone() {
                self.watch_detail(key, cx);
            }
        }
        if self.mode == ViewMode::Board {
            self.ensure_board_loaded(cx);
        }
        cx.notify();
    }

    pub(super) fn watch_search(&mut self, cx: &mut Context<Self>) {
        if self.sources(cx).is_empty() {
            self.search = None;
            return;
        }
        let res = kernel_jira::search(
            cx,
            self.scope.clone(),
            self.source.clone(),
            self.active_jql.clone(),
            self.cursor.clone(),
        );
        let watch = cx.observe(&res, |this, res, cx| {
            if this.mode == ViewMode::List
                && this.selected_key.is_none()
                && let Some(first) = res.read(cx).value.as_ref().and_then(|p| p.issues.first())
            {
                this.watch_detail(first.key.clone(), cx);
            }
        });
        let first = (self.mode == ViewMode::List && self.selected_key.is_none())
            .then(|| {
                res.read(cx)
                    .value
                    .as_ref()
                    .and_then(|p| p.issues.first())
                    .map(|i| i.key.clone())
            })
            .flatten();
        self.search = Some((Interest::view(res, cx), watch));
        if let Some(key) = first {
            self.watch_detail(key, cx);
        }
    }

    pub(super) fn watch_detail(&mut self, key: String, cx: &mut Context<Self>) {
        self.selected_key = Some(key.clone());
        if self.sources(cx).is_empty() {
            self.detail = None;
            return;
        }
        let target: DetailKey = (self.scope.id().clone(), self.source.clone(), key.clone());
        if self.detail.as_ref().is_some_and(|(id, _)| id == &target) {
            return;
        }
        let res = kernel_jira::issue(cx, self.scope.clone(), self.source.clone(), key);
        self.detail = Some((target, Interest::view(res, cx)));
        self.description_md = None;
        self.comment_mds.clear();
        cx.notify();
    }

    fn run_jql(&mut self, cx: &mut Context<Self>) {
        let query = self.jql_input.read(cx).value().trim().to_string();
        self.active_jql = if query.is_empty() {
            Self::default_query_for(self.source.as_ref())
        } else {
            query
        };
        self.reset_page();
        self.watch_search(cx);
        if self.board.selected_board_id.is_none() && self.board.data.is_some() {
            self.watch_board_data(None, cx);
        }
        cx.notify();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some((sources, _)) = &self.sources_res {
            sources.refresh(cx);
        }
        if let Some((search, _)) = &self.search {
            search.refresh(cx);
        }
        if let Some((boards, _)) = &self.board.boards {
            boards.refresh(cx);
        }
        if let Some((data, _)) = &self.board.data {
            data.refresh(cx);
        }
        if let Some((_, detail)) = &self.detail {
            detail.refresh(cx);
        }
        self.avatars
            .retain(|_, state| !matches!(state, AvatarState::Failed));
    }

    pub(super) fn issues(&self, cx: &App) -> Vec<Issue> {
        self.search
            .as_ref()
            .and_then(|(s, _)| s.read(cx).value.as_ref())
            .map(|p| p.issues.clone())
            .unwrap_or_default()
    }

    pub(super) fn current_detail(&self, cx: &App) -> Option<JiraIssueDetail> {
        self.detail.as_ref()?.1.read(cx).value.clone()
    }

    fn switch_source(&mut self, src: TrackerSource, window: &mut Window, cx: &mut Context<Self>) {
        let next_default = Self::default_query_for(Some(&src));
        let next_placeholder = Self::placeholder_for(Some(&src));
        if self.source.as_ref().is_none_or(TrackerSource::is_jira) != src.is_jira() {
            self.active_jql = next_default.clone();
            self.jql_input.update(cx, |input, cx| {
                input.set_placeholder(next_placeholder, window, cx);
                input.set_value(next_default, window, cx);
            });
        }
        self.source = Some(src);
        self.reset_page();
        self.detail = None;
        self.selected_key = None;
        self.board.reset_account();
        self.watch_search(cx);
        if self.mode == ViewMode::Board {
            self.ensure_board_loaded(cx);
        }
        cx.notify();
    }

    fn source_picker(&self, sources: &[TrackerInfo], cx: &mut Context<Self>) -> Option<AnyElement> {
        if sources.is_empty() {
            return None;
        }
        let cur_name = sources
            .iter()
            .find(|s| Some(&s.source) == self.source.as_ref())
            .map(|s| s.label.clone())
            .unwrap_or_else(|| "Source".into());
        let list = sources.to_vec();
        let current = self.source.clone();
        let view = cx.entity();
        let trigger = button("jira.account", cur_name)
            .quiet()
            .shrinks(width::tag())
            .opens();
        Some(
            menu_button(trigger, move |_| {
                list.iter().enumerate().fold(menu(), |m, (i, info)| {
                    let src = info.source.clone();
                    let checked = current.as_ref() == Some(&info.source);
                    let view = view.clone();
                    m.item(
                        item(("menu.item", i), info.label.clone())
                            .checked(checked)
                            .on_click(move |window, cx| {
                                view.update(cx, |this, cx| {
                                    this.switch_source(src.clone(), window, cx);
                                });
                            }),
                    )
                })
            })
            .into_any_element(),
        )
    }

    fn render_header(&self, sources: &[TrackerInfo], cx: &mut Context<Self>) -> Div {
        let mode_switch = (!sources.is_empty()).then(|| {
            let picked = usize::from(self.mode == ViewMode::Board);
            let view = cx.entity();
            segmented("jira.mode", "View", ["List", "Board"])
                .picked(picked)
                .on_pick(move |ix, window, cx| {
                    let next = if ix == 1 {
                        ViewMode::Board
                    } else {
                        ViewMode::List
                    };
                    view.update(cx, |this, cx| this.set_mode(next, window, cx));
                })
        });
        let left = row()
            .flex_1()
            .min_w_0()
            .gap(space::MD)
            .child(title("Issues"))
            .children(mode_switch);
        let right = row()
            .flex_none()
            .gap(space::XS)
            .children(self.source_picker(sources, cx))
            .child(
                icon_button("jira.refresh", Icon::Refresh, "Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        row()
            .flex_none()
            .w_full()
            .gap(space::LG)
            .px(space::XL)
            .pt(space::XL)
            .pb(space::LG)
            .child(left)
            .child(right)
    }

    fn render_controls(&self, cx: &mut Context<Self>) -> Div {
        let inner: AnyElement = if self.mode == ViewMode::Board {
            self.render_board_controls(cx)
        } else {
            let placeholder = Self::placeholder_for(self.source.as_ref());
            row()
                .w_full()
                .gap(space::SM)
                .child(div().flex_1().min_w_0().child(search(
                    "jira.jql",
                    &self.jql_input,
                    placeholder,
                    cx,
                )))
                .child(
                    button("jira.search", "Search")
                        .on_click(cx.listener(|this, _, _, cx| this.run_jql(cx))),
                )
                .into_any_element()
        };
        div()
            .flex_none()
            .w_full()
            .px(space::XL)
            .pb(space::MD)
            .child(inner)
    }

    fn render_setup(&self) -> AnyElement {
        let connect = button("jira.openSettings", "Connect…").on_click(|_, _, cx| {
            settings::open(cx, "accounts");
        });
        let text = "Connect Jira or add a tracker plugin to see issues";
        let words = empty(text).id("jira.setup").button(connect);
        scroll("jira.empty", middle(words).pb(space::XL)).into_any_element()
    }

    fn render_list_split(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (min_w, max_w) = (kit::tokens::window::rail(), width::chat());
        let list_w = self
            .list_width
            .unwrap_or_else(|| {
                ui_state::get::<f32>("size.jira.list", cx)
                    .map(px)
                    .unwrap_or_else(kit::tokens::window::panel)
            })
            .clamp(min_w, max_w);
        let view = cx.entity();
        let list = self.render_list(cx);
        let detail = self.render_detail(window, cx);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                split("jira.split", list_w, detail, list, move |next, _, cx| {
                    let next = next.clamp(min_w, max_w);
                    ui_state::set("size.jira.list", f32::from(next), cx);
                    view.update(cx, |this, cx| {
                        this.list_width = Some(next);
                        cx.notify();
                    });
                })
                .first()
                .least(width::letters(16), min_w),
            )
            .into_any_element()
    }
}

impl Focusable for JiraView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        JiraView::focus_handle(self)
    }
}

impl Render for JiraView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let placeholder = Self::placeholder_for(self.source.as_ref());
        let needs_placeholder =
            *self.jql_input.read(cx).presentation().placeholder() != placeholder;
        let pending_query = self.pending_query_sync.take();
        if needs_placeholder || pending_query.is_some() {
            self.jql_input.update(cx, |input, cx| {
                if needs_placeholder {
                    input.set_placeholder(placeholder, window, cx);
                }
                if let Some(q) = pending_query {
                    input.set_value(q, window, cx);
                }
            });
        }
        let sources = self.sources(cx);
        let body = if sources.is_empty() && self.sources_loading(cx) {
            scroll(
                "jira.empty",
                middle(empty("Loading trackers…").id("jira.loading")).pb(space::XL),
            )
            .into_any_element()
        } else if sources.is_empty() {
            self.render_setup()
        } else if self.mode == ViewMode::Board {
            self.render_board(window, cx)
        } else {
            self.render_list_split(window, cx)
        };
        let root = column()
            .id("jira.view")
            .test_support()
            .role(Role::Main)
            .aria_label("Issues")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .min_h_0()
            .gap_0()
            .overflow_hidden()
            .child(self.render_header(&sources, cx))
            .when(!sources.is_empty(), |d| d.child(self.render_controls(cx)))
            .child(body);
        let root = if self.mode == ViewMode::List {
            let keys: std::rc::Rc<Vec<String>> =
                std::rc::Rc::new(self.issues(cx).into_iter().map(|issue| issue.key).collect());
            let at = self
                .selected_key
                .as_deref()
                .and_then(|k| keys.iter().position(|x| x == k))
                .unwrap_or(0);
            let count = keys.len();
            let go_keys = keys.clone();
            let go = cx.processor(move |this, to: usize, window, cx| {
                if let Some(key) = go_keys.get(to) {
                    this.watch_detail(key.clone(), cx);
                    window.focus(&this.focus, cx);
                }
            });
            let run = cx.processor(move |this, to: usize, _, cx| {
                if let Some(key) = keys.get(to) {
                    this.watch_detail(key.clone(), cx);
                }
            });
            list_keys(at, count, &self.focus, go)
                .on_run(run)
                .filter(&self.jql_input)
                .reserved("ro")
                .on(root)
        } else {
            root
        };
        filter_keys(root, &self.jql_input, &self.focus)
    }
}
