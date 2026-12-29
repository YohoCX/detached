//! The Issues page and panel tool: the list with an issue beside it, and the board.

mod avatars;
mod detail;
mod keys;
mod list;
mod query;

pub(super) use detail::IssueView;
pub(super) use list::{assignee_initials, issue_menu, status_tone};
use query::jql_of;

use std::time::Duration;

use detached_core::jira::DEFAULT_JQL;
use detached_core::tracker::{Issue, SearchPage, TrackerInfo, TrackerSource};
use gpui_kit::base::{ElementExt, ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, ScrollHandle, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::calls::Scope;
use kernel::jira as kernel_jira;
use kernel::resource::{Interest, Known};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, filter_keys, list_keys, row, scroll, title};
use kit::controls::{
    FieldEvent, FieldState, button, icon_button, item, menu, menu_button, search, segmented,
};
use kit::frame::split;
use kit::patterns::{empty, said};
use kit::tokens::{space, width};

use super::board::{BoardState, VIEW_STATE_KEY, source_state_key};
use crate::actions::{self, Registration};
use crate::settings;
use crate::sizes;

const LIST_WIDTH: &str = "size.jira.list";
const STEP_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewMode {
    List,
    Board,
}

pub(super) fn tagged(id: impl Into<ElementId>) -> ObservedElement<Stateful<Div>> {
    div().id(id).test_support()
}

pub(super) fn framed(inner: impl IntoElement) -> Div {
    let inner = div().w_full().min_w_0().max_w(width::page()).child(inner);
    row().w_full().justify_center().px(space::XL).child(inner)
}

pub(super) fn stale_error(id: &'static str, error: String) -> AnyElement {
    div()
        .flex_none()
        .w_full()
        .px(space::MD)
        .pb(space::XS)
        .child(said(id, error, Tone::Bad))
        .into_any_element()
}

