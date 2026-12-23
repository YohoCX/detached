use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use detached_core::types::Pipeline;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, list,
};
use kernel::workspace::Workspace;
use kit::basis::{column, scroll};
use kit::controls::button;
use kit::patterns::empty;
use kit::tokens::space;

use super::super::{empty_block, middle, setup_empty};
use super::{BranchFilter, Pipelines, StatusFilter};
use crate::settings;

pub(super) struct CachedPipeline {
    repo: String,
    repo_name: Option<String>,
    row_id: ElementId,
    jobs_id: ElementId,
    pipeline: Pipeline,
}

#[derive(PartialEq, Eq)]
pub(super) struct PipelineListKey {
    repo: String,
    id: u64,
    expanded: bool,
    has_subject: bool,
    jobs_at: Option<Instant>,
    jobs_err: bool,
}

impl Pipelines {
    pub(super) fn reset_list(&mut self) {
        self.cache = None;
        self.list.reset(0);
        self.list_keys.clear();
    }

    pub(super) fn matches_filters(&self, p: &Pipeline) -> bool {
        if !self.status_filter.matches(&p.status) {
            return false;
        }
        if let BranchFilter::Branch(branch) = &self.branch_filter
            && &p.ref_ != branch
        {
            return false;
        }
        true
    }

