use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::types::{MergeRequest, MrFilter, MrState, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::forge::{self, Listed};
use kernel::nav;
use kernel::resource::{Interest, Known};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{
    Icon, column, divider, filter_keys, list, list_keys, row, scroll, small, tiny, title,
};
use kit::controls::{
    Button, FieldEvent, FieldState, button, icon_button, search, select, tag, tip,
};
use kit::patterns::{ListRow, banner, empty, list_row};
use kit::tokens::{height, space, width};

use super::api::{mark_said, state};
use super::mr::{bare_title, beside_chat, location, look_at, number, page};
use super::{Bare, bare, framed, name, now};
use crate::actions;
use crate::pages;
use crate::repos::{self, RepoScope};
use crate::util::{ago, fuzzy};

const FILTERS: [(MrFilter, &str); 5] = [
    (MrFilter::Open, "Open"),
    (MrFilter::Mine, "Mine"),
    (MrFilter::ReviewRequested, "Review requested"),
    (MrFilter::Assigned, "Assigned to me"),
    (MrFilter::All, "All states"),
];

fn open_mr(repo: String, number: u64, window: &mut Window, cx: &mut App) {
    if pages::is_floating(window, cx) {
        return look_at(repo, number, window, cx);
    }
    if !beside_chat(window, cx) {
        return pages::open_page(page(&repo, number), window, cx);
    }
    let loc = location(repo, number);
    nav::visit(cx, &loc);
    crate::dock::open_beside(loc.into(), true, window, cx);
}

fn create(window: &mut Window, cx: &mut App) {
    actions::dispatch(window, cx, "mr.create");
}

fn pipeline_words(status: Option<&PipelineStatus>) -> SharedString {
    match status {
        Some(status) => format!("Pipeline {}", name(status)).into(),
        None => "No pipeline for this merge request".into(),
    }
}

fn joined(parts: [Option<String>; 4]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn nothing(why: impl IntoElement) -> AnyElement {
    scroll("mrs.empty", framed(why).pb(space::XL)).into_any_element()
}

fn web_list_url(mr: &MergeRequest) -> Option<String> {
    if let Some((base, _)) = mr.web_url.rsplit_once("/-/merge_requests/") {
        return Some(format!("{base}/-/merge_requests"));
    }
    if let Some((base, _)) = mr.web_url.rsplit_once("/pull/") {
        return Some(format!("{base}/pulls"));
    }
    None
}

fn mr_footer(text: SharedString, cx: &App) -> impl IntoElement + use<> {
    let inner = div()
        .id("pipeline.explanation")
        .test_support()
        .aria_label(text.clone())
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
    Bare(Bare),
    NoMatch,
    Rows(Rc<Vec<CachedMr>>),
}

type RepoMr<'a> = (&'a str, MergeRequest);

struct MrCache {
    query: String,
    items: MrItems,
    stale_error: Option<String>,
    cut: bool,
    web: Option<String>,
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
    seen: bool,
    _subscriptions: Vec<Subscription>,
}

impl MrList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query =
            cx.new(|cx| FieldState::new(window, cx).placeholder("Number, title, author or branch"));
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
            cx.subscribe_in(&query, window, |this, _, e: &FieldEvent, window, cx| {
                if matches!(e, FieldEvent::PressEnter { .. }) {
                    window.focus(&this.focus, cx);
                }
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
            seen: true,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.sync(cx);
        }
        for mrs in self.mrs.values_mut() {
            mrs.hold(seen, cx);
        }
        if seen {
            cx.notify();
        }
    }

    pub fn picked_repo(&self, _: &App) -> Option<String> {
        (self.repos.len() == 1).then(|| self.repos[0].clone())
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
        if !self.seen {
            return;
        }
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repos: Vec<String> = self
            .repo_scope
            .mission_repos(w)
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
        let scope_id = scope.id().clone();
        for repo in &self.repos {
            self.mrs.entry(repo.clone()).or_insert_with(|| {
                let mrs = forge::mrs(cx, scope.clone(), repo, filter.clone());
                if let Some(err) = mrs.read(cx).error.clone() {
                    super::note_login(&scope_id, &err, cx);
                }
                let id = scope_id.clone();
                Interest::observe_view(
                    mrs,
                    true,
                    move |this: &mut Self, cx| {
                        this.cache = None;
                        let errors: Vec<String> = this
                            .mrs
                            .values()
                            .filter_map(|m| m.read(cx).error.clone())
                            .collect();
                        for err in errors {
                            super::note_login(&id, &err, cx);
                        }
                    },
                    cx,
                )
            });
        }
    }

    fn head(&self, is_ready: bool, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let picker = repos::repo_controls(
            "mrs.repo",
            "mrs.all",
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
        let picker = picker.filter(|_| is_ready || Workspace::get(cx).repos().len() > 1);
        let refresh = is_ready.then(|| {
            icon_button("mrs.refresh", Icon::Refresh, "Refresh")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        });
        let create =
            is_ready.then(|| button("mrs.create", "Create").on_click(|_, w, cx| create(w, cx)));
        row()
            .gap(space::LG)
            .child(div().flex_1().min_w_0().child(title("Merge requests")))
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .children(picker)
                    .children(refresh)
                    .children(create),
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

    fn row(item: &CachedMr, jira_chip: Option<AnyElement>, shown: bool, cx: &App) -> ListRow {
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
        let state = (m.state != MrState::Open).then(|| {
            let (word, tone) = state(&m.state);
            tag(word).tone(tone)
        });
        let pipeline = m.pipeline.as_ref().zip(ci).map(|(s, label)| {
            div()
                .id("pipeline")
                .test_support()
                .aria_label(label.clone())
                .flex_none()
                .child(mark_said(s, label.into(), cx))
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
    fn collect_mrs(
        &self,
        cx: &App,
    ) -> (
        Result<Vec<RepoMr<'_>>, MrItems>,
        Option<String>,
        bool,
        Option<String>,
    ) {
        let w = Workspace::get(cx);
        let mut mrs = vec![];
        let mut cut = false;
        let mut cut_webs = vec![];
        let lists = self.repos.iter().map(|repo| {
            let known = self.mrs.get(repo).map(|mrs| mrs.read(cx).known());
            let list = match known.unwrap_or(Known::Reading) {
                Known::Is(Listed::Setup(problem), _) => Err(problem.clone()),
                known => Ok(known),
            };
            if let Ok(Known::Is(Listed::Mrs(list), _)) = &list {
                if list.len() >= detached_core::forge::LIST {
                    cut = true;
                    if let Some(url) = list.first().and_then(web_list_url) {
                        cut_webs.push(url);
                    }
                }
                mrs.extend(list.iter().map(|mr| (repo.as_str(), mr.clone())));
            }
            (repo.clone(), w.name_of(repo).to_owned(), list)
        });
        let (why, told) = bare(lists.collect());
        if self.repos.len() > 1 {
            mrs.sort_by_key(|(_, mr)| Reverse((mr.updated, mr.number)));
        }
        let web = (cut_webs.len() == 1).then(|| cut_webs.remove(0));
        match (mrs.is_empty(), &why) {
            (false, _) => (Ok(mrs), told, cut, web),
            (_, Bare::Empty) => (Err(MrItems::Bare(why)), told, false, None),
            _ => (Err(MrItems::Bare(why)), None, false, None),
        }
    }

    fn build_cache(&self, query: String, cx: &App) -> MrCache {
        if self.repos.is_empty() {
            return MrCache {
                query,
                items: MrItems::NoRepo,
                stale_error: None,
                cut: false,
                web: None,
            };
        }
        let (found, stale_error, cut, web) = self.collect_mrs(cx);
        MrCache {
            items: found.map_or_else(|why| why, |mrs| self.matching(&mrs, &query, cx)),
            query,
            stale_error,
            cut,
            web,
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
        match rows.is_empty() {
            true => MrItems::NoMatch,
            false => MrItems::Rows(Rc::new(rows)),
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
            "r" => self.refresh(cx),
            // The action reads this list.
            "c" => window.defer(cx, create),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// `body` with the keys that walk its `rows` and open the one the keyboard is at.
    fn walked(&self, body: Div, rows: Rc<Vec<CachedMr>>, cx: &Context<Self>) -> Div {
        let (at, count) = (self.focused_index(&rows), rows.len());
        let go_rows = rows.clone();
        let go = cx.processor(move |this, to: usize, window, cx| {
            let row = &go_rows[to];
            this.focused_row = Some((row.repo.clone(), row.mr.number));
            this.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
            window.focus(&this.focus, cx);
            cx.notify();
        });
        let run = move |ix: usize, window: &mut Window, cx: &mut App| {
            if let Some(row) = rows.get(ix) {
                open_mr(row.repo.clone(), row.mr.number, window, cx);
            }
        };
        list_keys(at, count, &self.focus, go)
            .on_run(run)
            .filter(&self.query)
            .reserved("rc")
            .on(body)
    }

    fn retry(cx: &mut Context<Self>) -> Button {
        button("mrs.retry", "Try again").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
    }

    fn no_match(&self, cut: bool, web: Option<String>) -> AnyElement {
        let query = self.query.clone();
        let clear = button("mrs.clear", "Clear search")
            .quiet()
            .on_click(move |_, window, cx| {
                query.update(cx, |query, cx| {
                    query.set_value("", window, cx);
                    query.focus(window, cx);
                });
            });
        if !cut {
            return empty("No merge requests match")
                .id("mrs.note")
                .button(clear)
                .into_any_element();
        }
        let text = "No merge requests match. Only the 50 changed last were searched.";
        let open = web.map(|url| {
            button("mrs.web", "Open on the web")
                .on_click(move |_, _, cx| crate::util::open_link(&url, cx))
        });
        let acts = row().gap(space::XS).children(open).child(clear);
        column()
            .id("mrs.note")
            .test_support()
            .aria_label(text)
            .w_full()
            .items_center()
            .text_center()
            .p(space::XL)
            .gap(space::MD)
            .child(small(text).dim().wraps())
            .child(acts)
            .into_any_element()
    }

    fn render_rows(
        &mut self,
        rows: Rc<Vec<CachedMr>>,
        shown: Option<(String, u64)>,
        cut: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = Workspace::get(cx).scope().clone();
        self.jira.sync(&scope, cx);
        let focused = (self.focus.contains_focused(window, cx) && window.last_input_was_keyboard())
            .then(|| self.focused_index(&rows));
        let explanation = focused
            .and_then(|at| rows.get(at))
            .map(|row| pipeline_words(row.mr.pipeline.as_ref()));
        let footer = match (explanation, cut) {
            (Some(text), true) => Some(SharedString::from(format!("{text} · The 50 changed last"))),
            (Some(text), false) => Some(text),
            (None, true) => Some("The 50 changed last".into()),
            (None, false) => None,
        };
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
                    let row = Self::row(item, jira_chip, item.is(&shown), cx);
                    Some(row.ringed(focused == Some(ix)))
                })
                .ok()
                .flatten();
            framed(div().w_full().min_w_0().children(item_row))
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
            .when_some(footer, |d, text| d.child(mr_footer(text, cx)))
            .into_any_element()
    }
}

impl Focusable for MrList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MrList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match Workspace::get(cx).shown() {
            Some(Doc::Mr { repo, number }) => Some((repo.clone(), *number)),
            _ => None,
        };
        let (items, stale_error, cut, web) = {
            let cache = self.ensure_cache(cx);
            (
                cache.items.clone(),
                cache.stale_error.clone(),
                cache.cut,
                cache.web.clone(),
            )
        };
        let show_controls = !matches!(
            items,
            MrItems::NoRepo | MrItems::Bare(Bare::Setup(.., false))
        );
        let place = column()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_0()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key));
        let place = match &items {
            MrItems::Rows(rows) => self.walked(place, rows.clone(), cx),
            _ => list_keys(0, 0, &self.focus, |_, _, _| {})
                .filter(&self.query)
                .reserved("rc")
                .on(place),
        };
        let body = match items {
            MrItems::Rows(rows) => self.render_rows(rows, shown, cut, window, cx),
            MrItems::NoRepo => {
                let add = button("mrs.addRepo", "Add a repository").on_click(|_, w, cx| {
                    repos::open_add(w, cx);
                });
                nothing(empty("No repository").id("mrs.note").button(add))
            }
            MrItems::Bare(why) => {
                let none = empty("No merge requests");
                nothing(
                    why.say("merge requests", Self::retry(cx), none)
                        .id("mrs.note"),
                )
            }
            MrItems::NoMatch => nothing(self.no_match(cut, web)),
        };
        let stale = stale_error.map(|error| {
            let act = super::error_action("mrs.stale.accounts", &error, Self::retry(cx));
            let stale = banner("mrs.stale", error).tone(Tone::Bad);
            framed(stale.button(act)).flex_none().pb(space::MD)
        });
        filter_keys(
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
                    framed(self.head(show_controls, cx))
                        .flex_none()
                        .pt(space::XL)
                        .pb(space::LG),
                )
                .when(show_controls, |d| {
                    d.child(framed(self.controls(cx)).flex_none().pb(space::MD))
                })
                .children(stale)
                .child(place.child(body)),
            &self.query,
            &self.focus,
        )
    }
}
