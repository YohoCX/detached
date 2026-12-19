//! The Issues screen & dock app: search, keyboard-navigable issue list, Kanban board, and detail pane.

use std::sync::Arc;

use detached_core::capped::CapMap;
use detached_core::jira::DEFAULT_JQL;
use detached_core::tracker::{Issue, Person, SearchPage, TrackerInfo, TrackerSource};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Enter as InputEnter, Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, Focusable,
    FontWeight, Image, ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement, Render, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    StyledImage, Subscription, Window, div, img, prelude::FluentBuilder,
};
use kernel::calls::{JiraIssueDetail, Scope, ScopeId};
use kernel::jira as kernel_jira;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use render::{Markdown, MarkdownOptions};
use ui::key_hints::HintClick;
use ui::{self, DrawnMenu, Icon, radius, space, text, theme, theme::mono};

use super::board::{BoardState, VIEW_STATE_KEY, initials};
use super::{
    apply_transition, ask_agent_for_issue, create_branch_for_issue, new_session_for_issue,
    open_as_tab, open_in_browser, start_mission_for_issue, status_bg, status_color,
    transition_target,
};
use crate::actions::{self, Group, Registration};
use crate::settings;
use crate::util::{ago, now};

type DetailKey = (ScopeId, Option<TrackerSource>, String);
type AvatarKey = (ScopeId, Option<TrackerSource>, String);

const AVATAR_CAP: usize = 128;

