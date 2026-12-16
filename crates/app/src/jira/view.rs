//! The Jira screen & dock app: JQL search, keyboard-navigable issue list, and issue detail pane.

use detached_core::jira::{self, DEFAULT_JQL, JiraAccount, JiraIssue, JiraSearchPage};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Enter as InputEnter, Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{JiraIssueDetail, Scope, ScopeId};
use kernel::jira as kernel_jira;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use render::{Markdown, MarkdownOptions};
use ui::key_hints::HintClick;
use ui::{self, DrawnMenu, Icon, radius, space, text, theme, theme::mono};

use super::{
    apply_transition, ask_agent_for_issue, create_branch_for_issue, new_session_for_issue,
    open_as_tab, open_in_browser, start_mission_for_issue, status_bg, status_color,
};
use crate::settings;
use crate::util::{ago, now};

const PAGE_SIZE: u32 = 50;

type DetailKey = (ScopeId, Option<String>, String);

pub struct JiraView {
    scope: Scope,
    account_id: Option<String>,
    jql_input: Entity<InputState>,
    active_jql: String,
    start_at: u32,
    page_token: Option<String>,
    page_history: Vec<(u32, Option<String>)>,
    search: Option<(Interest<JiraSearchPage>, Subscription)>,
    selected_key: Option<String>,
    detail: Option<(DetailKey, Interest<JiraIssueDetail>)>,
    description_md: Option<(String, Entity<Markdown>)>,
    comment_mds: Vec<(String, Entity<Markdown>)>,
    focus: FocusHandle,
    in_overlay: bool,
    _settings: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl JiraView {
    pub fn new(
        initial_key: Option<String>,
        initial_account: Option<String>,
        in_overlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let jql_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("JQL (default: my open issues)")
                .default_value(DEFAULT_JQL)
        });
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| this.sync(cx)),
            cx.subscribe_in(&jql_input, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.run_jql(cx);
                }
            }),
        ];
        let scope = Workspace::get(cx).scope().clone();
        let _settings = Settings::entity_in(cx, scope.id())
            .map(|e| cx.observe(&e, |this, _, cx| this.sync(cx)));
        let mut this = Self {
            scope,
            account_id: initial_account,
            jql_input,
            active_jql: DEFAULT_JQL.to_string(),
            start_at: 0,
            page_token: None,
            page_history: Vec::new(),
            search: None,
            selected_key: initial_key,
            detail: None,
            description_md: None,
            comment_mds: Vec::new(),
            focus,
            in_overlay,
            _settings,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn accounts(&self, cx: &App) -> Vec<JiraAccount> {
        Settings::in_scope(cx, self.scope.id())
            .map(|s| jira::config_from(s).accounts)
            .unwrap_or_default()
    }

    fn reset_page(&mut self) {
        self.start_at = 0;
        self.page_token = None;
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
        let accounts = self.accounts(cx);
        let prev_account = self.account_id.clone();
        if self
            .account_id
            .as_ref()
            .is_none_or(|id| !accounts.iter().any(|a| a.id == *id))
        {
            self.account_id = accounts.first().map(|a| a.id.clone());
        }
        let account_changed = self.account_id != prev_account;
        if accounts.is_empty() {
            self.search = None;
            self.detail = None;
            self.reset_page();
            cx.notify();
            return;
        }
        if scope_changed || account_changed || self.search.is_none() {
            if scope_changed || account_changed {
                self.reset_page();
                self.detail = None;
            }
            self.watch_search(cx);
            if let Some(key) = self.selected_key.clone() {
                self.watch_detail(key, cx);
            }
        }
        cx.notify();
    }

    fn watch_search(&mut self, cx: &mut Context<Self>) {
        if self.accounts(cx).is_empty() {
            self.search = None;
            return;
        }
        let res = kernel_jira::search(
            cx,
            self.scope.clone(),
            self.account_id.clone(),
            self.active_jql.clone(),
            self.start_at,
            self.page_token.clone(),
        );
        let watch = cx.observe(&res, |this, res, cx| {
            if this.selected_key.is_none()
                && let Some(first) = res.read(cx).value.as_ref().and_then(|p| p.issues.first())
            {
                this.watch_detail(first.key.clone(), cx);
            }
        });
        let first = (self.selected_key.is_none())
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

    fn watch_detail(&mut self, key: String, cx: &mut Context<Self>) {
        self.selected_key = Some(key.clone());
        if self.accounts(cx).is_empty() {
            self.detail = None;
            return;
        }
        let target: DetailKey = (
            self.scope.id().clone(),
            self.account_id.clone(),
            key.clone(),
        );
        if self.detail.as_ref().is_some_and(|(id, _)| id == &target) {
            return;
        }
        let res = kernel_jira::issue(cx, self.scope.clone(), self.account_id.clone(), key);
        self.detail = Some((target, Interest::view(res, cx)));
        self.description_md = None;
        self.comment_mds.clear();
        cx.notify();
    }

    fn run_jql(&mut self, cx: &mut Context<Self>) {
        let jql = self.jql_input.read(cx).value().trim().to_string();
        self.active_jql = if jql.is_empty() {
            DEFAULT_JQL.to_string()
        } else {
            jql
        };
        self.reset_page();
        self.watch_search(cx);
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some((search, _)) = &self.search {
            search.refresh(cx);
        }
        if let Some((_, detail)) = &self.detail {
            detail.refresh(cx);
        }
    }

    fn issues(&self, cx: &App) -> Vec<JiraIssue> {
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
        if self.jql_input.focus_handle(cx).contains_focused(window, cx) {
            return;
        }
        if e.keystroke.modifiers.modified() {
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

    fn sync_markdown(&mut self, issue: &JiraIssue, cx: &mut Context<Self>) {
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
        accounts: &[JiraAccount],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let account_picker = (accounts.len() > 1).then(|| {
            let cur_name = accounts
                .iter()
                .find(|a| Some(&a.id) == self.account_id.as_ref())
                .map(|a| {
                    if a.label.is_empty() {
                        a.base_url.clone()
                    } else {
                        a.label.clone()
                    }
                })
                .unwrap_or_else(|| "Account".into());
            let mut menu = DrawnMenu::default();
            for acc in accounts {
                let id = acc.id.clone();
                let checked = self.account_id.as_deref() == Some(acc.id.as_str());
                let label = if acc.label.is_empty() {
                    acc.base_url.clone()
                } else {
                    acc.label.clone()
                };
                let view = cx.entity();
                menu = menu
                    .item(label, move |_, cx| {
                        view.update(cx, |this, cx| {
                            this.account_id = Some(id.clone());
                            this.reset_page();
                            this.detail = None;
                            this.selected_key = None;
                            this.watch_search(cx);
                            cx.notify();
                        });
                    })
                    .checked(checked);
            }
            let trigger = ui::quiet_button("jira.account", cur_name, cx).test_support();
            menu.button("jira.account.menu", trigger, window, cx)
        });
        let selected_for_tab = self.selected_key.clone();
        let account_for_tab = self.account_id.clone();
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
                    .child("Jira"),
            )
            .children(account_picker)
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
            .when(self.in_overlay, |d| {
                d.child(
                    ui::quiet_button("jira.openTab", "Open as tab", cx)
                        .test_support()
                        .relative()
                        .child(ui::anchor("jira.openTab"))
                        .on_hint_click(move |_, w, cx| {
                            open_as_tab(selected_for_tab.clone(), account_for_tab.clone(), w, cx);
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
            let aria = format!("{} {} ({})", issue.key, issue.summary, issue.status);
            ui::row(("jira.row", i), is_selected, cx)
                .test_support()
                .role(Role::ListItem)
                .aria_label(aria)
                .aria_selected(is_selected)
                .flex_col()
                .items_stretch()
                .gap(space::XXS)
                .mx(space::SM)
                .mb(space::XXS)
                .py(space::SM)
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
                        .child(
                            div()
                                .flex_none()
                                .ml_auto()
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(ago(issue.updated, now())),
                        ),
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
                .when(!meta_parts.is_empty(), |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(meta_parts.join(" · ")),
                    )
                })
        });

        let page_len = page.issues.len() as u32;
        let next_token = page.next_page_token.clone();
        let has_prev = !self.page_history.is_empty() || page.start_at > 0;
        let has_next = next_token.is_some()
            || page
                .total
                .is_some_and(|total| (page.start_at as usize + page.issues.len()) < total as usize);
        let showing = match page.total {
            Some(total) => format!(
                "{}–{} of {total}",
                page.start_at + 1,
                page.start_at as usize + page.issues.len(),
            ),
            None => format!(
                "{}–{}",
                page.start_at + 1,
                page.start_at as usize + page.issues.len(),
            ),
        };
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
            .child(
                div()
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
                    .when(has_prev || has_next, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::XS)
                                .when(has_prev, |r| {
                                    r.child(
                                        ui::quiet_button("jira.prevPage", "Prev", cx)
                                            .test_support()
                                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                                if let Some((start_at, tok)) =
                                                    this.page_history.pop()
                                                {
                                                    this.start_at = start_at;
                                                    this.page_token = tok;
                                                } else {
                                                    this.start_at =
                                                        this.start_at.saturating_sub(PAGE_SIZE);
                                                    this.page_token = None;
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
                                                    .push((this.start_at, this.page_token.clone()));
                                                this.start_at += page_len.max(1);
                                                this.page_token = next_token.clone();
                                                this.watch_search(cx);
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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

        let ink = status_color(issue.status_category, cx);
        let bg = status_bg(issue.status_category, cx);

        let transition_menu = (!detail.transitions.is_empty()).then(|| {
            let mut menu = DrawnMenu::default();
            for tr in &detail.transitions {
                let sc = self.scope.clone();
                let acc = self.account_id.clone();
                let k = issue.key.clone();
                let tid = tr.id.clone();
                let tname = tr.name.clone();
                menu = menu.item(tr.name.clone(), move |_, cx| {
                    apply_transition(
                        sc.clone(),
                        acc.clone(),
                        k.clone(),
                        tid.clone(),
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
        meta.push(format!(
            "Assignee: {}",
            issue.assignee.as_deref().unwrap_or("Unassigned")
        ));
        if let Some(r) = &issue.reporter {
            meta.push(format!("Reporter: {r}"));
        }

        let (i_branch, i_session, i_chat, i_mission, url) = (
            issue.clone(),
            issue.clone(),
            issue.clone(),
            issue.clone(),
            issue.web_url.clone(),
        );
        let desc_md = self.description_md.as_ref().map(|(_, md)| md.clone());
        let comment_views: Vec<_> = issue
            .comments
            .iter()
            .zip(self.comment_mds.iter())
            .map(|(c, (_, md))| (c.author.clone(), ago(c.created, now()), md.clone()))
            .collect();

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
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .id("jira.detail.key")
                            .test_support()
                            .aria_label(issue.key.clone())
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
                            .px(space::SM)
                            .py(space::XXS)
                            .rounded(radius::BADGE)
                            .bg(bg)
                            .text_size(text::label())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(issue.status.clone()),
                    )
                    .children(transition_menu),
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
                    .gap(space::MD)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(meta.join(" · ")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::button("jira.createBranch", "Create branch", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| {
                                create_branch_for_issue(i_branch.clone(), w, cx);
                            }),
                    )
                    .child(
                        ui::button("jira.newSession", "New session", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| {
                                new_session_for_issue(i_session.clone(), w, cx);
                            }),
                    )
                    .child(
                        ui::primary_button("jira.askAgent", "Ask agent", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| {
                                ask_agent_for_issue(i_chat.clone(), w, cx);
                            }),
                    )
                    .child(
                        ui::button("jira.startMission", "Start mission", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| {
                                start_mission_for_issue(i_mission.clone(), w, cx);
                            }),
                    )
                    .child(
                        ui::quiet_button("jira.openBrowser", "Open in browser", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| open_in_browser(url.clone(), cx)),
                    ),
            )
            .child(
                div()
                    .id("jira.detail.description")
                    .test_support()
                    .pt(space::MD)
                    .border_t_1()
                    .border_color(t.line)
                    .child(match desc_md {
                        Some(md) if !issue.description.trim().is_empty() => md.into_any_element(),
                        _ => div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child("No description.")
                            .into_any_element(),
                    }),
            )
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
                        .children(comment_views.into_iter().map(|(author, when, md)| {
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
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.fg)
                                                .child(author),
                                        )
                                        .child(div().text_color(t.muted).child(when)),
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
        let t = theme(cx);
        let accounts = self.accounts(cx);
        let body = if accounts.is_empty() {
            div()
                .id("jira.setup")
                .test_support()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::MD)
                .p(space::XL)
                .child(
                    div()
                        .text_color(t.muted)
                        .child("No Jira account configured. Add one in Settings › Accounts."),
                )
                .child(
                    ui::button("jira.openSettings", "Open Settings", cx)
                        .test_support()
                        .on_hint_click(|_, w, cx| {
                            ui::overlay::close(w, cx);
                            settings::open(cx, "accounts");
                        }),
                )
                .into_any_element()
        } else {
            let list = self.render_list(cx);
            let detail = self.render_detail(window, cx);
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    div()
                        .w(ui::theme::room::LEFT)
                        .flex_none()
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
            .child(self.render_header(&accounts, window, cx))
            .child(body)
    }
}
