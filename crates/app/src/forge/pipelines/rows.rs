use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use detached_core::types::Pipeline;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, list,
};
use kernel::repo::Repo;
use kernel::resource::Known;
use kernel::workspace::Workspace;
use kit::basis::{column, scroll};
use kit::controls::button;
use kit::patterns::{Empty, empty};
use kit::tokens::space;

use super::super::{Bare, bare};
use super::{BranchFilter, Pipelines, StatusFilter};

pub(super) struct CachedPipeline {
    pub(super) repo: String,
    repo_name: Option<String>,
    row_id: ElementId,
    jobs_id: ElementId,
    pub(super) pipeline: Pipeline,
}

#[derive(PartialEq, Eq)]
pub(super) struct PipelineListKey {
    repo: String,
    id: u64,
    expanded: bool,
    has_line: bool,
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

    /// The runs or why there are none, what a bar tells over them, and whether nothing can be read.
    pub(super) fn render_repos(
        &mut self,
        ringed: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<String>, bool) {
        let w = Workspace::get(cx);
        let mut any = false;
        let lists = self.active_repos.iter().map(|repo| {
            let list = self.lists.get(repo).map(|(list, _)| list.read(cx).known());
            let list = list.unwrap_or(Known::Reading);
            any |= matches!(list, Known::Is(runs, _) if !runs.is_empty());
            let hosts = self.hosts.get(repo).and_then(|h| h.read(cx).value.as_ref());
            let setup = hosts.and_then(|h| h.setup.clone());
            (
                repo.clone(),
                w.name_of(repo).to_owned(),
                setup.map_or(Ok(list), Err),
            )
        });
        let (why, told) = bare(lists.collect());
        let rows = self.cached_rows(cx);
        if !rows.is_empty() {
            return (self.render_list(rows, ringed, cx), told, false);
        }
        super::runs::sync_list(&self.list, &mut self.list_keys, Vec::new());
        let told = told.filter(|_| any || matches!(why, Bare::Empty));
        let off = !any && matches!(why, Bare::Setup(.., false));
        let state = match any {
            true => self.no_match_empty(cx),
            false => {
                let again = button("pipelines.retry", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
                why.say("pipelines", again, self.none_empty(cx))
            }
        };
        let state = self.placed(state.id("pipelines.note"));
        let body = scroll("pipelines.empty", state.pb(space::XL)).into_any_element();
        (body, told, off)
    }

    fn none_empty(&self, cx: &mut Context<Self>) -> Empty {
        if self.mr.is_none() && matches!(self.branch_filter, BranchFilter::Current) {
            let unpushed = !self.active_repos.is_empty()
                && self.active_repos.iter().all(|repo| {
                    Repo::get_in(cx, self.scope.id(), repo)
                        .and_then(|r| r.status())
                        .is_some_and(|st| st.branch.is_none() || st.upstream.is_none())
                });
            let text = if unpushed {
                "This branch is not pushed"
            } else {
                "No pipelines"
            };
            let all = button("pipelines.allBranches", "All branches")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_branch_filter(BranchFilter::All, cx);
                }));
            empty(text).button(all)
        } else if self.mr.is_none() && !self.read_only {
            let run = button("pipelines.empty.run", "Run…")
                .busy(self.asking.is_some())
                .grey(self.cant_run())
                .on_click(cx.listener(|this, _, window, cx| this.open_run_for(None, window, cx)));
            empty("No pipelines").button(run)
        } else {
            empty("No pipelines")
        }
    }

    fn no_match_empty(&self, cx: &mut Context<Self>) -> Empty {
        let clear = button("pipelines.clear", "Show all")
            .quiet()
            .on_click(cx.listener(|this, _, _, cx| {
                this.status_filter = StatusFilter::All;
                if matches!(this.branch_filter, BranchFilter::Branch(_)) {
                    this.branch_filter = BranchFilter::All;
                }
                this.reset_list();
                this.sync(cx);
                this.prefetch_visible_jobs(cx);
                cx.notify();
            }));
        empty("No matching pipelines").button(clear)
    }

    fn render_list(
        &mut self,
        rows: Rc<Vec<CachedPipeline>>,
        ringed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                    has_line: has_subject || self.failed_job(&key, cx).is_some(),
                    repo: key.0,
                    id: key.1,
                    expanded,
                    jobs_at,
                    jobs_err,
                }
            })
            .collect();
        super::runs::sync_list(&self.list, &mut self.list_keys, keys);
        let held = self.held(&rows, ringed, cx);
        let me = cx.weak_entity();
        let rows_list = list(self.list.clone(), move |ix, _, cx| {
            let Some(item) = rows.get(ix) else {
                return div().into_any_element();
            };
            me.upgrade()
                .map(|me| {
                    me.update(cx, |this, cx| {
                        let row = this.row(
                            &item.repo,
                            item.repo_name.clone(),
                            item.row_id.clone(),
                            &item.pipeline,
                            cx,
                        );
                        let row = held.row(row, &item.repo, item.pipeline.id, None);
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
                                    &held,
                                    cx,
                                )
                                .into_any_element()
                            });
                        this.placed(column().w_full().gap_0().child(row).children(jobs))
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