pub struct JiraView {
    pub(super) scope: Scope,
    sources_res: Option<(Interest<Vec<TrackerInfo>>, Subscription)>,
    pub(super) source: Option<TrackerSource>,
    pub(super) mode: ViewMode,
    jql_input: Entity<FieldState>,
    /// What was typed for another tracker goes with the next frame.
    left: bool,
    pub(super) active_jql: String,
    pub(super) page_offset: u32,
    pub(super) cursor: Option<String>,
    pub(super) page_history: Vec<(u32, Option<String>)>,
    pub(super) search: Option<(Interest<SearchPage>, Subscription)>,
    pub(super) selected_key: Option<String>,
    pub(super) detail: Option<Entity<IssueView>>,
    pub(super) detail_wait: Option<Task<()>>,
    pub(super) list_scroll: ScrollHandle,
    pub(super) board: BoardState,
    pub(super) width: Pixels,
    pub(super) focus: FocusHandle,
    pub(super) seen: bool,
    _actions: Vec<Registration>,
    _settings: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl JiraView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let jql_input =
            cx.new(|cx| FieldState::new(window, cx).placeholder(Self::placeholder_for(None)));
        let focus = cx.focus_handle().tab_stop(true);
        let mode = match ui_state::get::<String>(VIEW_STATE_KEY, cx).as_deref() {
            Some("board") => ViewMode::Board,
            _ => ViewMode::List,
        };
        let board = BoardState::new(window, cx);
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| this.sync(cx)),
            cx.subscribe(&jql_input, |this, _, e: &FieldEvent, cx| match e {
                FieldEvent::PressEnter { .. } => this.run_jql(cx),
                FieldEvent::Change if this.jql_input.read(cx).value().trim().is_empty() => {
                    this.run_jql(cx);
                }
                FieldEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.on_focus_in(&board.focus, window, |this, _, cx| {
                actions::raise(&this._actions, cx);
            }),
        ];
        let scope = Workspace::get(cx).scope().clone();
        let _settings = Settings::observe_shown(cx, Self::sync);
        let _actions = Self::register_board_actions(cx);
        let mut this = Self {
            scope,
            sources_res: None,
            source: None,
            mode,
            jql_input,
            left: false,
            active_jql: Self::default_query_for(None),
            page_offset: 0,
            cursor: None,
            page_history: Vec::new(),
            search: None,
            selected_key: None,
            detail: None,
            detail_wait: None,
            list_scroll: ScrollHandle::new(),
            board,
            width: Pixels::ZERO,
            focus,
            seen: true,
            _actions,
            _settings,
            _subscriptions: subscriptions,
        };
        this.watch_sources(cx);
        this.sync(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if !seen {
            self.detail_wait = None;
        } else {
            self.sync(cx);
        }
        if let Some((sources, _)) = &mut self.sources_res {
            sources.hold(seen, cx);
        }
        if let Some((search, _)) = &mut self.search {
            search.hold(seen, cx);
        }
        if let Some(detail) = &self.detail {
            let show = seen && self.mode == ViewMode::List;
            detail.update(cx, |d, cx| d.set_seen(show, cx));
        }
        if seen && self.mode == ViewMode::List {
            let key = self
                .selected_key
                .clone()
                .or_else(|| self.issues(cx).first().map(|i| i.key.clone()));
            if let Some(key) = key {
                self.watch_detail(key, cx);
            }
        }
        if let Some((boards, _)) = &mut self.board.boards {
            boards.hold(seen, cx);
        }
        if let Some((data, _)) = &mut self.board.data {
            data.hold(seen, cx);
        }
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
            .is_none_or(|(s, _)| matches!(s.read(cx).known(), Known::Reading))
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
            "Search by words, key or JQL"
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
        if !self.seen {
            return;
        }
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let scope_changed = scope.id() != self.scope.id();
        self.scope = scope;
        if scope_changed || self.sources_res.is_none() {
            self.watch_sources(cx);
        }
        if self.sources_loading(cx) {
            if scope_changed {
                self.source = None;
                self.selected_key = None;
                self.left = true;
                self.active_jql.clear();
                self.search = None;
                (self.detail, self.detail_wait) = (None, None);
                self.board.reset_account();
                self.reset_page();
            }
            cx.notify();
            return;
        }
        let sources = self.sources(cx);
        let prev_source = self.source.clone();
        if scope_changed
            || self
                .source
                .as_ref()
                .is_none_or(|src| !sources.iter().any(|info| info.source == *src))
        {
            let saved: Option<TrackerSource> =
                ui_state::get(&source_state_key(self.scope.id()), cx);
            let kept = saved.filter(|src| sources.iter().any(|info| info.source == *src));
            self.source = kept.or_else(|| sources.first().map(|info| info.source.clone()));
        }
        let source_changed = self.source != prev_source;
        let left = source_changed && prev_source.is_some();
        if left {
            (self.left, self.selected_key) = (true, None);
        }
        if left || source_changed && (self.active_jql == DEFAULT_JQL || self.active_jql.is_empty())
        {
            self.active_jql = Self::default_query_for(self.source.as_ref());
        }
        if sources.is_empty() {
            self.search = None;
            (self.detail, self.detail_wait) = (None, None);
            self.board.reset_account();
            self.reset_page();
            cx.notify();
            return;
        }
        if scope_changed || source_changed || self.search.is_none() {
            if scope_changed || source_changed {
                self.reset_page();
                (self.detail, self.detail_wait) = (None, None);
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
            if this.seen
                && this.mode == ViewMode::List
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
        self.detail_wait = None;
        self.selected_key = Some(key.clone());
        if self.sources(cx).is_empty() {
            self.detail = None;
            return;
        }
        let (scope, source) = (self.scope.clone(), self.source.clone());
        if let Some(d) = self.detail.as_ref()
            && d.read(cx).shows(&scope, source.as_ref(), &key)
        {
            d.update(cx, |d, cx| d.set_seen(self.seen, cx));
            return;
        }
        self.detail = Some(cx.new(|cx| IssueView::new(scope, source, key, cx)));
        cx.notify();
    }

    /// Marks `key` at once and opens its pane once arrow stepping rests.
    fn step_detail(&mut self, key: String, cx: &mut Context<Self>) {
        self.selected_key = Some(key.clone());
        self.detail_wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STEP_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.detail_wait = None;
                if this.seen
                    && this.mode == ViewMode::List
                    && this.selected_key.as_deref() == Some(key.as_str())
                {
                    this.watch_detail(key, cx);
                }
            });
        }));
        cx.notify();
    }

    fn run_jql(&mut self, cx: &mut Context<Self>) {
        let query = self.jql_input.read(cx).value().trim().to_string();
        let query = if query.is_empty() {
            Self::default_query_for(self.source.as_ref())
        } else if self.is_jira_source() {
            jql_of(&query)
        } else {
            query
        };
        if self.active_jql != query {
            self.active_jql = query;
            (self.selected_key, self.detail, self.detail_wait) = (None, None, None);
        }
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
        if let Some(detail) = &self.detail {
            detail.update(cx, |detail, cx| detail.refresh(cx));
        }
    }

    pub(super) fn issues(&self, cx: &App) -> Vec<Issue> {
        self.search
            .as_ref()
            .and_then(|(s, _)| s.read(cx).value.as_ref())
            .map(|p| p.issues.clone())
            .unwrap_or_default()
    }

    fn switch_source(&mut self, src: TrackerSource, cx: &mut Context<Self>) {
        if self.source.as_ref() == Some(&src) {
            return;
        }
        ui_state::set(&source_state_key(self.scope.id()), &src, cx);
        self.active_jql = Self::default_query_for(Some(&src));
        (self.left, self.source) = (true, Some(src));
        self.reset_page();
        (self.detail, self.detail_wait, self.selected_key) = (None, None, None);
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
                            .on_click(move |_, cx| {
                                view.update(cx, |this, cx| {
                                    this.switch_source(src.clone(), cx);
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
        scroll("jira.empty", framed(words).pb(space::XL)).into_any_element()
    }

    /// Whether an issue has room beside the list.
    fn is_wide(&self) -> bool {
        self.width == Pixels::ZERO || self.width >= width::letters(100)
    }

    /// Picks `key`: beside the list, or over it when there is no room.
    fn open_picked(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_wide() {
            super::open_issue(key.clone(), self.source.clone(), window, cx);
        }
        self.watch_detail(key, cx);
    }

    fn render_list_split(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let list = self.render_list(cx);
        if !self.is_wide() {
            return div()
                .flex_1()
                .min_h_0()
                .px(space::MD)
                .child(list)
                .into_any_element();
        }
        let detail = match &self.detail {
            Some(detail) => detail.clone().into_any_element(),
            None => div().into_any_element(),
        };
        let size = sizes::size(LIST_WIDTH, kit::tokens::window::panel(), cx);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(split("jira.split", size, detail, list, sizes::keep(LIST_WIDTH)).first())
            .into_any_element()
    }

    fn render_body(&mut self, cx: &mut Context<Self>) -> (Vec<TrackerInfo>, AnyElement) {
        let sources_state = self
            .sources_res
            .as_ref()
            .map(|(s, _)| match s.read(cx).known() {
                Known::Reading => Ok(None),
                Known::Failed(err) => Err(err.to_owned()),
                Known::Is(list, why) => Ok(Some((list.clone(), why.map(str::to_owned)))),
            });
        match sources_state {
            None | Some(Ok(None)) => (
                Vec::new(),
                scroll(
                    "jira.empty",
                    framed(empty("Loading trackers…").id("jira.loading")).pb(space::XL),
                )
                .into_any_element(),
            ),
            Some(Err(err)) => {
                let retry = button("jira.retry", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
                (
                    Vec::new(),
                    scroll(
                        "jira.empty",
                        framed(empty(err).id("jira.error").button(retry)).pb(space::XL),
                    )
                    .into_any_element(),
                )
            }
            Some(Ok(Some((sources, stale)))) => {
                let content = if sources.is_empty() {
                    self.render_setup()
                } else if self.mode == ViewMode::Board {
                    self.render_board(cx)
                } else {
                    self.render_list_split(cx)
                };
                let body = match stale {
                    Some(err) => column()
                        .flex_1()
                        .min_h_0()
                        .gap_0()
                        .child(stale_error("jira.sources.stale", err))
                        .child(content)
                        .into_any_element(),
                    None => content,
                };
                (sources, body)
            }
        }
    }
}

impl Focusable for JiraView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        JiraView::focus_handle(self)
    }
}

impl Render for JiraView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.left) {
            for field in [&self.jql_input, &self.board.filter_input] {
                field.update(cx, |field, cx| field.set_value("", window, cx));
            }
        }
        let placeholder = Self::placeholder_for(self.source.as_ref());
        let needs_placeholder =
            *self.jql_input.read(cx).presentation().placeholder() != placeholder;
        if needs_placeholder {
            self.jql_input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }
        let view = cx.entity();
        let (sources, body) = self.render_body(cx);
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
            .on_prepaint(move |bounds, _, cx| {
                if view.read(cx).width != bounds.size.width {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |view, cx| {
                            view.width = bounds.size.width;
                            cx.notify();
                        });
                    });
                }
            })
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
                    this.step_detail(key.clone(), cx);
                    this.list_scroll.scroll_to_item(to);
                    window.focus(&this.focus, cx);
                }
            });
            let run = cx.processor(move |this, to: usize, window, cx| {
                if let Some(key) = keys.get(to) {
                    this.open_picked(key.clone(), window, cx);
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
        let (filter, back) = match self.mode {
            ViewMode::Board => (&self.board.filter_input, &self.board.focus),
            ViewMode::List => (&self.jql_input, &self.focus),
        };
        filter_keys(root, filter, back)
    }
}
