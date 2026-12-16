use std::collections::{HashMap, HashSet};

use detached_core::types::{MergeRequest, MrFilter, MrState, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IndexPath, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
    relative, transparent_black,
};

use super::mr::{bare_title, location, number};
use super::{color, glyph, name, note, now, setup_note};
use crate::util::{ago, fuzzy};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::forge::{self, Listed};
use kernel::nav;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, Icon, RepoScope, radius, text, theme};

const FILTERS: [(MrFilter, &str); 5] = [
    (MrFilter::Open, "Open"),
    (MrFilter::Mine, "Mine"),
    (MrFilter::ReviewRequested, "Review requested"),
    (MrFilter::Assigned, "Assigned to me"),
    (MrFilter::All, "All states"),
];

fn pipeline_explanation(status: Option<&PipelineStatus>) -> &'static str {
    match status {
        Some(PipelineStatus::Pending) => "The CI pipeline is waiting to start.",
        Some(PipelineStatus::Running) => "The CI pipeline is running.",
        Some(PipelineStatus::Success) => "The CI pipeline passed.",
        Some(PipelineStatus::Failed) => "The CI pipeline failed.",
        Some(PipelineStatus::Canceled) => "The CI pipeline was canceled.",
        Some(PipelineStatus::Skipped) => "The CI pipeline was skipped.",
        Some(PipelineStatus::Manual) => "The CI pipeline needs manual action.",
        None => "No CI pipeline is reported for this merge request.",
    }
}

