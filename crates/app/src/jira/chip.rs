//! Reusable interactive Jira issue chip, lazy per-key cache, and top-bar branch chip.

use std::collections::{BTreeMap, HashSet};

use detached_core::capped::CapMap;
use detached_core::tracker::{StatusCategory, TrackerSource, extract_keys};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder,
};
use kernel::calls::{JiraIssueDetail, Scope, ScopeId};
use kernel::jira as kernel_jira;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::{self, DrawnMenu, radius, space, text, theme, theme::mono};

use super::{
    apply_transition, open_in_browser, open_issue, status_bg, status_color, transition_target,
};

#[derive(Clone, Default)]
pub(crate) struct JiraChipState {
    pub detail: Option<JiraIssueDetail>,
    pub source: Option<TrackerSource>,
    pub loading: bool,
    pub error: Option<String>,
}

const ISSUE_CAP: usize = 128;

/// Lazy per-key cache of tracker projects and issue details for any view rendering issue chips.
#[derive(Default)]
pub(crate) struct JiraKeyCache {
    scope: Option<ScopeId>,
    projects: Option<Interest<BTreeMap<String, TrackerSource>>>,
    issues: CapMap<String, (Option<TrackerSource>, Interest<JiraIssueDetail>), ISSUE_CAP>,
}

impl JiraKeyCache {
    pub fn sync<V: 'static>(&mut self, scope: &Scope, cx: &mut Context<V>) {
        if self.scope.as_ref() != Some(scope.id()) {
            self.scope = Some(scope.id().clone());
            self.projects = None;
            self.issues.clear();
        }
        if !kernel_jira::has_sources(cx, scope.id()) {
            self.projects = None;
            self.issues.clear();
            return;
        }
        if self.projects.is_none() {
            let res = kernel_jira::projects(cx, scope.clone());
            self.projects = Some(Interest::shared_view(res, cx));
        }
    }

    pub fn known_projects(&self, cx: &App) -> Option<HashSet<String>> {
        let map = self.projects.as_ref()?.read(cx).value.as_ref()?;
        Some(map.keys().cloned().collect())
    }

    pub fn source_for(&self, key: &str, cx: &App) -> Option<TrackerSource> {
        let project = key.split('-').next()?;
        self.projects
            .as_ref()?
            .read(cx)
            .value
            .as_ref()?
            .get(project)
            .cloned()
    }

    /// Read-only key detection across `texts` against cached known projects.
    pub fn detect_key<'a>(
        &self,
        texts: impl IntoIterator<Item = &'a str>,
        cx: &App,
    ) -> Option<String> {
        let known = self.known_projects(cx)?;
        texts
            .into_iter()
            .find_map(|text| extract_keys(text, &known).into_iter().next())
    }

    pub fn has_key(&self, key: &str, cx: &App) -> bool {
        let source = self.source_for(key, cx);
        self.issues
            .get(key)
            .is_some_and(|(cached, _)| *cached == source)
    }

    /// Detects the first known Jira key across `texts` and lazily ensures its detail Resource.
    pub fn key_for<'a, V: 'static>(
        &mut self,
        scope: &Scope,
        texts: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<V>,
    ) -> Option<(String, JiraChipState)> {
        self.sync(scope, cx);
        let key = self.detect_key(texts, cx)?;
        let state = self.ensure_key(scope, &key, cx);
        Some((key, state))
    }

    pub fn ensure_key<V: 'static>(
        &mut self,
        scope: &Scope,
        key: &str,
        cx: &mut Context<V>,
    ) -> JiraChipState {
        let source = self.source_for(key, cx);
        if self
            .issues
            .get(key)
            .is_none_or(|(cached, _)| *cached != source)
        {
            let res = kernel_jira::issue(cx, scope.clone(), source.clone(), key.to_string());
            self.issues
                .insert(key.to_string(), (source, Interest::shared_view(res, cx)));
        }
        self.state(key, cx)
    }

    /// Read-only lookup without starting a load (for pure render helpers).
    pub fn state(&self, key: &str, cx: &App) -> JiraChipState {
        let source = self.source_for(key, cx);
        match self.issues.get(key) {
            Some((cached, interest)) if *cached == source => {
                let r = interest.read(cx);
                JiraChipState {
                    detail: r.value.clone(),
                    source,
                    loading: r.loading(),
                    error: r.error.clone(),
                }
            }
            _ => JiraChipState {
                detail: None,
                source,
                loading: true,
                error: None,
            },
        }
    }
}

