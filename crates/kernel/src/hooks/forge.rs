use std::collections::{BTreeMap, HashMap};

use detached_core::state::AppState;
use detached_core::types::{MergeRequest, MrFilter, MrState, Pipeline, PipelineStatus, Project};
use detached_core::{api, forge};
use gpui::App;
use serde_json::{Value, json};

use super::{
    Hooks, event_base, fire, hook_cwd, matching_hooks, may_have_hooks, repo_branch, run_matches,
};
use crate::blocking;
use crate::calls::ForgeView;
use crate::forge::Listed;

const LOG_TAIL_BYTES: usize = 4096;
const LOG_TAIL_FETCH: usize = 64 * 1024;
const MAX_FAILED_JOBS: usize = 10;

pub(super) enum SeenMr {
    Full(Box<MergeRequest>),
    MergedOnly,
}

impl SeenMr {
    pub(super) fn merged(&self) -> bool {
        match self {
            Self::Full(mr) => mr.state == MrState::Merged,
            Self::MergedOnly => true,
        }
    }
}

fn tail_utf8(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= max {
        return trimmed.to_string();
    }
    let mut start = trimmed.len() - max;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    trimmed[start..].to_string()
}

fn mr_payload(event: &str, workspace: &str, repo: &str, mr: &MergeRequest) -> Value {
    let mut map = event_base(
        event,
        workspace,
        Some(repo),
        Some(&mr.source_branch),
        Some(&mr.head_sha),
    );
    map.insert(
        "mr".into(),
        json!({
            "number": mr.number,
            "title": mr.title,
            "author": mr.author,
            "sourceBranch": mr.source_branch,
            "targetBranch": mr.target_branch,
            "draft": mr.draft,
            "url": mr.web_url,
            "project": { "host": mr.target_project.host, "path": mr.target_project.path },
        }),
    );
    Value::Object(map)
}

pub(crate) fn mr_opened(workspace: &str, repo: &str, mr: &MergeRequest, cx: &mut App) {
    let hooks = cx.default_global::<Hooks>();
    hooks.bump_mr_max(
        (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
        ),
        mr.number,
    );
    let key = (
        mr.target_project.host.clone(),
        mr.target_project.path.clone(),
        mr.number,
    );
    hooks
        .seen_mrs
        .insert(key.clone(), SeenMr::Full(Box::new(mr.clone())));
    if hooks.opened_mrs.insert(key, ()).is_some() {
        return;
    }
    let payload = mr_payload("mr.opened", workspace, repo, mr);
    fire(
        workspace,
        "mr.opened",
        Some(repo),
        Some(&mr.source_branch),
        payload,
        cx,
    );
}

pub(crate) fn mr_merged(workspace: &str, repo: &str, project: &Project, number: u64, cx: &mut App) {
    let hooks = cx.default_global::<Hooks>();
    hooks.bump_mr_max((project.host.clone(), project.path.clone()), number);
    let key = (project.host.clone(), project.path.clone(), number);
    let known = match hooks.seen_mrs.get_mut(&key) {
        Some(prev) if prev.merged() => return,
        Some(slot) => match std::mem::replace(slot, SeenMr::MergedOnly) {
            SeenMr::Full(mr) => Some(*mr),
            SeenMr::MergedOnly => return,
        },
        None => {
            hooks.seen_mrs.insert(key, SeenMr::MergedOnly);
            None
        }
    };
    if let Some(mr) = known {
        let payload = mr_payload("mr.merged", workspace, repo, &mr);
        fire(
            workspace,
            "mr.merged",
            Some(repo),
            Some(&mr.source_branch),
            payload,
            cx,
        );
        return;
    }
    let branch = repo_branch(workspace, repo, cx);
    let mut map = event_base("mr.merged", workspace, Some(repo), branch.as_deref(), None);
    map.insert(
        "mr".into(),
        json!({
            "number": number,
            "project": { "host": project.host, "path": project.path },
        }),
    );
    fire(
        workspace,
        "mr.merged",
        Some(repo),
        branch.as_deref(),
        Value::Object(map),
        cx,
    );
}

pub(crate) fn observe_forge(
    workspace: &str,
    repo: &str,
    filter: Option<&MrFilter>,
    view: &ForgeView,
    cx: &mut App,
) {
    match view {
        ForgeView::Pipelines(list) => observe_pipelines(workspace, repo, list, cx),
        ForgeView::Mrs(Listed::Mrs(mrs)) => observe_mrs(workspace, repo, filter, mrs, cx),
        ForgeView::CurrentMr(Some(mr)) => {
            observe_mrs(workspace, repo, None, std::slice::from_ref(mr), cx)
        }
        ForgeView::Mr(detail) => {
            observe_mrs(workspace, repo, None, std::slice::from_ref(&detail.mr), cx)
        }
        _ => {}
    }
}