    pub(super) fn cached_rows(&mut self, cx: &App) -> Rc<Vec<CachedPipeline>> {
        if let Some(cached) = &self.cache {
            return cached.clone();
        }
        let rows: Vec<CachedPipeline> = if self.is_all() {
            let mut merged: Vec<(String, Pipeline)> = Vec::new();
            for repo in &self.active_repos {
                if let Some((list, _)) = self.lists.get(repo)
                    && let Some(items) = &list.read(cx).value
                {
                    merged.extend(items.iter().cloned().map(|p| (repo.clone(), p)));
                }
            }
            merged
                .sort_by(|(_, a), (_, b)| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
            let workspace = Workspace::get(cx);
            let mut seen_ids = HashSet::new();
            merged
                .into_iter()
                .filter(|(_, p)| self.matches_filters(p))
                .enumerate()
                .map(|(ix, (repo, pipeline))| {
                    let unique = seen_ids.insert(pipeline.id);
                    let row_id: ElementId = if unique {
                        ("pipeline", pipeline.id).into()
                    } else {
                        SharedString::from(format!("pipeline.{ix}.{}", pipeline.id)).into()
                    };
                    let jobs_id: ElementId = if unique {
                        ("jobs", pipeline.id).into()
                    } else {
                        SharedString::from(format!("jobs.{ix}.{}", pipeline.id)).into()
                    };
                    let repo_name = Some(workspace.name_of(&repo).to_string());
                    CachedPipeline {
                        repo,
                        repo_name,
                        row_id,
                        jobs_id,
                        pipeline,
                    }
                })
                .collect()
        } else {
            let repo = &self.active_repos[0];
            self.lists
                .get(repo)
                .and_then(|(l, _)| l.read(cx).value.as_ref())
                .into_iter()
                .flatten()
                .filter(|p| self.matches_filters(p))
                .map(|p| CachedPipeline {
                    repo: repo.clone(),
                    repo_name: None,
                    row_id: ("pipeline", p.id).into(),
                    jobs_id: ("jobs", p.id).into(),
                    pipeline: p.clone(),
                })
                .collect()
        };
        let rows = Rc::new(rows);
        self.cache = Some(rows.clone());
        rows
    }

    pub(super) fn render_all(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<String>, bool) {
        let mut any_loading = false;
        let mut any_list = false;
        let mut any_unfiltered = false;
        let mut first_error: Option<String> = None;
        let mut stale_error: Option<String> = None;
        let mut first_setup: Option<(String, String)> = None;
        for repo in &self.active_repos {
            if let Some((list, _)) = self.lists.get(repo) {
                let l = list.read(cx);
                if l.loading() && l.value.is_none() {
                    any_loading = true;
                }
                if let Some(items) = &l.value {
                    any_list = true;
                    if stale_error.is_none() {
                        stale_error = l.error.clone();
                    }
                    if !items.is_empty() {
                        any_unfiltered = true;
                    }
                } else if let Some(err) = &l.error
                    && first_error.is_none()
                {
                    first_error = Some(err.clone());
                }
            }
            if first_setup.is_none()
                && let Some(setup) = self
                    .hosts
                    .get(repo)
                    .and_then(|h| h.read(cx).value.as_ref()?.setup.clone())
            {
                first_setup = Some((repo.clone(), setup));
            }
        }
        let rows = self.cached_rows(cx);
        if !rows.is_empty() {
            let bar = self.note.clone().or(stale_error).or(first_error);
            return (self.render_list(rows, cx), bar, false);
        }
        ui::util::sync_list(&self.list, &mut self.list_keys, Vec::new());
        let (state, setup_off) = if !any_list && any_loading {
            (
                empty_block("pipelines.note", "Loading…", empty("Loading…")),
                false,
            )
        } else if !any_list && let Some((repo, problem)) = first_setup {
            let can_setup = !self.read_only && self.scope.id().is_local();
            (
                setup_empty(
                    "pipelines.setup",
                    "pipelines.settings",
                    repo,
                    problem,
                    "pipelines",
                    can_setup,
                ),
                true,
            )
        } else if !any_list && let Some(err) = first_error.take() {
            (self.error_empty(None, err, cx), false)
        } else if any_unfiltered {
            (self.no_match_empty(cx), false)
        } else {
            (self.none_empty(cx), false)
        };
        let body = scroll("pipelines.empty", middle(state).pb(space::XL)).into_any_element();
        let bar = self.note.clone().or(stale_error).or(first_error);
        (body, bar, setup_off)
    }

    pub(super) fn render_single(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<String>, bool) {
        let repo = self.active_repos[0].clone();
        let (has_list, list_empty, error) = self
            .lists
            .get(&repo)
            .map(|(l, _)| {
                let l = l.read(cx);
                (
                    l.value.is_some(),
                    l.value.as_ref().is_none_or(Vec::is_empty),
                    l.error.clone(),
                )
            })
            .unwrap_or((false, true, None));
        let setup = self
            .hosts
            .get(&repo)
            .filter(|_| !has_list)
            .and_then(|hosts| hosts.read(cx).value.as_ref()?.setup.clone());
        let rows = (has_list && !list_empty).then(|| self.cached_rows(cx));
        if let Some(rows) = rows.filter(|r| !r.is_empty()) {
            let bar_note = self.note.clone().or(error);
            return (self.render_list(rows, cx), bar_note, false);
        }
        ui::util::sync_list(&self.list, &mut self.list_keys, Vec::new());
        let can_setup = !self.read_only && self.scope.id().is_local();
        let setup_off = setup.is_some();
        let state = match (has_list, list_empty, error.clone(), setup) {
            (false, _, _, Some(problem)) => setup_empty(
                "pipelines.setup",
                "pipelines.settings",
                repo,
                problem,
                "pipelines",
                can_setup,
            ),
            (false, _, Some(err), None) => self.error_empty(Some(repo), err, cx),
            (false, _, None, None) => empty_block("pipelines.note", "Loading…", empty("Loading…")),
            (true, true, ..) => self.none_empty(cx),
            (true, false, ..) => self.no_match_empty(cx),
        };
        let bar_note = self
            .note
            .clone()
            .or_else(|| has_list.then_some(error).flatten());
        let body = scroll("pipelines.empty", middle(state).pb(space::XL)).into_any_element();
        (body, bar_note, setup_off)
    }

    fn error_empty(&self, repo: Option<String>, err: String, cx: &mut Context<Self>) -> AnyElement {
        let can_setup = !self.read_only && self.scope.id().is_local();
        let action = if let Some(repo) = repo.filter(|_| can_setup && err.ends_with("in Settings"))
        {
            button("pipelines.settings", "Connect…").on_click(move |_, _, cx| {
                settings::open_repo(cx, "repository", repo.clone());
            })
        } else {
            button("pipelines.retry", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        };
        empty_block("pipelines.error", err.clone(), empty(err).button(action))
    }

    fn none_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = if self.mr.is_none() && matches!(self.branch_filter, BranchFilter::Current) {
            let all = button("pipelines.allBranches", "All branches")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_branch_filter(BranchFilter::All, cx);
                }));
            empty("No pipelines").button(all)
        } else if self.mr.is_none() && !self.read_only {
            let run = button("pipelines.empty.run", "Run…").on_click(cx.listener(
                |this, _, window, cx| {
                    let target = this.picked_repo(cx);
                    this.open_run_for(target, window, cx);
                },
            ));
            empty("No pipelines").button(run)
        } else {
            empty("No pipelines")
        };
        empty_block("pipelines.note", "No pipelines", state)
    }

    fn no_match_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let clear = button("pipelines.clear", "Show all")
            .quiet()
            .on_click(cx.listener(|this, _, _, cx| {
                this.status_filter = StatusFilter::All;
                if matches!(this.branch_filter, BranchFilter::Branch(_)) {
                    this.branch_filter = BranchFilter::All;
                }
                this.reset_list();
                this.prefetch_visible_jobs(cx);
                cx.notify();
            }));
        empty_block(
            "pipelines.note",
            "No matching pipelines",
            empty("No matching pipelines").button(clear),
        )
    }

    fn render_list(&mut self, rows: Rc<Vec<CachedPipeline>>, cx: &mut Context<Self>) -> AnyElement {
        let keys: Vec<PipelineListKey> = rows
            .iter()
            .map(|item| {
                let key = (item.repo.clone(), item.pipeline.id);
                let expanded = self.expanded.contains(&key);
                let has_subject = self
                    .subjects
                    .get(&(item.repo.clone(), item.pipeline.sha.clone()))
                    .and_then(|s| s.as_deref())
                    .is_some_and(|s| !s.is_empty());
                let (jobs_at, jobs_err) = if expanded {
                    self.jobs
                        .get(&key)
                        .map(|(_, _, j)| {
                            let r = j.read(cx);
                            let err = r.error.is_some()
                                && (self.scope.is_connected() || r.value.is_none());
                            (r.at, err)
                        })
                        .unwrap_or((None, false))
                } else {
                    (None, false)
                };
                PipelineListKey {
                    repo: key.0,
                    id: key.1,
                    expanded,
                    has_subject,
                    jobs_at,
                    jobs_err,
                }
            })
            .collect();
        ui::util::sync_list(&self.list, &mut self.list_keys, keys);
        let me = cx.weak_entity();
        let rows_list = list(self.list.clone(), move |ix, _, cx| {
            let Some(item) = rows.get(ix) else {
                return div().into_any_element();
            };
            me.upgrade()
                .map(|me| {
                    me.update(cx, |this, cx| {
                        let row = this
                            .row(
                                &item.repo,
                                item.repo_name.clone(),
                                item.row_id.clone(),
                                &item.pipeline,
                                cx,
                            )
                            .into_any_element();
                        let key = (item.repo.clone(), item.pipeline.id);
                        let jobs = this
                            .expanded
                            .contains(&key)
                            .then(|| this.jobs.get(&key))
                            .flatten()
                            .map(|(_, _, j)| {
                                this.expanded(
                                    &item.repo,
                                    item.jobs_id.clone(),
                                    &item.pipeline,
                                    j.read(cx),
                                    cx,
                                )
                                .into_any_element()
                            });
                        middle(column().w_full().gap_0().child(row).children(jobs))
                            .into_any_element()
                    })
                })
                .unwrap_or_else(|| div().into_any_element())
        })
        .size_full()
        .pb(space::XL);
        column()
            .id("pipelines.body")
            .test_support()
            .role(Role::List)
            .aria_label("Pipelines")
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_0()
            .overflow_hidden()
            .child(rows_list)
            .into_any_element()
    }
}