/// Interactive Jira chip: shows `<KEY>` + status colored by status category; hover shows tooltip,
/// click opens a menu with summary, assignee, status, Open in Jira, Open in Jira app & transitions.
pub(crate) fn issue_chip(
    id: impl Into<ElementId>,
    key: &str,
    state: &JiraChipState,
    scope: Scope,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let t = theme(cx);
    let id = id.into();
    let menu_id = SharedString::from(format!("{id}.menu"));
    let detail = state.detail.as_ref();
    let cat = detail.map_or(StatusCategory::Unknown, |d| d.issue.status_category);
    let ink = status_color(cat, cx);
    let bg = status_bg(cat, cx);

    let (status_label, tip, aria) = match detail {
        Some(d) => {
            let assignee = d.issue.assignee.as_deref().unwrap_or("Unassigned");
            let tip = format!(
                "{}: {} · {} · {}",
                d.issue.key, d.issue.summary, d.issue.status, assignee
            );
            let aria = format!("{} {}", d.issue.key, d.issue.status);
            (Some(d.issue.status.clone()), tip, aria)
        }
        None => match &state.error {
            Some(err) if !state.loading => (
                None,
                format!("{key} · {err}"),
                format!("{key} error: {err}"),
            ),
            _ => (None, format!("{key} · Loading…"), key.to_string()),
        },
    };

    let mut menu = DrawnMenu::default();
    if let Some(d) = detail {
        let assignee = d.issue.assignee.as_deref().unwrap_or("Unassigned");
        let info = div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .px(space::MD)
            .py(space::XS)
            .max_w(ui::theme::control::modal_button_max())
            .child(
                div()
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(format!("{}: {}", d.issue.key, d.issue.summary)),
            )
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(format!("{} · {}", d.issue.status, assignee)),
            );
        menu = menu.child(info).separator();
        let url = d.issue.web_url.clone();
        menu = menu.item("Open in browser", move |_, cx| {
            open_in_browser(url.clone(), cx);
        });
    } else if let Some(err) = &state.error
        && !state.loading
    {
        menu = menu
            .child(
                div()
                    .px(space::MD)
                    .py(space::XS)
                    .max_w(ui::theme::control::modal_button_max())
                    .text_size(text::label())
                    .text_color(t.error)
                    .child(err.clone()),
            )
            .separator();
    }
    let open_key = key.to_string();
    let open_source = state.source.clone();
    menu = menu.item("Open in Issues", move |window, cx| {
        open_issue(open_key.clone(), open_source.clone(), window, cx);
    });
    if let Some(d) = detail
        && !d.transitions.is_empty()
    {
        menu = menu.separator().section("Move to");
        for tr in &d.transitions {
            let sc = scope.clone();
            let src = state.source.clone();
            let k = d.issue.key.clone();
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
    }

    let trigger = ui::pressable_shrink(id)
        .test_support()
        .role(Role::Button)
        .aria_label(aria)
        .aria_description(tip.clone())
        .h(ui::theme::room::chip())
        .px(space::SM)
        .gap(space::XS)
        .rounded(radius::BADGE)
        .bg(bg)
        .border_1()
        .border_color(ink.opacity(0.4))
        .text_size(text::label())
        .hover(|s| s.bg(t.hover))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(key.to_string()),
        )
        .when_some(status_label, |d, status| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .max_w(ui::theme::control::repo_chip_max())
                    .text_color(t.muted)
                    .child(status),
            )
        });

    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(menu.button(menu_id, trigger, window, cx))
}

/// Compact chip for a local/remote git branch linked to a Jira issue on a board card.
pub(crate) fn branch_link_chip(
    id: impl Into<ElementId>,
    branch: &str,
    repo_name: &str,
    cx: &App,
) -> Div {
    let t = theme(cx);
    let label = branch.to_string();
    let tip = format!("{repo_name} · {branch}");
    div().flex_none().child(
        div()
            .id(id)
            .test_support()
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(space::XS)
            .h(ui::theme::room::chip())
            .px(space::SM)
            .rounded(radius::BADGE)
            .bg(t.card_inset)
            .border_1()
            .border_color(t.line)
            .text_size(text::label())
            .text_color(t.muted)
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .child(ui::Icon::Branch.size(ui::theme::control::SMALL_ICON))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .max_w(ui::theme::control::repo_chip_max())
                    .font_family(mono(cx))
                    .child(label),
            ),
    )
}

/// Clickable chip for a merge request linked to a Jira issue on a board card.
pub(crate) fn mr_link_chip(
    id: impl Into<ElementId>,
    repo: String,
    number: u64,
    label: String,
    title: String,
    cx: &App,
) -> Div {
    let t = theme(cx);
    let tip = format!("{label} {title}");
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            ui::pressable_shrink(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .h(ui::theme::room::chip())
                .px(space::SM)
                .gap(space::XS)
                .rounded(radius::BADGE)
                .bg(t.card_inset)
                .border_1()
                .border_color(t.accent.opacity(0.4))
                .text_size(text::label())
                .text_color(t.accent)
                .hover(|s| s.bg(t.hover))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .on_click(move |_, w, cx| {
                    ui::overlay::close(w, cx);
                    crate::forge::show_mr(cx, w, repo.clone(), number);
                })
                .child(ui::Icon::Mr.size(ui::theme::control::SMALL_ICON))
                .child(div().flex_none().font_family(mono(cx)).child(label)),
        )
}

/// Top-bar Jira chip placed right next to the current branch pill.
pub(super) struct BranchJiraChip {
    cache: JiraKeyCache,
    _workspace: Subscription,
    _settings: Subscription,
}

impl BranchJiraChip {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |_, cx| cx.notify());
        let _settings = cx.observe(&Settings::global(cx), |_, _, cx| cx.notify());
        Self {
            cache: JiraKeyCache::default(),
            _workspace,
            _settings,
        }
    }
}

impl Render for BranchJiraChip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let Some(current) = w.session_current() else {
            self.cache.issues.clear();
            return div().hidden().into_any_element();
        };
        let Some(st) = Repo::get(cx, current).and_then(Repo::status).cloned() else {
            self.cache.issues.clear();
            return div().hidden().into_any_element();
        };
        let branch = st.branch.as_deref().unwrap_or_default();
        let subject = st
            .last_commit
            .as_ref()
            .map(|c| c.subject.as_str())
            .unwrap_or_default();
        let Some((key, state)) = self.cache.key_for(&scope, [branch, subject], cx) else {
            self.cache.issues.clear();
            return div().hidden().into_any_element();
        };
        self.cache.issues.retain(|k, _| *k == key);
        issue_chip("branch.jira", &key, &state, scope, window, cx).into_any_element()
    }
}