/// Merge requests for one repo or all session repos. Search and filter reset on remount.
pub struct MrList {
    scope: ScopeId,
    repo_scope: RepoScope,
    repos: Vec<String>,
    filter: usize,
    query: Entity<InputState>,
    pick: Entity<SelectState<SearchableVec<&'static str>>>,
    mrs: HashMap<String, Interest<Listed>>,
    jira: crate::jira::JiraKeyCache,
    row_focus: HashMap<(String, u64), (FocusHandle, Subscription, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl MrList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Number, title, author or branch"));
        let labels = SearchableVec::new(FILTERS.map(|f| f.1).to_vec());
        let pick = cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(0)), window, cx));
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.subscribe(&query, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&pick, |this, _, e: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(label)) = e {
                    let filter = FILTERS.iter().position(|f| f.1 == *label).unwrap_or(0);
                    if filter != this.filter {
                        this.filter = filter;
                        this.mrs.clear();
                        this.watch(cx);
                        cx.notify();
                    }
                }
            }),
        ];
        let mut this = MrList {
            scope: Workspace::get(cx).scope().id().clone(),
            repo_scope: RepoScope::Follow,
            repos: Vec::new(),
            filter: 0,
            query,
            pick,
            mrs: HashMap::new(),
            jira: crate::jira::JiraKeyCache::default(),
            row_focus: HashMap::new(),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    pub fn picked_repo(&self, cx: &App) -> Option<String> {
        let w = Workspace::get(cx);
        self.repo_scope
            .resolve(w)
            .map(String::from)
            .or_else(|| match w.session_repos() {
                [only] => Some(only.path.clone()),
                _ => None,
            })
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repos: Vec<String> = self
            .repo_scope
            .repos(w)
            .into_iter()
            .map(String::from)
            .collect();
        let scope_changed = scope.id() != &self.scope;
        if scope_changed || repos != self.repos {
            if scope_changed {
                self.mrs.clear();
            }
            self.scope = scope.id().clone();
            self.repos = repos;
            self.row_focus.clear();
            self.watch(cx);
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let filter = FILTERS[self.filter].0.clone();
        let active: HashSet<&str> = self.repos.iter().map(String::as_str).collect();
        self.mrs.retain(|r, _| active.contains(r.as_str()));
        for repo in &self.repos {
            self.mrs.entry(repo.clone()).or_insert_with(|| {
                let mrs = forge::mrs(cx, scope.clone(), repo, filter.clone());
                Interest::view(mrs, cx)
            });
        }
    }

    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let picker = ui::repo_picker(
            "mrs.repo",
            &self.repo_scope,
            true,
            move |next, _, cx| {
                entity.update(cx, |this, cx| {
                    if this.repo_scope != next {
                        this.repo_scope = next;
                        this.sync(cx);
                        cx.notify();
                    }
                });
            },
            window,
            cx,
        );
        ui::band(div(), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(ui::space::XS)
            .h(theme::forge::bar())
            .pl(ui::space::XL)
            .pr(ui::space::MD)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Merge Requests"),
            )
            .children(picker)
            .child(
                ui::icon_button("mrs.refresh", Icon::Refresh, cx)
                    .test_support()
                    .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        for mrs in this.mrs.values() {
                            mrs.refresh(cx);
                        }
                    })),
            )
    }

    fn row(
        (repo, repo_chip): (&str, Option<String>),
        row_id: ElementId,
        m: &MergeRequest,
        jira_chip: Option<AnyElement>,
        shown: bool,
        focus: &FocusHandle,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let (num, title) = (number(m), bare_title(m).to_string());
        let state = match m.state {
            MrState::Open => None,
            MrState::Merged => Some(("Merged", t.accent, t.accent.opacity(0.5))),
            MrState::Closed => Some(("Closed", t.muted, t.muted.opacity(0.5))),
        };
        let branch = format!("{} → {}", m.source_branch, m.target_branch);
        let approvals = (!m.approved_by.is_empty()).then(|| format!("✓{}", m.approved_by.len()));
        let when = ago(m.updated, now());
        let draft = m.draft.then_some("Draft");
        let opt = |s: Option<&str>| s.map(|s| format!(" {s}")).unwrap_or_default();
        let pipeline_status = m.pipeline.as_ref().map(|s| format!("CI {}", name(s)));
        let chip_part = repo_chip
            .as_deref()
            .map(|r| format!(" [{r}]"))
            .unwrap_or_default();
        let label = format!(
            "{num} {title}{}{} {branch} {}{} {when}{}{chip_part}",
            opt(draft),
            opt(state.map(|s| s.0)),
            m.author,
            opt(approvals.as_deref()),
            opt(pipeline_status.as_deref()),
        );
        let (repo, n) = (repo.to_string(), m.number);
        let tooltip = match &pipeline_status {
            Some(status) => format!("{} · {status}", m.title),
            None => m.title.clone(),
        };
        let explanation = pipeline_explanation(m.pipeline.as_ref());
        let approved = format!("Approved by {}", m.approved_by.join(", "));
        let pipeline = m.pipeline.as_ref().zip(pipeline_status).map(|(s, label)| {
            div()
                .id("pipeline")
                .test_support()
                .aria_label(label.clone())
                .flex_none()
                .text_color(color(s, cx))
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("{} {label}", glyph(s)))
        });
        let tag = |(text, ink, edge): (&'static str, Hsla, Hsla)| {
            div()
                .flex_none()
                .px(ui::space::SM)
                .border_1()
                .border_color(edge)
                .rounded(radius::BADGE)
                .text_color(ink)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let line = || div().flex().items_center().gap(ui::space::SM).min_w_0();
        ui::row(row_id, shown, cx)
            .test_support()
            .role(Role::ListItem)
            .aria_label(label)
            .aria_description(explanation)
            .track_focus(focus)
            .focus_visible(|s| s.border_color(t.selected_ring))
            .aria_selected(shown)
            .flex_col()
            .items_stretch()
            .gap(ui::space::XXS)
            .mx(ui::space::SM)
            .mb(ui::space::XXS)
            .py(ui::space::SM)
            .border_1()
            .border_color(if shown {
                t.selected_ring
            } else {
                transparent_black()
            })
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_hint_click(move |_, w, cx| {
                let loc = location(repo.clone(), n);
                nav::visit(cx, &loc);
                crate::dock::open_companion(loc.into(), true, w, cx);
            })
            .child(
                line()
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(repo_chip.map(|r| ui::repo_chip(r, cx)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.muted)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(num),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .children(jira_chip)
                    .children(draft.map(|d| tag((d, t.muted, t.line))))
                    .children(state.map(tag))
                    .children(pipeline),
            )
            .child(
                line()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.6))
                            .truncate()
                            .child(branch),
                    )
                    .child(div().min_w_0().truncate().child(m.author.clone()))
                    .children(approvals.map(|a| {
                        div()
                            .id("approvals")
                            .flex_none()
                            .text_color(t.success)
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(move |window, cx| {
                                Tooltip::new(approved.clone()).build(window, cx)
                            })
                            .child(a)
                    }))
                    .child(div().flex_none().ml_auto().child(when)),
            )
    }
}

