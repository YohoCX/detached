use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::types::{MergeRequest, MrFilter, MrState, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, BoxShadow, Context, Div, ElementId, Entity, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, point, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::forge::{self, Listed};
use kernel::nav;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, divider, list, row, scroll, tiny, title};
use kit::controls::{FieldEvent, FieldState, button, dot, icon_button, search, select, tag, tip};
use kit::patterns::{Empty, ListRow, banner, empty, list_row};
use kit::tokens::{RING, height, radius, space, width};
use kit::{Tone, colors};

use super::mr::{bare_title, location, number};
use super::{name, now};
use crate::repos::{self, RepoScope};
use crate::settings;
use crate::util::{ago, fuzzy};

const FILTERS: [(MrFilter, &str); 5] = [
    (MrFilter::Open, "Open"),
    (MrFilter::Mine, "Mine"),
    (MrFilter::ReviewRequested, "Review requested"),
    (MrFilter::Assigned, "Assigned to me"),
    (MrFilter::All, "All states"),
];

pub(super) fn pipeline_tone(s: &PipelineStatus) -> Tone {
    match s {
        PipelineStatus::Success => Tone::Good,
        PipelineStatus::Failed => Tone::Bad,
        PipelineStatus::Running => Tone::Runs,
        PipelineStatus::Pending | PipelineStatus::Manual => Tone::Waits,
        PipelineStatus::Canceled | PipelineStatus::Skipped => Tone::Dim,
    }
}

fn open_mr(repo: String, number: u64, window: &mut Window, cx: &mut App) {
    let loc = location(repo, number);
    nav::visit(cx, &loc);
    crate::dock::open_beside(loc.into(), true, window, cx);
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

fn middle(inner: impl IntoElement) -> Div {
    let inner = div().w_full().min_w_0().max_w(width::page()).child(inner);
    row().w_full().justify_center().px(space::XL).child(inner)
}

fn empty_block(id: &'static str, label: impl Into<SharedString>, state: Empty) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(label)
        .w_full()
        .child(state)
        .into_any_element()
}

fn focus_ring(cx: &App) -> BoxShadow {
    BoxShadow {
        color: colors(cx).run.opacity(0.6),
        offset: point(Pixels::ZERO, Pixels::ZERO),
        blur_radius: Pixels::ZERO,
        spread_radius: RING,
        inset: true,
    }
}

fn mr_footer(text: &'static str, cx: &App) -> impl IntoElement + use<> {
    let inner = div()
        .id("pipeline.explanation")
        .test_support()
        .aria_label(text)
        .w_full()
        .max_w(width::page())
        .min_w_0()
        .child(tiny(text).dim());
    column()
        .id("mrs.footer")
        .test_support()
        .flex_none()
        .w_full()
        .gap_0()
        .child(divider(cx))
        .child(
            row()
                .justify_center()
                .w_full()
                .h(height::row())
                .px(space::XL)
                .overflow_hidden()
                .child(inner),
        )
}

struct CachedMr {
    repo: String,
    repo_name: Option<String>,
    mr: MergeRequest,
    row_id: ElementId,
    chip_id: ElementId,
}

type RepoMrs = Vec<(String, MergeRequest)>;

#[derive(Clone)]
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
    query: String,
    items: MrItems,
    stale_error: Option<String>,
}

/// Merge requests for one repo or all session repos. Search and filter reset on remount.
pub struct MrList {
    scope: ScopeId,
    repo_scope: RepoScope,
    repos: Vec<String>,
    filter: usize,
    query: Entity<FieldState>,
    mrs: HashMap<String, Interest<Listed>>,
    jira: crate::jira::JiraKeyCache,
    focus: FocusHandle,
    focused_row: Option<(String, u64)>,
    scroll: UniformListScrollHandle,
    cache: Option<MrCache>,
    _subscriptions: Vec<Subscription>,
}