enum AvatarState {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewMode {
    List,
    Board,
}

pub struct JiraView {
    pub(super) scope: Scope,
    sources_res: Option<(Interest<Vec<TrackerInfo>>, Subscription)>,
    pub(super) source: Option<TrackerSource>,
    pub(super) mode: ViewMode,
    jql_input: Entity<InputState>,
    pub(super) active_jql: String,
    pending_query_sync: Option<String>,
    page_offset: u32,
    cursor: Option<String>,
    page_history: Vec<(u32, Option<String>)>,
    search: Option<(Interest<SearchPage>, Subscription)>,
    pub(super) selected_key: Option<String>,
    pub(super) detail: Option<(DetailKey, Interest<JiraIssueDetail>)>,
    description_md: Option<(String, Entity<Markdown>)>,
    comment_mds: Vec<(String, Entity<Markdown>)>,
    avatars: CapMap<AvatarKey, AvatarState, AVATAR_CAP>,
    pub(super) board: BoardState,
    pub(super) focus: FocusHandle,
    in_overlay: bool,
    _actions: Vec<Registration>,
    _settings: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl JiraView {
    pub fn new(
        initial_key: Option<String>,
        initial_source: Option<TrackerSource>,
        in_overlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_query = Self::default_query_for(initial_source.as_ref());
        let placeholder = Self::placeholder_for(initial_source.as_ref());
        let jql_input = cx.new(|cx| {
            InputState::new(window, cx)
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
            cx.subscribe_in(&jql_input, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.run_jql(cx);
                }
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
            focus,
            in_overlay,
            _actions,
            _settings,
            _subscriptions: subscriptions,
        };
        this.watch_sources(cx);
        this.sync(cx);
        this
    }

    fn register_board_actions(cx: &mut Context<Self>) -> Vec<Registration> {
        let on_board = |view: gpui_kit::WeakEntity<Self>| {
            move |window: Option<&Window>, cx: &App| {
                view.upgrade().is_some_and(|v| {
                    let this = v.read(cx);
                    if this.mode != ViewMode::Board || this.board.pending_choice.is_some() {
                        return false;
                    }
                    window.is_none_or(|w| this.board.focus.contains_focused(w, cx))
                })
            }
        };
        let reg = |id: &'static str,
                   title: &'static str,
                   group: Group,
                   f: fn(&mut Self, &mut Window, &mut Context<Self>),
                   cx: &mut Context<Self>| {
            let weak = cx.weak_entity();
            let avail = on_board(weak.clone());
            actions::register_with_context(cx, id, title, group, avail, move |w, cx| {
                weak.update(cx, |this, cx| {
                    if this.mode == ViewMode::Board
                        && this.board.pending_choice.is_none()
                        && this.board.focus.contains_focused(w, cx)
                    {
                        f(this, w, cx);
                    }
                })
                .ok();
            })
        };
        vec![
            reg(
                "jira.board.up",
                "Previous Card on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_card(-1, cx),
                cx,
            ),
            reg(
                "jira.board.down",
                "Next Card on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_card(1, cx),
                cx,
            ),
            reg(
                "jira.board.left",
                "Previous Column on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_column(-1, cx),
                cx,
            ),
            reg(
                "jira.board.right",
                "Next Column on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_column(1, cx),
                cx,
            ),
            reg(
                "jira.board.open",
                "Open Selected Jira Card",
                Group::Navigate,
                |this, _, cx| this.board_open_selected(cx),
                cx,
            ),
            reg(
                "jira.board.moveLeft",
                "Move Jira Card Left",
                Group::Vcs,
                |this, w, cx| this.board_move_selected(-1, w, cx),
                cx,
            ),
            reg(
                "jira.board.moveRight",
                "Move Jira Card Right",
                Group::Vcs,
                |this, w, cx| this.board_move_selected(1, w, cx),
                cx,
            ),
        ]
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
        if source.is_none_or(TrackerSource::is_jira) {
            DEFAULT_JQL.to_string()
        } else {
            String::new()
        }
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

    fn watch_search(&mut self, cx: &mut Context<Self>) {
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

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let issues = self.issues(cx);
        if issues.is_empty() {
            return;
        }
        let cur = self
            .selected_key
            .as_deref()
            .and_then(|k| issues.iter().position(|i| i.key == k));
        let next = match cur {
            Some(i) => (i as isize + delta).clamp(0, issues.len() as isize - 1) as usize,
            None => 0,
        };
        self.watch_detail(issues[next].key.clone(), cx);
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.pending_choice.is_some() {
            if e.keystroke.key == "escape" {
                self.board.pending_choice = None;
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if self.jql_input.focus_handle(cx).contains_focused(window, cx)
            || self
                .board
                .filter_input
                .focus_handle(cx)
                .contains_focused(window, cx)
        {
            return;
        }
        if e.keystroke.modifiers.modified() {
            return;
        }
        if self.mode == ViewMode::Board {
            match e.keystroke.key.as_str() {
                "r" => {
                    self.refresh(cx);
                    cx.stop_propagation();
                }
                "/" => {
                    self.board
                        .filter_input
                        .update(cx, |s, cx| s.focus(window, cx));
                    cx.stop_propagation();
                }
                "o" => {
                    let url = self
                        .selected_key
                        .as_deref()
                        .and_then(|key| {
                            self.board_data(cx)
                                .and_then(|d| d.issues.into_iter().find(|i| i.key == key))
                                .map(|i| i.web_url)
                        })
                        .or_else(|| self.current_detail(cx).map(|d| d.issue.web_url));
                    if let Some(url) = url {
                        open_in_browser(url, cx);
                        cx.stop_propagation();
                    }
                }
                _ => {}
            }
            return;
        }
        match e.keystroke.key.as_str() {
            "down" | "j" => {
                self.step(1, cx);
                cx.stop_propagation();
            }
            "up" | "k" => {
                self.step(-1, cx);
                cx.stop_propagation();
            }
            "r" => {
                self.refresh(cx);
                cx.stop_propagation();
            }
            "/" => {
                self.jql_input.update(cx, |s, cx| s.focus(window, cx));
                cx.stop_propagation();
            }
            "o" => {
                if let Some(detail) = self.current_detail(cx) {
                    open_in_browser(detail.issue.web_url, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn current_detail(&self, cx: &App) -> Option<JiraIssueDetail> {
        self.detail.as_ref()?.1.read(cx).value.clone()
    }

    fn sync_avatars(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        if !self.is_jira_source() {
            return;
        }
        let mut urls: Vec<String> = Vec::new();
        if let Some(u) = &issue.reporter_avatar_url {
            urls.push(u.clone());
        }
        if let Some(u) = &issue.assignee_avatar_url {
            urls.push(u.clone());
        }
        for field in &issue.user_fields {
            for user in &field.users {
                if let Some(u) = &user.avatar_url {
                    urls.push(u.clone());
                }
            }
        }
        for comment in &issue.comments {
            if let Some(u) = &comment.author_avatar_url {
                urls.push(u.clone());
            }
        }
        for url in urls {
            if url.trim().is_empty() {
                continue;
            }
            let key: AvatarKey = (self.scope.id().clone(), self.source.clone(), url.clone());
            if self.avatars.contains_key(&key) {
                continue;
            }
            self.avatars.insert(key.clone(), AvatarState::Loading);
            let done = kernel_jira::avatar(cx, &self.scope, self.source.clone(), url);
            kernel::spawn_entity(cx, async move |this, cx| {
                let state = match done.await {
                    Ok(avatar) => ImageFormat::from_mime_type(&avatar.mime)
                        .filter(|_| !avatar.bytes.is_empty())
                        .map(|fmt| {
                            AvatarState::Ready(Arc::new(Image::from_bytes(fmt, avatar.bytes)))
                        })
                        .unwrap_or(AvatarState::Failed),
                    Err(_) => AvatarState::Failed,
                };
                let _ = this.update(cx, |this, cx| {
                    this.avatars.insert(key, state);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn render_avatar(
        &self,
        id: ElementId,
        name: &str,
        url: Option<&str>,
        cx: &App,
    ) -> Stateful<Div> {
        let t = theme(cx);
        let loaded = url.and_then(|u| {
            let key: AvatarKey = (self.scope.id().clone(), self.source.clone(), u.to_string());
            match self.avatars.get(&key) {
                Some(AvatarState::Ready(image)) => Some(image.clone()),
                _ => None,
            }
        });
        let base = div()
            .id(id)
            .aria_label(format!("{name} avatar"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::jira::avatar())
            .rounded_full()
            .overflow_hidden()
            .bg(t.card_inset);
        match loaded {
            Some(image) => base.aria_description("image").child(
                img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded_full(),
            ),
            None => base
                .aria_description("initials")
                .text_size(text::letter())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(initials(name)),
        }
    }

    fn sync_markdown(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        if issue.description.trim().is_empty() {
            self.description_md = None;
        } else {
            let desc_key = format!("{}\0{}", issue.key, issue.description);
            if self
                .description_md
                .as_ref()
                .is_none_or(|(k, _)| k != &desc_key)
            {
                let body = issue.description.clone();
                let opts = MarkdownOptions {
                    breaks: true,
                    escape_html: true,
                    ..MarkdownOptions::default()
                };
                let md = cx.new(|cx| Markdown::new(body, opts, cx));
                self.description_md = Some((desc_key, md));
            }
        }
        let wanted: Vec<(String, String)> = issue
            .comments
            .iter()
            .map(|c| {
                (
                    format!("{}\0{}\0{}", issue.key, c.id, c.body),
                    c.body.clone(),
                )
            })
            .collect();
        let same = self.comment_mds.len() == wanted.len()
            && self
                .comment_mds
                .iter()
                .zip(&wanted)
                .all(|((a, _), (b, _))| a == b);
        if !same {
            self.comment_mds = wanted
                .into_iter()
                .map(|(k, body)| {
                    let opts = MarkdownOptions {
                        breaks: true,
                        escape_html: true,
                        ..MarkdownOptions::default()
                    };
                    let md = cx.new(|cx| Markdown::new(body, opts, cx));
                    (k, md)
                })
                .collect();
        }
    }

    fn render_header(
        &self,
        sources: &[TrackerInfo],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let source_picker = (!sources.is_empty()).then(|| {
            let cur_name = sources
                .iter()
                .find(|s| Some(&s.source) == self.source.as_ref())
                .map(|s| s.label.clone())
                .unwrap_or_else(|| "Source".into());
            let mut menu = DrawnMenu::default();
            for info in sources {
                let src = info.source.clone();
                let checked = self.source.as_ref() == Some(&info.source);
                let label = info.label.clone();
                let view = cx.entity();
                menu = menu
                    .item(label, move |window, cx| {
                        view.update(cx, |this, cx| {
                            let next_default = Self::default_query_for(Some(&src));
                            let next_placeholder = Self::placeholder_for(Some(&src));
                            if this.source.as_ref().is_none_or(TrackerSource::is_jira)
                                != src.is_jira()
                            {
                                this.active_jql = next_default.clone();
                                this.jql_input.update(cx, |input, cx| {
                                    input.set_placeholder(next_placeholder, window, cx);
                                    input.set_value(next_default, window, cx);
                                });
                            }
                            this.source = Some(src.clone());
                            this.reset_page();
                            this.detail = None;
                            this.selected_key = None;
                            this.board.reset_account();
                            this.watch_search(cx);
                            if this.mode == ViewMode::Board {
                                this.ensure_board_loaded(cx);
                            }
                            cx.notify();
                        });
                    })
                    .checked(checked);
            }
            let trigger = ui::quiet_button("jira.account", format!("{cur_name} ▾"), cx)
                .test_support()
                .aria_label(cur_name);
            menu.button("jira.account.menu", trigger, window, cx)
        });
        let selected_for_tab = self.selected_key.clone();
        let source_for_tab = self.source.clone();
        let mode_view = cx.entity();
        let mode_switch = (!sources.is_empty()).then(|| {
            ui::segmented(
                "jira.mode",
                &[(ViewMode::List, "List"), (ViewMode::Board, "Board")],
                self.mode,
                move |next, window, cx| {
                    mode_view.update(cx, |this, cx| this.set_mode(next, window, cx));
                },
                cx,
            )
            .test_support()
        });
        let middle: AnyElement = if self.mode == ViewMode::Board && !sources.is_empty() {
            self.render_board_header_controls(window, cx)
        } else {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(space::SM)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .capture_action(cx.listener(|this, _: &InputEnter, _, cx| {
                            this.run_jql(cx);
                            cx.stop_propagation();
                        }))
                        .child(Input::new(&self.jql_input).id("jira.jql").small())
                        .child(ui::anchor("jira.jql")),
                )
                .child(
                    ui::button("jira.search", "Search", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|this, _, _, cx| this.run_jql(cx))),
                )
                .child(
                    ui::icon_button("jira.refresh", Icon::Refresh, cx)
                        .test_support()
                        .tooltip(|w, cx| Tooltip::new("Refresh").build(w, cx))
                        .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
                .into_any_element()
        };
        ui::band(div(), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .h(theme::forge::bar())
            .px(space::XL)
            .child(
                div()
                    .flex_none()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child("Issues"),
            )
            .children(mode_switch)
            .children(source_picker)
            .child(middle)
            .when(self.in_overlay, |d| {
                d.child(
                    ui::quiet_button("jira.openTab", "Open as tab", cx)
                        .test_support()
                        .relative()
                        .child(ui::anchor("jira.openTab"))
                        .on_hint_click(move |_, w, cx| {
                            open_as_tab(selected_for_tab.clone(), source_for_tab.clone(), w, cx);
                        }),
                )
            })
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some((search, _)) = &self.search else {
            return div().into_any_element();
        };
        let state = search.read(cx);
        if state.value.is_none() && state.loading() {
            return div()
                .id("jira.loading")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child("Loading issues…")
                .into_any_element();
        }
        if let Some(err) = &state.error
            && state.value.is_none()
        {
            return div()
                .id("jira.error")
                .test_support()
                .aria_label(err.clone())
                .p(space::XL)
                .text_color(t.error)
                .child(err.clone())
                .into_any_element();
        }
        let Some(page) = &state.value else {
            return div().into_any_element();
        };
        if page.issues.is_empty() {
            return div()
                .id("jira.empty")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child("No issues match this query.")
                .into_any_element();
        }
        let selected = self.selected_key.as_deref();
        let rows = page.issues.iter().enumerate().map(|(i, issue)| {
            let is_selected = selected == Some(issue.key.as_str());
            let key = issue.key.clone();
            let ink = status_color(issue.status_category, cx);
            let bg = status_bg(issue.status_category, cx);
            let mut meta_parts = Vec::new();
            if !issue.issue_type.is_empty() {
                meta_parts.push(issue.issue_type.clone());
            }
            if let Some(p) = &issue.priority {
                meta_parts.push(p.clone());
            }
            if let Some(a) = &issue.assignee {
                meta_parts.push(a.clone());
            }
            let tip = SharedString::from(if meta_parts.is_empty() {
                format!("{} · {}", issue.key, issue.summary)
            } else {
                format!(
                    "{} · {} — {}",
                    issue.key,
                    issue.summary,
                    meta_parts.join(" · ")
                )
            });
            let aria = format!("{} {} ({})", issue.key, issue.summary, issue.status);
            ui::row(("jira.row", i), is_selected, cx)
                .test_support()
                .role(Role::ListItem)
                .aria_label(aria)
                .aria_description(tip.clone())
                .aria_selected(is_selected)
                .tooltip(move |window, cx| {
                    let tip = tip.clone();
                    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                        .build(window, cx)
                })
                .flex_col()
                .items_stretch()
                .gap(space::XXS)
                .mx(space::SM)
                .mb(space::XXS)
                .py(space::XS)
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    this.watch_detail(key.clone(), cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono(cx))
                                .text_size(text::small())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.accent)
                                .child(issue.key.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(space::SM)
                                .rounded(radius::BADGE)
                                .bg(bg)
                                .text_size(text::label())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ink)
                                .child(issue.status.clone()),
                        )
                        .when(issue.updated > 0, |d| {
                            let when = ago(issue.updated, now());
                            d.child(
                                div()
                                    .flex_none()
                                    .ml_auto()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(when.clone().test_text(when)),
                            )
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::body())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.fg)
                        .child(issue.summary.clone()),
                )
        });

        let page_len = page.issues.len() as u32;
        let next_cursor = page.next_cursor.clone();
        let has_prev = !self.page_history.is_empty();
        let has_next = next_cursor.is_some();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("jira.list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py(space::SM)
                    .children(rows),
            )
            .when(has_prev || has_next, |d| {
                let showing = match page.total {
                    Some(total) => format!(
                        "{}–{} of {total}",
                        self.page_offset + 1,
                        self.page_offset as usize + page.issues.len(),
                    ),
                    None => format!(
                        "{}–{}",
                        self.page_offset + 1,
                        self.page_offset as usize + page.issues.len(),
                    ),
                };
                d.child(
                    div()
                        .id("jira.pager")
                        .test_support()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .px(space::MD)
                        .py(space::SM)
                        .border_t_1()
                        .border_color(t.line)
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(showing)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::XS)
                                .when(has_prev, |r| {
                                    r.child(
                                        ui::quiet_button("jira.prevPage", "Prev", cx)
                                            .test_support()
                                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                                if let Some((offset, cur)) = this.page_history.pop()
                                                {
                                                    this.page_offset = offset;
                                                    this.cursor = cur;
                                                }
                                                this.watch_search(cx);
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(has_next, |r| {
                                    r.child(
                                        ui::quiet_button("jira.nextPage", "Next", cx)
                                            .test_support()
                                            .on_hint_click(cx.listener(move |this, _, _, cx| {
                                                this.page_history
                                                    .push((this.page_offset, this.cursor.clone()));
                                                this.page_offset += page_len.max(1);
                                                this.cursor = next_cursor.clone();
                                                this.watch_search(cx);
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_detail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let Some(((_, _, key), detail_res)) = &self.detail else {
            return div()
                .id("jira.detail.empty")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child("Select an issue to view details.")
                .into_any_element();
        };
        let key = key.clone();
        let (value, error, loading) = {
            let r = detail_res.read(cx);
            (r.value.clone(), r.error.clone(), r.loading())
        };
        if value.is_none() && loading {
            return div()
                .id("jira.detail.loading")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child(format!("Loading {key}…"))
                .into_any_element();
        }
        if let Some(err) = error
            && value.is_none()
        {
            return div()
                .id("jira.detail.error")
                .test_support()
                .p(space::XL)
                .text_color(t.error)
                .child(err)
                .into_any_element();
        }
        let Some(detail) = value else {
            return div().into_any_element();
        };
        let issue = detail.issue;
        self.sync_markdown(&issue, cx);
        self.sync_avatars(&issue, cx);

        let ink = status_color(issue.status_category, cx);
        let bg = status_bg(issue.status_category, cx);

        let transition_menu = (!detail.transitions.is_empty()).then(|| {
            let mut menu = DrawnMenu::default();
            for tr in &detail.transitions {
                let sc = self.scope.clone();
                let src = self.source.clone();
                let k = issue.key.clone();
                let to = transition_target(src.as_ref(), tr);
                let tname = tr.name.clone();
                menu = menu.item(tr.name.clone(), move |_, cx| {
                    apply_transition(
                        sc.clone(),
                        src.clone(),
                        k.clone(),
                        to.clone(),
                        tname.clone(),
                        cx,
                    );
                });
            }
            let trigger = ui::quiet_button("jira.transition", "Transition ▾", cx)
                .test_support()
                .aria_label("Transition issue");
            menu.button("jira.transition.menu", trigger, window, cx)
        });

        let mut meta = vec![format!("Project: {}", issue.project)];
        if !issue.issue_type.is_empty() {
            meta.push(format!("Type: {}", issue.issue_type));
        }
        if let Some(p) = &issue.priority {
            meta.push(format!("Priority: {p}"));
        }

        let mut people_rows: Vec<(String, Vec<Person>)> = Vec::new();
        if let Some(name) = &issue.reporter {
            people_rows.push((
                "Reporter".into(),
                vec![Person {
                    name: name.clone(),
                    avatar_url: issue.reporter_avatar_url.clone(),
                }],
            ));
        }
        people_rows.push((
            "Assignee".into(),
            issue
                .assignee
                .as_ref()
                .map(|name| {
                    vec![Person {
                        name: name.clone(),
                        avatar_url: issue.assignee_avatar_url.clone(),
                    }]
                })
                .unwrap_or_default(),
        ));
        for field in &issue.user_fields {
            if !field.users.is_empty() {
                people_rows.push((field.name.clone(), field.users.clone()));
            }
        }
        let people_els: Vec<AnyElement> = people_rows
            .into_iter()
            .enumerate()
            .map(|(row_ix, (role, people))| {
                let aria = if people.is_empty() {
                    format!("{role}: Unassigned")
                } else {
                    let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
                    format!("{role}: {}", names.join(", "))
                };
                let value: AnyElement = if people.is_empty() {
                    div()
                        .text_color(t.muted)
                        .child("Unassigned")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap(space::SM)
                        .children(people.into_iter().enumerate().map(|(u_ix, person)| {
                            let avatar_id = ElementId::from(SharedString::from(format!(
                                "jira.detail.avatar.{row_ix}.{u_ix}"
                            )));
                            div()
                                .flex()
                                .items_center()
                                .gap(space::XS)
                                .min_w_0()
                                .child(
                                    self.render_avatar(
                                        avatar_id,
                                        &person.name,
                                        person.avatar_url.as_deref(),
                                        cx,
                                    )
                                    .test_support(),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(t.fg)
                                        .child(person.name),
                                )
                        }))
                        .into_any_element()
                };
                div()
                    .id(("jira.detail.person", row_ix))
                    .test_support()
                    .aria_label(aria)
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .text_size(text::small())
                    .child(
                        div()
                            .flex_none()
                            .w(theme::jira::person_label())
                            .truncate()
                            .text_color(t.muted)
                            .child(role),
                    )
                    .child(value)
                    .into_any_element()
            })
            .collect();

        let (i_branch, i_session, i_chat, i_mission, url) = (
            issue.clone(),
            issue.clone(),
            issue.clone(),
            issue.clone(),
            issue.web_url.clone(),
        );
        let desc_md = self.description_md.as_ref().map(|(_, md)| md.clone());
        let now = now();
        let comment_views: Vec<_> = issue
            .comments
            .iter()
            .zip(self.comment_mds.iter())
            .enumerate()
            .map(|(i, (c, (_, md)))| {
                let avatar = self
                    .render_avatar(
                        ElementId::from(SharedString::from(format!("jira.comment.avatar.{i}"))),
                        &c.author,
                        c.author_avatar_url.as_deref(),
                        cx,
                    )
                    .test_support();
                let when = (c.created > 0).then(|| ago(c.created, now));
                (avatar, c.author.clone(), when, md.clone())
            })
            .collect();

        let action_h = theme::segment::height();
        let secondary = |id: &'static str, label: &'static str, title: &'static str| {
            ui::titled(ui::button(id, label, cx), title)
                .test_support()
                .h(action_h)
                .px(space::MD)
                .bg(t.card)
        };

        div()
            .id("jira.detail")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p(space::XL)
            .gap(space::LG)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .min_w_0()
                    .child(
                        div()
                            .id("jira.detail.key")
                            .test_support()
                            .aria_label(issue.key.clone())
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.accent)
                            .child(issue.key.clone()),
                    )
                    .child(
                        div()
                            .id("jira.detail.status")
                            .test_support()
                            .aria_label(issue.status.clone())
                            .min_w_0()
                            .truncate()
                            .px(space::SM)
                            .py(space::XXS)
                            .rounded(radius::BADGE)
                            .bg(bg)
                            .text_size(text::label())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(issue.status.clone()),
                    )
                    .children(transition_menu)
                    .when(!url.is_empty(), |d| {
                        d.child(
                            ui::titled(
                                ui::icon_button(
                                    "jira.openBrowser",
                                    Icon::External.size(theme::control::SMALL_ICON),
                                    cx,
                                ),
                                "Open in browser",
                            )
                            .ml_auto()
                            .test_support()
                            .on_hint_click(move |_, _, cx| open_in_browser(url.clone(), cx)),
                        )
                    }),
            )
            .child(
                div()
                    .id("jira.detail.summary")
                    .test_support()
                    .aria_label(issue.summary.clone())
                    .text_size(text::page())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(issue.summary.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .children(meta.into_iter().enumerate().map(|(i, part)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .when(i > 0, |d| d.child("·"))
                            .child(part)
                    })),
            )
            .child(
                div()
                    .id("jira.detail.actions")
                    .test_support()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::primary_button("jira.askAgent", "Ask agent", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Ask agent")
                            .h(action_h)
                            .px(space::LG)
                            .on_hint_click(move |_, w, cx| {
                                ask_agent_for_issue(i_chat.clone(), w, cx);
                            }),
                    )
                    .child(
                        secondary("jira.createBranch", "Branch", "Create branch").on_hint_click(
                            move |_, w, cx| {
                                create_branch_for_issue(i_branch.clone(), w, cx);
                            },
                        ),
                    )
                    .child(
                        secondary("jira.newSession", "Session", "New session").on_hint_click(
                            move |_, w, cx| {
                                new_session_for_issue(i_session.clone(), w, cx);
                            },
                        ),
                    )
                    .child(
                        secondary("jira.startMission", "Mission", "Start mission").on_hint_click(
                            move |_, w, cx| {
                                start_mission_for_issue(i_mission.clone(), w, cx);
                            },
                        ),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("jira.detail.people")
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::MD)
                    .children(people_els),
            )
            .when_some(desc_md, |d, md| {
                d.child(
                    div()
                        .id("jira.detail.description")
                        .test_support()
                        .pt(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .child(md),
                )
            })
            .when(!comment_views.is_empty(), |d| {
                d.child(
                    div()
                        .id("jira.detail.comments")
                        .test_support()
                        .flex()
                        .flex_col()
                        .gap(space::MD)
                        .pt(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .child(
                            div()
                                .text_size(text::heading())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(format!("Comments ({})", comment_views.len())),
                        )
                        .children(comment_views.into_iter().map(|(avatar, author, when, md)| {
                            div()
                                .flex()
                                .flex_col()
                                .gap(space::XS)
                                .p(space::MD)
                                .rounded(radius::ITEM)
                                .bg(t.card)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(space::SM)
                                        .text_size(text::small())
                                        .child(avatar)
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.fg)
                                                .child(author),
                                        )
                                        .when_some(when, |d, when| {
                                            d.child(
                                                div()
                                                    .text_color(t.muted)
                                                    .child(when.clone().test_text(when)),
                                            )
                                        }),
                                )
                                .child(md)
                        })),
                )
            })
            .into_any_element()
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
        let t = theme(cx);
        let sources = self.sources(cx);
        let body = if sources.is_empty() && self.sources_loading(cx) {
            div()
                .id("jira.loading")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child("Loading trackers…")
                .into_any_element()
        } else if sources.is_empty() {
            div()
                .id("jira.setup")
                .test_support()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::MD)
                .p(space::XL)
                .child(
                    div().text_color(t.muted).child(
                        "No issue tracker configured. Add a Jira account in Settings › Accounts or enable a tracker plugin in Settings › Plugins.",
                    ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .child(
                            ui::button("jira.openSettings", "Open Accounts", cx)
                                .test_support()
                                .on_hint_click(|_, w, cx| {
                                    ui::overlay::close(w, cx);
                                    settings::open(cx, "accounts");
                                }),
                        )
                        .child(
                            ui::quiet_button("jira.openPlugins", "Open Plugins", cx)
                                .test_support()
                                .on_hint_click(|_, w, cx| {
                                    ui::overlay::close(w, cx);
                                    settings::open(cx, "plugins");
                                }),
                        ),
                )
                .into_any_element()
        } else if self.mode == ViewMode::Board {
            self.render_board(window, cx)
        } else {
            let list = self.render_list(cx);
            let detail = self.render_detail(window, cx);
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    ui::pane(
                        "jira.list",
                        ui::Edge::Right,
                        f32::from(ui::theme::room::LEFT),
                        200.,
                        640.,
                    )
                    .named("Issues list divider")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .border_r_1()
                    .border_color(t.line)
                    .child(list),
                )
                .child(detail)
                .into_any_element()
        };
        div()
            .id("jira.view")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.render_header(&sources, window, cx))
            .child(body)
    }
}
