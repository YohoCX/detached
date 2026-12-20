use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use detached_core::types::Pipeline;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, list, prelude::FluentBuilder,
};

use super::super::{note, setup_note};
use super::{BranchFilter, Pipelines};
use crate::settings;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, theme};

pub(super) struct CachedPipeline {
    repo: String,
    chip: Option<String>,
    row_id: ElementId,
    jobs_id: ElementId,
    pipeline: Pipeline,
}

pub(super) type PipelineListKey = (String, u64, bool, Option<Instant>, bool);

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
                    let chip = Some(workspace.name_of(&repo).to_string());
                    CachedPipeline {
                        repo,
                        chip,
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
                    chip: None,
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

    pub(super) fn render_list(
        &mut self,
        rows: Rc<Vec<CachedPipeline>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let keys: Vec<PipelineListKey> = rows
            .iter()
            .map(|item| {
                let key = (item.repo.clone(), item.pipeline.id);
                let is_expanded = self.expanded.contains(&key);
                let (jobs_at, jobs_err) = if is_expanded {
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
                (key.0, key.1, is_expanded, jobs_at, jobs_err)
            })
            .collect();
        ui::util::sync_list(&self.list, &mut self.list_keys, keys);
        let me = cx.weak_entity();
        list(self.list.clone(), move |ix, _, cx| {
            let Some(item) = rows.get(ix) else {
                return div().into_any_element();
            };
            me.upgrade()
                .map(|me| {
                    me.update(cx, |this, cx| {
                        let row = this
                            .row(
                                &item.repo,
                                item.chip.clone(),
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
                        div().w_full().child(row).children(jobs).into_any_element()
                    })
                })
                .unwrap_or_else(|| div().into_any_element())
        })
        .size_full()
        .py(ui::space::XS)
        .into_any_element()
    }

    pub(super) fn single_placeholder(
        &self,
        repo: &str,
        has_list: bool,
        list_empty: bool,
        error: Option<String>,
        setup: Option<String>,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let can_setup = !self.read_only && self.scope.id().is_local();
        let placeholder = match (has_list, list_empty, error, setup) {
            (false, _, _, Some(s)) if !can_setup => note("pipelines.setup", &s, t.muted),
            (false, _, _, Some(s)) => {
                setup_note("pipelines.setup", "pipelines.settings", s, repo.into(), cx)
            }
            (false, _, Some(e), None) => {
                let settings = can_setup && e.ends_with("in Settings");
                let target = repo.to_string();
                div()
                    .id("pipelines.error")
                    .test_support()
                    .aria_label(e.clone())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(ui::space::MD)
                    .px(ui::space::XL)
                    .py(ui::space::LG)
                    .text_color(t.error)
                    .child(e)
                    .when(settings, |d| {
                        d.child(
                            ui::button("pipelines.settings", "Open Settings", cx)
                                .test_support()
                                .text_color(t.fg)
                                .on_hint_click(move |_, _, cx| {
                                    settings::open_repo(cx, "repository", target.clone());
                                }),
                        )
                    })
                    .into_any_element()
            }
            (false, _, None, None) => note("pipelines.note", "Loading…", t.muted),
            (true, true, ..) => note("pipelines.note", "No pipelines", t.muted),
            (true, false, ..) => note("pipelines.note", "No matching pipelines", t.muted),
        };
        div()
            .id("pipelines.empty")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(ui::space::XS)
            .child(placeholder)
            .into_any_element()
    }
}