impl Render for MrList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let all = self.repo_scope.is_all() && self.repos.len() >= 2;
        let query = self.query.read(cx).value().to_string();
        let shown = match Workspace::get(cx).shown() {
            Some(Doc::Mr { repo, number }) => Some((repo.clone(), *number)),
            _ => None,
        };
        let (items, stale_error) = if self.repos.is_empty() {
            (Err(note("mrs.note", "No repository", t.muted)), None)
        } else if all {
            let mut merged = Vec::new();
            let mut any_loading = false;
            let mut any_list = false;
            let mut first_error = None;
            let mut first_setup = None;
            let mut stale = None;
            for repo in &self.repos {
                let Some(m) = self.mrs.get(repo).map(|m| m.read(cx)) else {
                    continue;
                };
                if m.value.is_none() && m.at.is_none() {
                    any_loading = true;
                }
                match &m.value {
                    Some(Listed::Mrs(list)) => {
                        any_list = true;
                        if stale.is_none() {
                            stale = m.error.clone();
                        }
                        merged.extend(list.iter().cloned().map(|mr| (repo.clone(), mr)));
                    }
                    Some(Listed::Setup(s)) if first_setup.is_none() => {
                        first_setup = Some((repo.clone(), s.clone()));
                    }
                    None if first_error.is_none() => first_error = m.error.clone(),
                    _ => {}
                }
            }
            merged.sort_by(|(ra, a), (rb, b)| {
                b.updated
                    .cmp(&a.updated)
                    .then_with(|| b.number.cmp(&a.number))
                    .then_with(|| ra.cmp(rb))
            });
            if !merged.is_empty() || any_list {
                (Ok(merged), stale.or(first_error))
            } else if any_loading {
                (Err(note("mrs.note", "Loading…", t.muted)), None)
            } else if let Some((repo, s)) = first_setup {
                (
                    Err(setup_note("mrs.setup", "mrs.settings", s, repo, cx)),
                    None,
                )
            } else if let Some(err) = first_error {
                (Err(note("mrs.note", err, t.error)), None)
            } else {
                (Ok(Vec::new()), None)
            }
        } else {
            let repo = self.repos[0].clone();
            let mrs = self.mrs.get(&repo).map(|m| m.read(cx));
            let (value, error) = (
                mrs.and_then(|m| m.value.clone()),
                mrs.and_then(|m| m.error.clone()),
            );
            let loaded = mrs.is_some_and(|m| m.at.is_some());
            let stale = error.clone().filter(|_| value.is_some());
            match value {
                None if !loaded => (Err(note("mrs.note", "Loading…", t.muted)), stale),
                Some(Listed::Setup(s)) => (
                    Err(setup_note("mrs.setup", "mrs.settings", s, repo, cx)),
                    stale,
                ),
                None => (
                    Err(note("mrs.note", error.unwrap_or_default(), t.error)),
                    stale,
                ),
                Some(Listed::Mrs(list)) => (
                    Ok(list.into_iter().map(|mr| (repo.clone(), mr)).collect()),
                    stale,
                ),
            }
        };

        let body = match items {
            Err(override_body) => override_body,
            Ok(mrs) => {
                let keys: HashSet<_> = mrs
                    .iter()
                    .map(|(repo, mr)| (repo.clone(), mr.number))
                    .collect();
                self.row_focus.retain(|key, _| keys.contains(key));
                let keyed: Vec<_> = mrs
                    .iter()
                    .map(|(repo, m)| {
                        let repo_name = all.then(|| Workspace::get(cx).name_of(repo).to_string());
                        let text = format!(
                            "{}{} {} {} {} {}",
                            repo_name
                                .as_deref()
                                .map(|r| format!("{r} "))
                                .unwrap_or_default(),
                            number(m),
                            m.title,
                            m.author,
                            m.source_branch,
                            m.target_branch
                        );
                        (text, repo, repo_name, m)
                    })
                    .collect();
                let hits = fuzzy::filter(&keyed, &query, |k| &k.0);
                match (hits.is_empty(), query.is_empty()) {
                    (true, true) => note("mrs.note", "No merge requests", t.muted),
                    (true, false) => note("mrs.note", "No merge requests match", t.muted),
                    _ => {
                        let mut seen_ids = HashSet::new();
                        let scope = Workspace::get(cx).scope().clone();
                        self.jira.sync(&scope, cx);
                        let rows = div()
                            .id("mrs.rows")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(hits.iter().enumerate().map(|(ix, h)| {
                                let (_, repo, repo_name, m) = h.item;
                                let fresh_num = seen_ids.insert(m.number);
                                let row_id: ElementId = if fresh_num {
                                    ("mr", m.number).into()
                                } else {
                                    SharedString::from(format!("mr.{ix}.{}", m.number)).into()
                                };
                                let chip_id: ElementId = if fresh_num {
                                    ("mr.jira", m.number).into()
                                } else {
                                    SharedString::from(format!("mr.jira.{ix}.{}", m.number)).into()
                                };
                                let key = ((*repo).clone(), m.number);
                                let (handle, _, _) =
                                    self.row_focus.entry(key).or_insert_with(|| {
                                        let focus = cx.focus_handle().tab_stop(true);
                                        let on =
                                            cx.on_focus(&focus, window, |_, _, cx| cx.notify());
                                        let off =
                                            cx.on_blur(&focus, window, |_, _, cx| cx.notify());
                                        (focus, on, off)
                                    });
                                let handle = handle.clone();
                                let is_shown = shown
                                    .as_ref()
                                    .is_some_and(|(r, n)| r == *repo && *n == m.number);
                                let jira_chip = self
                                    .jira
                                    .key_for(
                                        &scope,
                                        [m.source_branch.as_str(), m.title.as_str()],
                                        cx,
                                    )
                                    .map(|(key, chip)| {
                                        crate::jira::issue_chip(
                                            chip_id,
                                            &key,
                                            &chip,
                                            scope.clone(),
                                            window,
                                            cx,
                                        )
                                        .into_any_element()
                                    });
                                Self::row(
                                    (repo, repo_name.clone()),
                                    row_id,
                                    m,
                                    jira_chip,
                                    is_shown,
                                    &handle,
                                    cx,
                                )
                            }));
                        let explanation = window
                            .last_input_was_keyboard()
                            .then(|| {
                                hits.iter()
                                    .find(|h| {
                                        let key = ((*h.item.1).clone(), h.item.3.number);
                                        self.row_focus
                                            .get(&key)
                                            .is_some_and(|(handle, _, _)| handle.is_focused(window))
                                    })
                                    .map(|h| pipeline_explanation(h.item.3.pipeline.as_ref()))
                            })
                            .flatten();
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(rows)
                            .child(
                                div()
                                    .id("mrs.footer")
                                    .test_support()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .h(theme::forge::mr_footer())
                                    .px(ui::space::MD)
                                    .border_t_1()
                                    .border_color(t.line)
                                    .min_w_0()
                                    .overflow_hidden()
                                    .when_some(explanation, |d, text| {
                                        d.child(
                                            div()
                                                .id("pipeline.explanation")
                                                .test_support()
                                                .aria_label(text)
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::small())
                                                .text_color(t.muted)
                                                .child(text),
                                        )
                                    }),
                            )
                            .into_any_element()
                    }
                }
            }
        };
        let stale = stale_error.map(|e| {
            let tip = e.clone();
            div()
                .id("mrs.stale")
                .test_support()
                .aria_label(e.clone())
                .flex_none()
                .px(ui::space::XL)
                .pb(ui::space::SM)
                .text_size(text::label())
                .text_color(t.error)
                .truncate()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(e)
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .pb(ui::space::SM)
            .child(self.header(window, cx))
            .when(!self.repos.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .min_w_0()
                        .gap(ui::space::SM)
                        .px(ui::space::MD)
                        .py(ui::space::MD)
                        .text_size(text::small())
                        .child(
                            Input::new(&self.query)
                                .id("mrs.search")
                                .small()
                                .flex_1()
                                .min_w_0(),
                        )
                        // The kit's Select fills its parent whatever its own width.
                        .child(div().flex_none().w(theme::forge::mr_filter()).child(
                            ui::key_hints::hint_select(
                                Select::new(&self.pick).id("mrs.filter").small(),
                                &self.pick,
                            ),
                        )),
                )
            })
            .children(stale)
            .child(body)
    }
}
