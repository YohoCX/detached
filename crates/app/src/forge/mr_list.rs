use std::cmp::Reverse;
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
use kit::controls::{Button, FieldState, button, dot, icon_button, search, select, tag, tip};
use kit::patterns::{Empty, ListRow, banner, empty, list_row};
use kit::tokens::{RING, height, radius, space, width};
use kit::{Tone, colors};

use super::mr::{bare_title, location, number};
use super::{name, now};
use crate::actions;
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

fn pipeline_tone(s: &PipelineStatus) -> Tone {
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

fn create(window: &mut Window, cx: &mut App) {
    actions::dispatch(window, cx, "mr.create");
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

fn joined(parts: [Option<String>; 4]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn nothing(why: Empty) -> AnyElement {
    scroll("mrs.empty", middle(why).pb(space::XL)).into_any_element()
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

impl CachedMr {
    fn is(&self, at: &Option<(String, u64)>) -> bool {
        at.as_ref()
            .is_some_and(|(repo, number)| *repo == self.repo && *number == self.mr.number)
    }
}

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

type RepoMr<'a> = (&'a str, MergeRequest);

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
                let text = query.read(cx).value();
                if this.cache.as_ref().is_some_and(|c| *c.query != *text) {
                    this.reset();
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
            .or_else(|| match w.repos_at_hand() {
                [only] => Some(only.path.clone()),
                _ => None,
            })
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        for mrs in self.mrs.values() {
            mrs.refresh(cx);
        }
    }

    /// Starts over with the rows, from the top.
    fn reset(&mut self) {
        self.cache = None;
        self.focused_row = None;
        self.scroll = UniformListScrollHandle::new();
    }

    fn set_filter(&mut self, filter: usize, cx: &mut Context<Self>) {
        if filter != self.filter {
            self.filter = filter;
            self.mrs.clear();
            self.reset();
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
            self.reset();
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
                entity.update(cx, |this, cx| {
                    repos::apply_repo_scope(
                        this,
                        next,
                        |this| &mut this.repo_scope,
                        Self::sync,
                        cx,
                    );
                });
            },
            cx,
        );
        let refresh = icon_button("mrs.refresh", Icon::Refresh, "Refresh")
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let create = button("mrs.create", "Create").on_click(|_, w, cx| create(w, cx));
        row()
            .gap(space::LG)
            .child(div().flex_1().min_w_0().child(title("Merge requests")))
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .children(picker)
                    .child(refresh)
                    .child(create),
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
        let branch = format!("{} → {}", m.source_branch, m.target_branch);
        let author = (!m.author.is_empty()).then(|| m.author.clone());
        let ci = m.pipeline.as_ref().map(|s| format!("CI {}", name(s)));
        let under = joined([
            item.repo_name.clone(),
            Some(number(m)),
            author.clone(),
            Some(branch.clone()),
        ]);
        let about = joined([Some(m.title.clone()), Some(branch), author, ci.clone()]);
        let state = match m.state {
            MrState::Open => None,
            MrState::Merged => Some(tag("Merged").tone(Tone::Good)),
            MrState::Closed => Some(tag("Closed")),
        };
        let pipeline = m.pipeline.as_ref().zip(ci).map(|(s, label)| {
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
        list_row(item.row_id.clone(), bare_title(m).to_string())
            .under(under)
            .tip(about)
            .trailing(end)
            .picked(shown)
            .on_click(move |_, w, cx| open_mr(repo.clone(), n, w, cx))
    }

    fn ensure_cache(&mut self, cx: &App) -> &MrCache {
        let query = self.query.read(cx).value().to_string();
        let cache = (self.cache.take().filter(|c| c.query == query))
            .unwrap_or_else(|| self.build_cache(query, cx));
        self.cache.insert(cache)
    }

    /// What the repos have, newest first over several, or why there is nothing; and the error of
    /// a refresh that left the older ones.
    fn collect_mrs(&self, cx: &App) -> (Result<Vec<RepoMr<'_>>, MrItems>, Option<String>) {
        let (mut mrs, mut listed, mut loading) = (vec![], false, false);
        let (mut setup, mut stale, mut error) = (None, None, None);
        for (repo, state) in self
            .repos
            .iter()
            .filter_map(|r| Some((r, self.mrs.get(r)?)))
        {
            let state = state.read(cx);
            match &state.value {
                Some(Listed::Mrs(list)) => {
                    listed = true;
                    mrs.extend(list.iter().map(|mr| (repo.as_str(), mr.clone())));
                }
                Some(Listed::Setup(problem)) => {
                    setup = setup.or_else(|| Some(MrItems::Setup(repo.clone(), problem.clone())));
                }
                None if state.at.is_none() => loading = true,
                None => error = error.or_else(|| state.error.clone()),
            }
            if state.value.is_some() {
                stale = stale.or_else(|| state.error.clone());
            }
        }
        if self.repos.len() > 1 {
            mrs.sort_by_key(|(_, mr)| Reverse((mr.updated, mr.number)));
        }
        if listed {
            return (Ok(mrs), stale.or(error));
        }
        let why = match loading {
            true => MrItems::Loading,
            false => setup
                .or_else(|| error.map(MrItems::Error))
                .unwrap_or(MrItems::Empty),
        };
        (Err(why), stale)
    }

    fn build_cache(&self, query: String, cx: &App) -> MrCache {
        if self.repos.is_empty() {
            return MrCache {
                query,
                items: MrItems::NoRepo,
                stale_error: None,
            };
        }
        let (found, stale_error) = self.collect_mrs(cx);
        MrCache {
            items: found.map_or_else(|why| why, |mrs| self.matching(&mrs, &query, cx)),
            query,
            stale_error,
        }
    }

    fn matching(&self, mrs: &[RepoMr], query: &str, cx: &App) -> MrItems {
        let workspace = Workspace::get(cx);
        let several = self.repos.len() > 1;
        let keyed: Vec<_> = mrs
            .iter()
            .map(|(repo, m)| {
                let repo_name = several.then(|| workspace.name_of(repo).to_string());
                let text = [
                    repo_name.as_deref().unwrap_or_default(),
                    &number(m),
                    &m.title,
                    &m.author,
                    &m.source_branch,
                    &m.target_branch,
                ]
                .join(" ");
                (text, repo, repo_name, m)
            })
            .collect();
        let mut seen = HashSet::new();
        let rows: Vec<_> = fuzzy::filter(&keyed, query, |k| &k.0)
            .into_iter()
            .enumerate()
            .map(|(ix, hit)| {
                let &(_, repo, ref repo_name, m) = hit.item;
                // Two repos may have the same number.
                let first = seen.insert(m.number);
                let id = |name: &'static str| match first {
                    true => ElementId::from((name, m.number)),
                    false => SharedString::from(format!("{name}.{ix}.{}", m.number)).into(),
                };
                CachedMr {
                    repo: repo.to_string(),
                    repo_name: repo_name.clone(),
                    mr: m.clone(),
                    row_id: id("mr"),
                    chip_id: id("mr.jira"),
                }
            })
            .collect();
        match (rows.is_empty(), query.is_empty()) {
            (true, true) => MrItems::Empty,
            (true, false) => MrItems::NoMatch,
            _ => MrItems::Rows(Rc::new(rows)),
        }
    }

    fn focused_index(&self, rows: &[CachedMr]) -> usize {
        rows.iter()
            .position(|row| row.is(&self.focused_row))
            .unwrap_or(0)
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        match e.keystroke.key.as_str() {
            "r" => {
                self.refresh(cx);
                return cx.stop_propagation();
            }
            "c" => {
                // The action reads this list.
                window.defer(cx, create);
                return cx.stop_propagation();
            }
            _ => {}
        }
        let MrItems::Rows(rows) = &self.ensure_cache(cx).items else {
            return;
        };
        let rows = rows.clone();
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

    fn retry(cx: &mut Context<Self>) -> Button {
        button("mrs.retry", "Try again").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
    }

    fn setup(repo: String, problem: String) -> Empty {
        let text = match problem.starts_with("No account for ") {
            true => "Connect GitLab or GitHub to see merge requests".into(),
            false => problem,
        };
        let connect = button("mrs.settings", "Connect…").on_click(move |_, _, cx| {
            settings::open_repo(cx, "repository", repo.clone());
        });
        empty(text).id("mrs.setup").button(connect)
    }

    fn no_match(&self) -> Empty {
        let query = self.query.clone();
        let clear = button("mrs.clear", "Clear search")
            .quiet()
            .on_click(move |_, window, cx| {
                query.update(cx, |query, cx| {
                    query.set_value("", window, cx);
                    query.focus(window, cx);
                });
            });
        empty("No merge requests match")
            .id("mrs.note")
            .button(clear)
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
        let focused = (self.focus.is_focused(window) && window.last_input_was_keyboard())
            .then(|| self.focused_index(&rows));
        let explanation = focused
            .and_then(|at| rows.get(at))
            .map(|row| pipeline_explanation(row.mr.pipeline.as_ref()));
        let count = rows.len();
        let this = cx.weak_entity();
        let rows = list("mrs.rows", count, move |ix, window, cx| {
            let item_row = this
                .update(cx, |this, cx| {
                    let item = rows.get(ix)?;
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
                    let row = Self::row(item, jira_chip, item.is(&shown));
                    Some(
                        div()
                            .w_full()
                            .min_w_0()
                            .rounded(radius::ROW)
                            .when(focused == Some(ix), |d| d.shadow(vec![focus_ring(cx)]))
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
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_0()
            .overflow_hidden()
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
            MrItems::NoRepo => {
                let add = button("mrs.addRepo", "Add a repository").on_click(|_, w, cx| {
                    repos::open_add(w, cx);
                });
                nothing(empty("No repository").id("mrs.note").button(add))
            }
            MrItems::Loading => nothing(empty("Loading…").id("mrs.note")),
            MrItems::Setup(repo, problem) => nothing(Self::setup(repo, problem)),
            MrItems::Error(error) => nothing(empty(error).id("mrs.note").button(Self::retry(cx))),
            MrItems::Empty => nothing(empty("No merge requests").id("mrs.note")),
            MrItems::NoMatch => nothing(self.no_match()),
        };
        let stale = stale_error.map(|error| {
            let stale = banner("mrs.stale", error).tone(Tone::Bad);
            middle(stale.button(Self::retry(cx)))
                .flex_none()
                .pb(space::MD)
        });
        column()
            .id("mrs.app")
            .test_support()
            .role(Role::Main)
            .aria_label("Merge requests")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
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