impl MrList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("Number, title, author or branch")
                .clean_on_escape()
        });
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()),
            cx.observe(&query, |this, query, cx| {
                let text = query.read(cx).value().to_string();
                if this.cache.as_ref().is_some_and(|c| c.query != text) {
                    this.cache = None;
                    this.focused_row = None;
                    this.scroll = UniformListScrollHandle::new();
                    cx.notify();
                }
            }),
            cx.subscribe(&query, |this, _, e: &FieldEvent, cx| {
                if matches!(e, FieldEvent::Change) {
                    this.cache = None;
                    this.focused_row = None;
                    this.scroll = UniformListScrollHandle::new();
                }
                cx.notify();
            }),
        ];
        let mut this = MrList {
            scope: Workspace::get(cx).scope().id().clone(),
            repo_scope: RepoScope::Follow,
            repos: Vec::new(),
            filter: 0,
            query,
            mrs: HashMap::new(),
            jira: crate::jira::JiraKeyCache::default(),
            focus,
            focused_row: None,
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

    fn refresh(&self, cx: &mut Context<Self>) {
        for mrs in self.mrs.values() {
            mrs.refresh(cx);
        }
    }

    fn set_repo_scope(&mut self, next: RepoScope, cx: &mut Context<Self>) {
        if self.repo_scope != next {
            self.repo_scope = next;
            self.cache = None;
            self.focused_row = None;
            self.scroll = UniformListScrollHandle::new();
            self.sync(cx);
            cx.notify();
        }
    }

    fn set_filter(&mut self, filter: usize, cx: &mut Context<Self>) {
        if filter != self.filter {
            self.filter = filter;
            self.mrs.clear();
            self.cache = None;
            self.focused_row = None;
            self.scroll = UniformListScrollHandle::new();
            self.watch(cx);
            cx.notify();
        }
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
            self.focused_row = None;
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

    fn head(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let picker = repos::repo_menu(
            "mrs.repo",
            &self.repo_scope,
            true,
            move |next, _, cx| {
                entity.update(cx, |this, cx| this.set_repo_scope(next, cx));
            },
            cx,
        );
        let refresh = icon_button("mrs.refresh", Icon::Refresh, "Refresh")
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        row()
            .gap(space::LG)
            .child(div().flex_1().min_w_0().child(title("Merge requests")))
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .children(picker)
                    .child(refresh),
            )
    }

    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let filter = select("mrs.filter", "State", FILTERS.map(|f| f.1))
            .picked(Some(self.filter))
            .on_pick(move |filter, _, cx| {
                entity.update(cx, |this, cx| this.set_filter(filter, cx));
            });
        let find = search("mrs.search", &self.query, "Search merge requests", cx);
        row()
            .id("mrs.toolbar")
            .test_support()
            .w_full()
            .child(div().flex_1().min_w_0().child(find))
            .child(filter)
    }

    fn row(item: &CachedMr, jira_chip: Option<AnyElement>, shown: bool) -> ListRow {
        let m = &item.mr;
        let (num, title) = (number(m), bare_title(m).to_string());
        let branch = format!("{} → {}", m.source_branch, m.target_branch);
        let mut meta = Vec::with_capacity(4);
        if let Some(repo_name) = &item.repo_name {
            meta.push(repo_name.clone());
        }
        meta.push(num);
        if !m.author.is_empty() {
            meta.push(m.author.clone());
        }
        meta.push(branch.clone());
        let under = meta.join(" · ");

        let pipeline_status = m.pipeline.as_ref().map(|s| format!("CI {}", name(s)));
        let mut tip_parts = vec![m.title.as_str(), branch.as_str()];
        if !m.author.is_empty() {
            tip_parts.push(m.author.as_str());
        }
        if let Some(status) = pipeline_status.as_deref() {
            tip_parts.push(status);
        }
        let tip_text = tip_parts.join(" · ");
        let state = match m.state {
            MrState::Open => None,
            MrState::Merged => Some(tag("Merged").tone(Tone::Good)),
            MrState::Closed => Some(tag("Closed")),
        };
        let pipeline = m.pipeline.as_ref().zip(pipeline_status).map(|(s, label)| {
            div()
                .id("pipeline")
                .test_support()
                .aria_label(label.clone())
                .flex_none()
                .child(dot(pipeline_tone(s), label))
        });
        let approvals = (!m.approved_by.is_empty()).then(|| {
            let count = format!("✓{}", m.approved_by.len());
            let approved = format!("Approved by {}", m.approved_by.join(", "));
            div()
                .id("approvals")
                .test_support()
                .aria_label(count.clone())
                .flex_none()
                .tooltip(tip(approved))
                .child(tiny(count).tone(Tone::Good))
        });
        let age = (m.updated > 0).then(|| {
            let tone = if shown { Tone::Dim } else { Tone::Faint };
            div()
                .flex_none()
                .child(tiny(ago(m.updated, now())).tone(tone))
        });
        let end = row()
            .flex_none()
            .children(jira_chip)
            .children(m.draft.then(|| tag("Draft")))
            .children(state)
            .children(pipeline)
            .children(approvals)
            .children(age);

        let (repo, n) = (item.repo.clone(), m.number);
        list_row(item.row_id.clone(), title)
            .under(under)
            .tip(tip_text)
            .trailing(end)
            .picked(shown)
            .on_click(move |_, w, cx| open_mr(repo.clone(), n, w, cx))
    }

    fn ensure_cache(&mut self, cx: &App) -> &MrCache {
        let query = self.query.read(cx).value().to_string();
        if self.cache.as_ref().is_none_or(|c| c.query != query) {
            let built = self.build_cache(query, cx);
            self.cache = Some(built);
        }
        match &self.cache {
            Some(cache) => cache,
            None => unreachable!(),
        }
    }

    fn collect_mrs(&self, all: bool, cx: &App) -> (Result<RepoMrs, MrItems>, Option<String>) {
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

    fn build_cache(&mut self, query: String, cx: &App) -> MrCache {
        if self.repos.is_empty() {
            return MrCache {
                query,
                items: MrItems::NoRepo,
                stale_error: None,
            };
        }
        let all = self.repo_scope.is_all() && self.repos.len() >= 2;
        let (raw, stale_error) = self.collect_mrs(all, cx);
        let items = match raw {
            Err(state) => state,
            Ok(mrs) => {
                if let Some((repo, num)) = &self.focused_row
                    && !mrs.iter().any(|(r, m)| r == repo && m.number == *num)
                {
                    self.focused_row = None;
                }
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
        MrCache {
            query,
            items,
            stale_error,
        }
    }

    fn focused_index(&self, rows: &[CachedMr]) -> usize {
        self.focused_row
            .as_ref()
            .and_then(|(fr, fn_)| {
                rows.iter()
                    .position(|row| &row.repo == fr && row.mr.number == *fn_)
            })
            .unwrap_or(0)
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
        let at = self.focused_index(&rows);
        match e.keystroke.key.as_str() {
            "down" | "up" => {
                let step = if e.keystroke.key == "down" { 1 } else { -1 };
                let last = rows.len() as isize - 1;
                let next = (at as isize + step).clamp(0, last) as usize;
                let target = &rows[next];
                self.focused_row = Some((target.repo.clone(), target.mr.number));
                self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                cx.stop_propagation();
                cx.notify();
            }
            "enter" => {
                let item = &rows[at];
                open_mr(item.repo.clone(), item.mr.number, window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn setup_empty(&self, repo: String, problem: String) -> AnyElement {
        let text = if problem.starts_with("No account for ") {
            "Connect GitLab or GitHub to see merge requests".to_owned()
        } else {
            problem
        };
        let connect = button("mrs.settings", "Connect…").on_click(move |_, _, cx| {
            settings::open_repo(cx, "repository", repo.clone());
        });
        empty_block("mrs.setup", text.clone(), empty(text).button(connect))
    }

    fn error_empty(&self, err: String, cx: &mut Context<Self>) -> AnyElement {
        let retry = button("mrs.retry", "Try again")
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        empty_block("mrs.note", err.clone(), empty(err).button(retry))
    }

    fn no_match_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let clear = button("mrs.clear", "Clear search")
            .quiet()
            .on_click(cx.listener(|this, _, window, cx| {
                this.query.update(cx, |f, cx| {
                    f.set_value("", window, cx);
                    f.focus(window, cx);
                });
                this.cache = None;
                this.focused_row = None;
                this.scroll = UniformListScrollHandle::new();
                cx.notify();
            }));
        empty_block(
            "mrs.note",
            "No merge requests match",
            empty("No merge requests match").button(clear),
        )
    }

    fn render_rows(
        &mut self,
        rows: Rc<Vec<CachedMr>>,
        shown: Option<(String, u64)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = Workspace::get(cx).scope().clone();
        self.jira.sync(&scope, cx);
        let (focused_key, explanation) =
            if self.focus.is_focused(window) && window.last_input_was_keyboard() {
                let row = rows.get(self.focused_index(&rows));
                (
                    row.map(|row| (row.repo.clone(), row.mr.number)),
                    row.map(|row| pipeline_explanation(row.mr.pipeline.as_ref())),
                )
            } else {
                (None, None)
            };
        let count = rows.len();
        let this = cx.weak_entity();
        let rows = list("mrs.rows", count, move |ix, window, cx| {
            let item_row = this
                .update(cx, |this, cx| {
                    let item = rows.get(ix)?;
                    let is_shown = shown
                        .as_ref()
                        .is_some_and(|(r, n)| r == &item.repo && *n == item.mr.number);
                    let is_focused = focused_key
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
                    let row = Self::row(item, jira_chip, is_shown);
                    Some(
                        div()
                            .w_full()
                            .min_w_0()
                            .rounded(radius::ROW)
                            .when(is_focused, |d| d.shadow(vec![focus_ring(cx)]))
                            .child(row),
                    )
                })
                .ok()
                .flatten();
            middle(div().w_full().min_w_0().children(item_row))
        })
        .track(&self.scroll);
        column()
            .id("mrs.list")
            .role(Role::List)
            .aria_label("Merge requests")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_0()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key))
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .gap_0()
                    .overflow_hidden()
                    .child(rows),
            )
            .when_some(explanation, |d, text| d.child(mr_footer(text, cx)))
            .into_any_element()
    }
}

impl Render for MrList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match Workspace::get(cx).shown() {
            Some(Doc::Mr { repo, number }) => Some((repo.clone(), *number)),
            _ => None,
        };
        let (items, stale_error) = {
            let cache = self.ensure_cache(cx);
            (cache.items.clone(), cache.stale_error.clone())
        };
        let show_controls = !matches!(items, MrItems::NoRepo | MrItems::Setup(..));
        let body = match items {
            MrItems::Rows(rows) => self.render_rows(rows, shown, window, cx),
            other => {
                let state = match other {
                    MrItems::NoRepo => {
                        empty_block("mrs.note", "No repository", empty("No repository"))
                    }
                    MrItems::Loading => empty_block("mrs.note", "Loading…", empty("Loading…")),
                    MrItems::Setup(repo, problem) => self.setup_empty(repo, problem),
                    MrItems::Error(err) => self.error_empty(err, cx),
                    MrItems::Empty => {
                        empty_block("mrs.note", "No merge requests", empty("No merge requests"))
                    }
                    MrItems::NoMatch => self.no_match_empty(cx),
                    MrItems::Rows(_) => unreachable!(),
                };
                scroll("mrs.empty", middle(state).pb(space::XL)).into_any_element()
            }
        };
        let stale = stale_error.map(|e| {
            let retry = button("mrs.retry", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
            middle(banner("mrs.stale", e).tone(Tone::Bad).button(retry))
                .flex_none()
                .pb(space::MD)
        });
        column()
            .id("mrs.app")
            .test_support()
            .role(Role::Main)
            .aria_label("Merge requests")
            .size_full()
            .min_h_0()
            .gap_0()
            .overflow_hidden()
            .child(
                middle(self.head(cx))
                    .flex_none()
                    .pt(space::XL)
                    .pb(space::LG),
            )
            .when(show_controls, |d| {
                d.child(middle(self.controls(cx)).flex_none().pb(space::MD))
            })
            .children(stale)
            .child(body)
    }
}