fn observe_mrs(
    workspace: &str,
    repo: &str,
    filter: Option<&MrFilter>,
    mrs: &[MergeRequest],
    cx: &mut App,
) {
    let hooks = cx.default_global::<Hooks>();
    let can_detect_opened = match filter {
        Some(MrFilter::Open) => hooks
            .mr_primed
            .insert((repo.to_string(), false), ())
            .is_some(),
        Some(MrFilter::All) => hooks
            .mr_primed
            .insert((repo.to_string(), true), ())
            .is_some(),
        _ => false,
    };
    let mut prev_max: HashMap<(String, String), u64> = HashMap::new();
    for mr in mrs {
        let proj = (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
        );
        prev_max
            .entry(proj.clone())
            .or_insert_with(|| hooks.mr_max_seen.get(&proj).copied().unwrap_or(0));
    }
    let mut opened = Vec::new();
    let mut merged = Vec::new();
    for mr in mrs {
        let proj = (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
        );
        let max_before = prev_max.get(&proj).copied().unwrap_or(0);
        hooks.bump_mr_max(proj, mr.number);
        let key = (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
            mr.number,
        );
        let next = if mr.state == MrState::Merged {
            SeenMr::MergedOnly
        } else {
            SeenMr::Full(Box::new(mr.clone()))
        };
        let prev = hooks.seen_mrs.insert(key.clone(), next);
        if can_detect_opened
            && prev.is_none()
            && mr.state == MrState::Open
            && mr.number > max_before
        {
            hooks.opened_mrs.insert(key, ());
            opened.push(mr.clone());
        } else if prev.is_some_and(|p| !p.merged()) && mr.state == MrState::Merged {
            merged.push(mr.clone());
        }
    }
    for mr in opened {
        let payload = mr_payload("mr.opened", workspace, repo, &mr);
        fire(
            workspace,
            "mr.opened",
            Some(repo),
            Some(&mr.source_branch),
            payload,
            cx,
        );
    }
    for mr in merged {
        let payload = mr_payload("mr.merged", workspace, repo, &mr);
        fire(
            workspace,
            "mr.merged",
            Some(repo),
            Some(&mr.source_branch),
            payload,
            cx,
        );
    }
}

fn observe_pipelines(workspace: &str, repo: &str, list: &[Pipeline], cx: &mut App) {
    let mut latest: BTreeMap<(&str, &str, &str, Option<u64>), &Pipeline> = BTreeMap::new();
    for p in list {
        let key = (
            p.project.host.as_str(),
            p.project.path.as_str(),
            p.ref_.as_str(),
            p.workflow_id,
        );
        latest
            .entry(key)
            .and_modify(|cur| {
                if (p.created, p.id) > (cur.created, cur.id) {
                    *cur = p;
                }
            })
            .or_insert(p);
    }
    let mut to_fire = Vec::new();
    {
        let hooks = cx.default_global::<Hooks>();
        let primed = hooks
            .pipelines_primed
            .insert(repo.to_string(), ())
            .is_some();
        for p in latest.into_values() {
            if p.status != PipelineStatus::Failed {
                continue;
            }
            let edge = (
                p.project.host.clone(),
                p.project.path.clone(),
                p.ref_.clone(),
                p.id,
            );
            if hooks.fired_pipelines.insert(edge, ()).is_none() && primed {
                to_fire.push(p.clone());
            }
        }
    }
    for pipeline in to_fire {
        fire_pipeline_failed(workspace.to_string(), repo.to_string(), pipeline, cx);
    }
}

fn fire_pipeline_failed(workspace: String, repo: String, pipeline: Pipeline, cx: &mut App) {
    if cx.try_global::<Hooks>().is_none_or(|h| h.quitting) {
        return;
    }
    let ws = (!workspace.is_empty()).then(|| workspace.clone());
    if !may_have_hooks(ws.as_deref(), cx) {
        return;
    }
    let core = crate::core(cx).clone();
    crate::spawn(cx, async move |cx| {
        let (c, w, r, p) = (core.clone(), ws.clone(), repo.clone(), pipeline.clone());
        let prepared = cx
            .update(|cx| {
                blocking::run_as(cx, true, move || {
                    let matches =
                        matching_hooks(&c, w.as_deref(), "pipeline.failed", Some(&p.ref_));
                    if matches.is_empty() {
                        return None;
                    }
                    let failed_jobs = fetch_failed_jobs(&c, &r, &p);
                    let cwd = hook_cwd(&c, w.as_deref(), Some(&r));
                    Some((matches, failed_jobs, cwd))
                })
            })
            .await;
        let Some((matches, failed_jobs, cwd)) = prepared else {
            return;
        };
        let mut map = event_base(
            "pipeline.failed",
            &workspace,
            Some(&repo),
            Some(&pipeline.ref_),
            Some(&pipeline.sha),
        );
        map.insert(
            "pipeline".into(),
            json!({
                "id": pipeline.id,
                "url": pipeline.web_url,
                "project": { "host": pipeline.project.host, "path": pipeline.project.path },
                "failedJobs": failed_jobs,
            }),
        );
        run_matches(
            cx,
            core,
            workspace,
            Some(repo),
            cwd,
            "pipeline.failed",
            matches,
            Value::Object(map),
        )
        .await;
    })
    .detach();
}

fn fetch_failed_jobs(core: &AppState, repo: &str, pipeline: &Pipeline) -> Vec<Value> {
    let stages = api::pipeline_jobs(core, repo, &pipeline.project, pipeline.id).unwrap_or_default();
    let mut failed: Vec<(&str, &detached_core::types::Job)> = stages
        .iter()
        .flat_map(|s| s.jobs.iter().map(move |j| (s.name.as_str(), j)))
        .filter(|(_, j)| j.status == PipelineStatus::Failed && !j.allow_failure)
        .collect();
    if failed.is_empty() {
        failed = stages
            .iter()
            .flat_map(|s| s.jobs.iter().map(move |j| (s.name.as_str(), j)))
            .filter(|(_, j)| j.status == PipelineStatus::Failed)
            .collect();
    }
    failed
        .into_iter()
        .take(MAX_FAILED_JOBS)
        .map(|(stage, job)| {
            let log_tail = api::job_log_tail(core, repo, &pipeline.project, job.id, LOG_TAIL_FETCH)
                .ok()
                .map(|chunk| tail_utf8(&forge::strip_ansi(&chunk.text), LOG_TAIL_BYTES))
                .unwrap_or_default();
            json!({
                "id": job.id,
                "name": job.name,
                "stage": stage,
                "logTail": log_tail,
            })
        })
        .collect()
}
