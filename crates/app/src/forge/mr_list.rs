use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use detached_core::types::{MergeRequest, MrFilter, MrState, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IndexPath, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, transparent_black, uniform_list,
};

use super::mr::{bare_title, location, number};
use super::{color, glyph, name, note, now, setup_note, tooltip};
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

fn open_mr(repo: String, number: u64, window: &mut Window, cx: &mut App) {
    let loc = location(repo, number);
    nav::visit(cx, &loc);
    crate::dock::open_companion(loc.into(), true, window, cx);
}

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

struct CachedMr {
    repo: String,
    repo_name: Option<String>,
    mr: MergeRequest,
    row_id: ElementId,
    chip_id: ElementId,
}

enum MrItems {
    NoRepo,
    Loading,
    Setup(String, String),
    Error(String),
    Empty,
    NoMatch,
    Rows(Rc<Vec<CachedMr>>),
}

struct MrCache {
    items: MrItems,
    stale_error: Option<String>,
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
    scroll: UniformListScrollHandle,
    cache: Option<MrCache>,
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
            cx.subscribe(&query, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.cache = None;
                    this.scroll = UniformListScrollHandle::new();
                }
                cx.notify();
            }),
            cx.subscribe(&pick, |this, _, e: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(label)) = e {
                    let filter = FILTERS.iter().position(|f| f.1 == *label).unwrap_or(0);
                    if filter != this.filter {
                        this.filter = filter;
                        this.mrs.clear();
                        this.cache = None;
                        this.scroll = UniformListScrollHandle::new();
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
            scroll: UniformListScrollHandle::new(),
            cache: None,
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
            self.cache = None;
            self.scroll = UniformListScrollHandle::new();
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
                Interest::observe_view(mrs, true, |this: &mut Self, _| this.cache = None, cx)
            });
        }
    }

    fn toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let picker = ui::repo_picker(
            "mrs.repo",
            &self.repo_scope,
            true,
            move |next, _, cx| {
                entity.update(cx, |this, cx| {
                    if this.repo_scope != next {
                        this.repo_scope = next;
                        this.cache = None;
                        this.scroll = UniformListScrollHandle::new();
                        this.sync(cx);
                        cx.notify();
                    }
                });
            },
            window,
            cx,
        );
        ui::band(div(), cx)
            .id("mrs.toolbar")
            .test_support()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .min_w_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .text_size(text::small())
            .children(picker)
            .when(!self.repos.is_empty(), |d| {
                d.child(
                    Input::new(&self.query)
                        .id("mrs.search")
                        .small()
                        .flex_1()
                        .min_w(ui::space::PAGE * 3.),
                )
                // The kit's Select fills its parent whatever its own width.
                .child(div().flex_none().w(theme::forge::mr_filter()).child(
                    ui::key_hints::hint_select(
                        Select::new(&self.pick).id("mrs.filter").small(),
                        &self.pick,
                    ),
                ))
            })
            .when(self.repos.is_empty(), |d| d.child(div().flex_1()))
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
        let when = (m.updated > 0).then(|| ago(m.updated, now()));
        let draft = m.draft.then_some("Draft");
        let opt = |s: Option<&str>| s.map(|s| format!(" {s}")).unwrap_or_default();
        let pipeline_status = m.pipeline.as_ref().map(|s| format!("CI {}", name(s)));
        let chip_part = repo_chip
            .as_deref()
            .map(|r| format!(" [{r}]"))
            .unwrap_or_default();
        let label = format!(
            "{num} {title}{}{} {branch} {}{}{}{}{chip_part}",
            opt(draft),
            opt(state.map(|s| s.0)),
            m.author,
            opt(approvals.as_deref()),
            opt(when.as_deref()),
            opt(pipeline_status.as_deref()),
        );
        let (repo, n) = (repo.to_string(), m.number);
        let tip_text = match &pipeline_status {
            Some(status) => format!("{} · {branch} · {} · {status}", m.title, m.author),
            None => format!("{} · {branch} · {}", m.title, m.author),
        };
        let explanation = pipeline_explanation(m.pipeline.as_ref());
        let approved = format!("Approved by {}", m.approved_by.join(", "));
        let pipeline = m.pipeline.as_ref().zip(pipeline_status).map(|(s, label)| {
            div()
                .id("pipeline")
                .test_support()
                .aria_label(label)
                .flex_none()
                .text_color(color(s, cx))
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .child(glyph(s))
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
        ui::row(row_id, shown, cx)
            .test_support()
            .role(Role::ListItem)
            .aria_label(label)
            .aria_description(explanation)
            .track_focus(focus)
            .focus_visible(|s| s.border_color(t.selected_ring))
            .aria_selected(shown)
            .h(theme::control::height())
            .gap(ui::space::SM)
            .border_1()
            .border_color(if shown {
                t.selected_ring
            } else {
                transparent_black()
            })
            .tooltip(move |window, cx| tooltip(tip_text.clone(), window, cx))
            .on_hint_click(move |_, w, cx| open_mr(repo.clone(), n, w, cx))
            .children(repo_chip.map(|r| ui::repo_chip(r, cx)))
            .child(
                div()
                    .flex_none()
                    .text_color(t.muted)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(num),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(jira_chip)
            .children(draft.map(|d| tag((d, t.muted, t.line))))
            .children(state.map(tag))
            .children(pipeline)
            .children(approvals.map(|a| {
                div()
                    .id("approvals")
                    .flex_none()
                    .text_size(text::label())
                    .text_color(t.success)
                    .font_weight(FontWeight::SEMIBOLD)
                    .tooltip(move |window, cx| Tooltip::new(approved.clone()).build(window, cx))
                    .child(a)
            }))
            .when_some(when, |d, when| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(when),
                )
            })
    }
    fn ensure_cache(&mut self, cx: &App) -> &MrCache {
        if self.cache.is_none() {
            let built = self.build_cache(cx);
            self.cache = Some(built);
        }
        match &self.cache {
            Some(cache) => cache,
            None => unreachable!(),
        }
    }

    fn collect_mrs(
        &self,
        all: bool,
        cx: &App,
    ) -> (Result<Vec<(String, MergeRequest)>, MrItems>, Option<String>) {
        if all {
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
                (Err(MrItems::Loading), None)
            } else if let Some((repo, s)) = first_setup {
                (Err(MrItems::Setup(repo, s)), None)
            } else if let Some(err) = first_error {
                (Err(MrItems::Error(err)), None)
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
                None if !loaded => (Err(MrItems::Loading), stale),
                Some(Listed::Setup(s)) => (Err(MrItems::Setup(repo, s)), stale),
                None => (Err(MrItems::Error(error.unwrap_or_default())), stale),
                Some(Listed::Mrs(list)) => (
                    Ok(list.into_iter().map(|mr| (repo.clone(), mr)).collect()),
                    stale,
                ),
            }
        }
    }

    fn build_cache(&mut self, cx: &App) -> MrCache {
        if self.repos.is_empty() {
            return MrCache {
                items: MrItems::NoRepo,
                stale_error: None,
            };
        }
        let all = self.repo_scope.is_all() && self.repos.len() >= 2;
        let (raw, stale_error) = self.collect_mrs(all, cx);
        let items = match raw {
            Err(state) => state,
            Ok(mrs) => {
                let keys: HashSet<_> = mrs
                    .iter()
                    .map(|(repo, mr)| (repo.clone(), mr.number))
                    .collect();
                self.row_focus.retain(|key, _| keys.contains(key));
                let query = self.query.read(cx).value().to_string();
                let workspace = Workspace::get(cx);
                let keyed: Vec<_> = mrs
                    .iter()
                    .map(|(repo, m)| {
                        let repo_name = all.then(|| workspace.name_of(repo).to_string());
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
                    (true, true) => MrItems::Empty,
                    (true, false) => MrItems::NoMatch,
                    _ => {
                        let mut seen_ids = HashSet::new();
                        let rows = hits
                            .into_iter()
                            .enumerate()
                            .map(|(ix, h)| {
                                let &(_, repo, ref repo_name, m) = h.item;
                                let fresh = seen_ids.insert(m.number);
                                let row_id: ElementId = if fresh {
                                    ("mr", m.number).into()
                                } else {
                                    SharedString::from(format!("mr.{ix}.{}", m.number)).into()
                                };
                                let chip_id: ElementId = if fresh {
                                    ("mr.jira", m.number).into()
                                } else {
                                    SharedString::from(format!("mr.jira.{ix}.{}", m.number)).into()
                                };
                                CachedMr {
                                    repo: repo.clone(),
                                    repo_name: repo_name.clone(),
                                    mr: m.clone(),
                                    row_id,
                                    chip_id,
                                }
                            })
                            .collect();
                        MrItems::Rows(Rc::new(rows))
                    }
                }
            }
        };
        MrCache { items, stale_error }
    }

    fn focus_for(
        &mut self,
        key: (String, u64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        self.row_focus
            .entry(key)
            .or_insert_with(|| {
                let focus = cx.focus_handle().tab_stop(true);
                let on = cx.on_focus(&focus, window, |_, _, cx| cx.notify());
                let off = cx.on_blur(&focus, window, |_, _, cx| cx.notify());
                (focus, on, off)
            })
            .0
            .clone()
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let MrItems::Rows(rows) = &self.ensure_cache(cx).items else {
            return;
        };
        let rows = rows.clone();
        if rows.is_empty() {
            return;
        }
        let at = rows.iter().position(|row| {
            self.row_focus
                .get(&(row.repo.clone(), row.mr.number))
                .is_some_and(|(h, _, _)| h.is_focused(window))
        });
        match e.keystroke.key.as_str() {
            "down" | "up" => {
                let step = if e.keystroke.key == "down" { 1 } else { -1 };
                let last = rows.len() as isize - 1;
                let next = at.map_or(0, |i| (i as isize + step).clamp(0, last)) as usize;
                let target = &rows[next];
                let handle = self.focus_for((target.repo.clone(), target.mr.number), window, cx);
                self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                window.focus(&handle, cx);
                cx.stop_propagation();
                cx.notify();
            }
            "enter" => {
                let Some(item) = at.and_then(|i| rows.get(i)) else {
                    return;
                };
                open_mr(item.repo.clone(), item.mr.number, window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn render_rows(
        &mut self,
        rows: Rc<Vec<CachedMr>>,
        shown: Option<(String, u64)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let scope = Workspace::get(cx).scope().clone();
        self.jira.sync(&scope, cx);
        let focused_key = window
            .last_input_was_keyboard()
            .then(|| {
                self.row_focus
                    .iter()
                    .find(|(_, (handle, _, _))| handle.is_focused(window))
                    .map(|(k, _)| k.clone())
            })
            .flatten();
        let explanation = focused_key.and_then(|(fr, fn_)| {
            rows.iter()
                .find(|row| row.repo == fr && row.mr.number == fn_)
                .map(|row| pipeline_explanation(row.mr.pipeline.as_ref()))
        });
        let count = rows.len();
        let list = uniform_list(
            "mrs.rows",
            count,
            cx.processor(move |this, range: Range<usize>, window, cx| {
                range
                    .filter_map(|ix| {
                        let item = rows.get(ix)?;
                        let handle =
                            this.focus_for((item.repo.clone(), item.mr.number), window, cx);
                        let is_shown = shown
                            .as_ref()
                            .is_some_and(|(r, n)| r == &item.repo && *n == item.mr.number);
                        let jira_chip = this
                            .jira
                            .key_for(
                                &scope,
                                [item.mr.source_branch.as_str(), item.mr.title.as_str()],
                                cx,
                            )
                            .map(|(key, chip)| {
                                crate::jira::issue_chip(
                                    item.chip_id.clone(),
                                    &key,
                                    &chip,
                                    scope.clone(),
                                    window,
                                    cx,
                                )
                                .into_any_element()
                            });
                        let row = Self::row(
                            (&item.repo, item.repo_name.clone()),
                            item.row_id.clone(),
                            &item.mr,
                            jira_chip,
                            is_shown,
                            &handle,
                            cx,
                        );
                        Some(div().w_full().pb(ui::space::XXS).child(row))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .px(ui::space::SM)
        .when(explanation.is_some(), |d| d.pb(theme::forge::mr_footer()))
        .test_support();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_key_down(cx.listener(Self::on_key))
            .child(list)
            .when_some(explanation, |d, text| {
                d.child(
                    div()
                        .id("mrs.footer")
                        .test_support()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .h(theme::forge::mr_footer())
                        .px(ui::space::MD)
                        .bg(t.panel_bg)
                        .border_t_1()
                        .border_color(t.line)
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .id("pipeline.explanation")
                                .test_support()
                                .aria_label(text)
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(text),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for MrList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let shown = match Workspace::get(cx).shown() {
            Some(Doc::Mr { repo, number }) => Some((repo.clone(), *number)),
            _ => None,
        };
        let (rows, note_body, stale_error) = {
            let cache = self.ensure_cache(cx);
            let stale_error = cache.stale_error.clone();
            match &cache.items {
                MrItems::Rows(rows) => (Some(rows.clone()), None, stale_error),
                MrItems::NoRepo => (
                    None,
                    Some(note("mrs.note", "No repository", t.muted)),
                    stale_error,
                ),
                MrItems::Loading => (
                    None,
                    Some(note("mrs.note", "Loading…", t.muted)),
                    stale_error,
                ),
                MrItems::Setup(repo, s) => (
                    None,
                    Some(setup_note(
                        "mrs.setup",
                        "mrs.settings",
                        s.clone(),
                        repo.clone(),
                        cx,
                    )),
                    stale_error,
                ),
                MrItems::Error(err) => (
                    None,
                    Some(note("mrs.note", err.clone(), t.error)),
                    stale_error,
                ),
                MrItems::Empty => (
                    None,
                    Some(note("mrs.note", "No merge requests", t.muted)),
                    stale_error,
                ),
                MrItems::NoMatch => (
                    None,
                    Some(note("mrs.note", "No merge requests match", t.muted)),
                    stale_error,
                ),
            }
        };

        let body = match (rows, note_body) {
            (_, Some(override_body)) => override_body,
            (Some(rows), None) => self.render_rows(rows, shown, window, cx),
            (None, None) => div().into_any_element(),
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
            .child(self.toolbar(window, cx))
            .children(stale)
            .child(body)
    }
}
