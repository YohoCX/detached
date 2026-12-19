//! What the forge views share: a repo's MRs, its branch's MR and its pipelines.

use std::path::Path;
use std::time::Duration;

use detached_core::backend::{self, Answer as ReplyAnswer, Reply, Tool};
use detached_core::forge as core_forge;
use detached_core::host::{Act, ForgeAct, ForgeOp};
use detached_core::state::AppState;
use detached_core::types::{
    CreateMr, ForgeHosts, JobAction, MergeMethod, MergeRequest, MrAction, MrFilter, MrState, NewMr,
    Pipeline, PipelineAction, PipelineStatus, Project, RunPipeline, Stage,
};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::blocking;
use crate::calls::{ForgeRead, ForgeView, MrDetail, PipelineHosts, Scope};
use crate::host::Identity;
use crate::invalidate;
use crate::resource::{self, On, Policy, Resource};
use crate::session::Session;
use crate::workspace::Workspace;

pub const ACT_KIND: &str = "forge";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Listed {
    Mrs(Vec<MergeRequest>),
    Setup(String),
}

const FRESH: Duration = Duration::from_secs(30);

pub const MRS: Policy<Listed> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(60), |_| true)),
};

pub const PIPELINES: Policy<Vec<Pipeline>> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(5), |l| {
        l.is_some_and(|l| l.iter().any(|p| active(&p.status)))
    })),
};

pub const MR: Policy<Option<MergeRequest>> = Policy {
    fresh_for: Some(FRESH),
    poll: None,
};

pub fn active(s: &PipelineStatus) -> bool {
    matches!(s, PipelineStatus::Pending | PipelineStatus::Running)
}

pub fn mrs(cx: &mut App, scope: Scope, repo: &str, filter: MrFilter) -> Entity<Resource<Listed>> {
    let key = format!("mrs\0{repo}\0{filter:?}");
    let on = vec![On::MrRemote(repo.into()), On::Mrs(repo.into())];
    let repo = repo.to_string();
    resource::named(cx, scope, key, MRS, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::Mrs(filter.clone()),
            |view| match view {
                ForgeView::Mrs(list) => Some(list),
                _ => None,
            },
        )
    })
}

pub fn current_mr(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    branch: &str,
) -> Entity<Resource<Option<MergeRequest>>> {
    let key = format!("mr\0{repo}\0{branch}");
    let on = vec![
        On::MrRemote(repo.into()),
        On::Fetched(repo.into()),
        On::Mrs(repo.into()),
    ];
    let repo = repo.to_string();
    resource::named_for_view(cx, scope, key, MR, on, move |scope, cx| {
        scope.forge_read(cx, repo.clone(), ForgeRead::CurrentMr, |view| match view {
            ForgeView::CurrentMr(mr) => Some(mr),
            _ => None,
        })
    })
}

pub fn mr(cx: &mut App, scope: Scope, repo: &str, number: u64) -> Entity<Resource<MrDetail>> {
    let key = format!("mr-detail\0{repo}\0{number}");
    let on = vec![On::MrRemote(repo.into()), On::Mrs(repo.into())];
    let repo = repo.to_string();
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.forge_read(cx, repo.clone(), ForgeRead::Mr(number), |view| match view {
            ForgeView::Mr(detail) => Some(detail),
            _ => None,
        })
    })
}

pub fn loaded_mrs(cx: &App, scope: &crate::calls::ScopeId, repo: &str) -> Vec<MergeRequest> {
    let mut out = Vec::new();
    for filter in [
        MrFilter::Open,
        MrFilter::Mine,
        MrFilter::ReviewRequested,
        MrFilter::Assigned,
        MrFilter::All,
    ] {
        let key = format!("mrs\0{repo}\0{filter:?}");
        if let Some(res) = resource::find_named::<Listed>(cx, scope, &key)
            && let Some(Listed::Mrs(list)) = &res.read(cx).value
        {
            for mr in list {
                if !out.iter().any(|m: &MergeRequest| m.number == mr.number) {
                    out.push(mr.clone());
                }
            }
        }
    }
    if let Some(st) = crate::repo::Repo::get_in(cx, scope, repo).and_then(crate::repo::Repo::status)
        && let Some(branch) = &st.branch
    {
        // Views key current_mr by "{branch}\0{upstream}"; direct callers may key by "{branch}".
        let mut keys = Vec::with_capacity(2);
        if let Some(upstream) = &st.upstream {
            keys.push(format!("mr\0{repo}\0{branch}\0{upstream}"));
        }
        keys.push(format!("mr\0{repo}\0{branch}"));
        for key in keys {
            if let Some(res) = resource::find_named::<Option<MergeRequest>>(cx, scope, &key)
                && let Some(Some(mr)) = &res.read(cx).value
                && !out.iter().any(|m| m.number == mr.number)
            {
                out.push(mr.clone());
            }
        }
    }
    out
}

pub fn loaded_pipelines(cx: &App, repo: &str) -> Option<Entity<Resource<Vec<Pipeline>>>> {
    resource::find_named(
        cx,
        Workspace::get(cx).scope().id(),
        &format!("pipelines\0{repo}\0None\0false"),
    )
}

pub fn pipelines(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    mr: Option<u64>,
    all: bool,
) -> Entity<Resource<Vec<Pipeline>>> {
    let all = mr.is_none() && all;
    let key = format!("pipelines\0{repo}\0{mr:?}\0{all}");
    let on = vec![
        On::Head(repo.into()),
        On::MrRemote(repo.into()),
        On::Pipelines(repo.into()),
    ];
    let repo = repo.to_string();
    let load = move |scope: &Scope, cx: &App| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::Pipelines { mr, all },
            |view| match view {
                ForgeView::Pipelines(list) => Some(list),
                _ => None,
            },
        )
    };
    if mr.is_none() && !all {
        resource::named(cx, scope, key, PIPELINES, on, load)
    } else {
        resource::named_for_view(cx, scope, key, PIPELINES, on, load)
    }
}

pub fn pipeline_hosts(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<PipelineHosts>> {
    let key = format!("pipeline-hosts\0{repo}");
    let on = vec![On::MrRemote(repo.into())];
    let repo = repo.to_string();
    let policy = Policy {
        fresh_for: Some(FRESH),
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::PipelineHosts,
            |view| match view {
                ForgeView::PipelineHosts(hosts) => Some(hosts),
                _ => None,
            },
        )
    })
}

pub fn default_branch(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Option<String>>> {
    let key = format!("default-branch\0{repo}");
    let on = vec![On::MrRemote(repo.into())];
    let repo = repo.to_string();
    let policy = Policy {
        fresh_for: Some(FRESH),
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::DefaultBranch,
            |view| match view {
                ForgeView::DefaultBranch(branch) => Some(branch),
                _ => None,
            },
        )
    })
}

pub fn jobs(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    project: &Project,
    pipeline: u64,
) -> Entity<Resource<Vec<Stage>>> {
    let key = format!(
        "pipeline-jobs\0{repo}\0{}\0{}\0{pipeline}",
        project.host, project.path
    );
    let (repo, project) = (repo.to_string(), project.clone());
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, vec![], move |scope, cx| {
        scope.pipeline_jobs(cx, repo.clone(), project.clone(), pipeline)
    })
}

/// Why MRs cannot load for a repo; None when they can.
pub fn setup_problem(h: &ForgeHosts) -> Option<String> {
    let Some(remote) = &h.mr_remote else {
        return Some("Choose the remote that holds the merge requests in Settings.".into());
    };
    let Some(host) = h.hosts.iter().find(|x| x.remotes.contains(remote)) else {
        return Some(format!("Remote {remote} is not on a forge."));
    };
    match (&host.account_id, host.ambiguous) {
        (Some(_), _) => None,
        (None, true) => Some(format!(
            "Several accounts fit {}; choose one in Settings.",
            host.host
        )),
        (None, false) => Some(format!(
            "No account for {}; add one in Settings.",
            host.host
        )),
    }
}

enum Prepared {
    OpenMr {
        input: CreateMr,
        source: NewMr,
        card: Tool,
    },
    CommentMr {
        mr: u64,
        body: String,
        card: Tool,
    },
    CommentIssue {
        issue: u64,
        body: String,
        card: Tool,
    },
    Reply {
        mr: u64,
        reply_to: String,
        body: String,
        card: Tool,
    },
    Resolve {
        mr: u64,
        thread_id: String,
        resolved: bool,
        card: Tool,
    },
    RetryJob {
        project: Project,
        job: u64,
        card: Tool,
    },
    CancelPipeline {
        project: Project,
        pipeline: u64,
        card: Tool,
    },
    RunPipeline {
        input: RunPipeline,
        card: Tool,
    },
    Approve {
        mr: u64,
        head_sha: String,
        card: Tool,
    },
    Merge {
        mr: u64,
        method: MergeMethod,
        delete_source_branch: bool,
        head_sha: String,
        card: Tool,
    },
}

impl Prepared {
    fn card(&self) -> Tool {
        match self {
            Prepared::OpenMr { card, .. }
            | Prepared::CommentMr { card, .. }
            | Prepared::CommentIssue { card, .. }
            | Prepared::Reply { card, .. }
            | Prepared::Resolve { card, .. }
            | Prepared::RetryJob { card, .. }
            | Prepared::CancelPipeline { card, .. }
            | Prepared::RunPipeline { card, .. }
            | Prepared::Approve { card, .. }
            | Prepared::Merge { card, .. } => card.clone(),
        }
    }

    fn always_confirm(&self) -> bool {
        matches!(self, Prepared::Approve { .. } | Prepared::Merge { .. })
    }

    fn invalidation(&self, repo: String) -> Option<On> {
        match self {
            Prepared::OpenMr { .. }
            | Prepared::CommentMr { .. }
            | Prepared::Reply { .. }
            | Prepared::Resolve { .. }
            | Prepared::Approve { .. }
            | Prepared::Merge { .. } => Some(On::Mrs(repo)),
            Prepared::RetryJob { .. }
            | Prepared::CancelPipeline { .. }
            | Prepared::RunPipeline { .. } => Some(On::Pipelines(repo)),
            Prepared::CommentIssue { .. } => None,
        }
    }
}

fn forge_card(title: String, input: Value) -> Tool {
    Tool {
        id: backend::random(),
        kind: Some(ACT_KIND.into()),
        title: Some(title),
        input: Some(input),
        ..Default::default()
    }
}

fn method_name(m: &MergeMethod) -> &'static str {
    match m {
        MergeMethod::Merge => "merge",
        MergeMethod::Squash => "squash",
        MergeMethod::Rebase => "rebase",
    }
}

fn resolve_pipeline_project(
    core: &AppState,
    path: &Path,
    pipeline: Option<u64>,
    mr: Option<u64>,
) -> std::result::Result<Project, String> {
    if let Some(pid) = pipeline {
        if let Some(n) = mr
            && let Ok(list) = core_forge::mr_pipelines(core, path, n)
            && let Some(p) = list.into_iter().find(|p| p.id == pid)
        {
            return Ok(p.project);
        }
        if let Ok(list) = core_forge::list_pipelines(core, path, true)
            && let Some(p) = list.into_iter().find(|p| p.id == pid)
        {
            return Ok(p.project);
        }
    }
    core_forge::pipeline_project(core, path).map_err(|e| e.to_string())
}

fn prepare_act(
    core: &AppState,
    repo_path: &str,
    repo_name: &str,
    act: &ForgeAct,
) -> std::result::Result<Prepared, String> {
    let path = Path::new(repo_path);
    let need_mr = || {
        act.mr
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("{} needs `mr`.", act.op.as_str()))
    };
    let need_body = || {
        act.body
            .as_deref()
            .filter(|b| !b.trim().is_empty())
            .map(String::from)
            .ok_or_else(|| format!("{} needs a non-empty `body`.", act.op.as_str()))
    };
    let need_thread = || {
        act.thread
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .ok_or_else(|| format!("{} needs `thread`.", act.op.as_str()))
    };
    match act.op {
        ForgeOp::OpenMr => {
            let title = act
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(String::from)
                .ok_or_else(|| "open_mr needs `title`.".to_string())?;
            core_forge::check_pushed(core, path).map_err(|e| e.to_string())?;
            let info = core_forge::new_mr(core, path).map_err(|e| e.to_string())?;
            let target = act
                .target
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map_or_else(|| info.target_branch.clone(), String::from);
            if info.source_project == info.target_project && info.source_branch == target {
                return Err("Source and target branch are the same.".into());
            }
            let description = act.description.clone().unwrap_or_default();
            let draft = act.draft.unwrap_or(false);
            let mut fields = serde_json::Map::new();
            fields.insert("op".into(), json!("open_mr"));
            fields.insert("repo".into(), json!(repo_path));
            fields.insert("title".into(), json!(title));
            fields.insert(
                "branches".into(),
                json!(format!("{} → {target}", info.source_branch)),
            );
            if draft {
                fields.insert("draft".into(), json!(true));
            }
            if !description.is_empty() {
                fields.insert("description".into(), json!(description));
            }
            let card = forge_card(
                format!("open merge request in {repo_name}"),
                Value::Object(fields),
            );
            Ok(Prepared::OpenMr {
                input: CreateMr {
                    title,
                    description,
                    target_branch: target,
                    draft,
                },
                source: info,
                card,
            })
        }
        ForgeOp::Comment => {
            let body = need_body()?;
            match (act.mr.filter(|&n| n > 0), act.issue.filter(|&n| n > 0)) {
                (Some(mr), None) => {
                    let card = forge_card(
                        format!("comment on MR #{mr}"),
                        json!({"op": "comment", "repo": repo_path, "mr": format!("#{mr}"), "body": body}),
                    );
                    Ok(Prepared::CommentMr { mr, body, card })
                }
                (None, Some(issue)) => {
                    let card = forge_card(
                        format!("comment on issue #{issue}"),
                        json!({"op": "comment", "repo": repo_path, "issue": format!("#{issue}"), "body": body}),
                    );
                    Ok(Prepared::CommentIssue { issue, body, card })
                }
                _ => Err("comment needs either `mr` or `issue`, not both.".into()),
            }
        }
        ForgeOp::Reply => {
            let mr = need_mr()?;
            let thread = need_thread()?;
            let body = need_body()?;
            let threads = core_forge::mr_threads(core, path, mr).map_err(|e| e.to_string())?;
            let found = threads
                .into_iter()
                .find(|t| t.id == thread || t.reply_to == thread)
                .ok_or_else(|| format!("Thread {thread} was not found on MR #{mr}."))?;
            if !found.replyable || found.reply_to.is_empty() {
                return Err(format!("Thread {} cannot be replied to.", found.id));
            }
            let card = forge_card(
                format!("reply on MR #{mr}"),
                json!({"op": "reply", "repo": repo_path, "mr": format!("#{mr}"), "thread": found.id, "body": body}),
            );
            Ok(Prepared::Reply {
                mr,
                reply_to: found.reply_to,
                body,
                card,
            })
        }
        ForgeOp::Resolve | ForgeOp::Unresolve => {
            let mr = need_mr()?;
            let thread_id = need_thread()?;
            let resolved = act.op == ForgeOp::Resolve;
            let verb = if resolved { "resolve" } else { "unresolve" };
            let card = forge_card(
                format!("{verb} thread {thread_id} on MR #{mr}"),
                json!({"op": act.op.as_str(), "repo": repo_path, "mr": format!("#{mr}"), "thread": thread_id}),
            );
            Ok(Prepared::Resolve {
                mr,
                thread_id,
                resolved,
                card,
            })
        }
        ForgeOp::RetryJob => {
            let job = act
                .job
                .filter(|&j| j > 0)
                .ok_or_else(|| "retry_job needs `job`.".to_string())?;
            let project = resolve_pipeline_project(core, path, act.pipeline, act.mr)?;
            let title = match act.pipeline {
                Some(p) => format!("retry job #{job} (pipeline #{p})"),
                None => format!("retry job #{job}"),
            };
            let mut fields = serde_json::Map::new();
            fields.insert("op".into(), json!("retry_job"));
            fields.insert("repo".into(), json!(repo_path));
            fields.insert("job".into(), json!(format!("#{job}")));
            if let Some(p) = act.pipeline {
                fields.insert("pipeline".into(), json!(format!("#{p}")));
            }
            Ok(Prepared::RetryJob {
                project,
                job,
                card: forge_card(title, Value::Object(fields)),
            })
        }
        ForgeOp::CancelPipeline => {
            let pipeline = act
                .pipeline
                .filter(|&p| p > 0)
                .ok_or_else(|| "cancel_pipeline needs `pipeline`.".to_string())?;
            let project = resolve_pipeline_project(core, path, Some(pipeline), act.mr)?;
            let card = forge_card(
                format!("cancel pipeline #{pipeline}"),
                json!({"op": "cancel_pipeline", "repo": repo_path, "pipeline": format!("#{pipeline}")}),
            );
            Ok(Prepared::CancelPipeline {
                project,
                pipeline,
                card,
            })
        }
        ForgeOp::RunPipeline => {
            let project = core_forge::pipeline_project(core, path).map_err(|e| e.to_string())?;
            let branch = match act.ref_.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                Some(r) => r.to_string(),
                None => detached_core::api::repo_status(core, repo_path)
                    .map_err(|e| e.to_string())?
                    .branch
                    .ok_or_else(|| "HEAD is detached; pass `ref` to run_pipeline.".to_string())?,
            };
            let workflows =
                core_forge::workflows(core, path, &project).map_err(|e| e.to_string())?;
            let workflow = if workflows.is_empty() {
                act.workflow.clone()
            } else if let Some(want) = act.workflow.as_deref().filter(|w| !w.is_empty()) {
                let picked = workflows
                    .iter()
                    .find(|w| w.id == want || w.name.eq_ignore_ascii_case(want))
                    .map(|w| w.id.clone())
                    .unwrap_or_else(|| want.to_string());
                Some(picked)
            } else if workflows.len() == 1 {
                Some(workflows[0].id.clone())
            } else {
                let list = workflows
                    .iter()
                    .map(|w| format!("{} ({})", w.name, w.id))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!("Specify `workflow`: {list}."));
            };
            let variables: Vec<(String, String)> = act
                .variables
                .as_ref()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            let mut fields = serde_json::Map::new();
            fields.insert("op".into(), json!("run_pipeline"));
            fields.insert("repo".into(), json!(repo_path));
            fields.insert("ref".into(), json!(branch));
            if let Some(wf) = &workflow {
                fields.insert("workflow".into(), json!(wf));
            }
            if !variables.is_empty() {
                fields.insert("variables".into(), json!(act.variables));
            }
            let card = forge_card(format!("run pipeline on {branch}"), Value::Object(fields));
            Ok(Prepared::RunPipeline {
                input: RunPipeline {
                    project,
                    branch,
                    workflow,
                    variables,
                },
                card,
            })
        }
        ForgeOp::Approve => {
            let mr = need_mr()?;
            let m = core_forge::get_mr(core, path, mr).map_err(|e| e.to_string())?;
            if m.state != MrState::Open {
                return Err(format!("MR #{mr} is not open."));
            }
            let card = forge_card(
                format!("approve MR #{mr}"),
                json!({
                    "op": "approve",
                    "repo": repo_path,
                    "mr": format!("#{mr}"),
                    "title": m.title,
                    "branches": format!("{} → {}", m.source_branch, m.target_branch),
                    "head_sha": m.head_sha,
                }),
            );
            Ok(Prepared::Approve {
                mr,
                head_sha: m.head_sha,
                card,
            })
        }
        ForgeOp::Merge => {
            let mr = need_mr()?;
            let m = core_forge::get_mr(core, path, mr).map_err(|e| e.to_string())?;
            if m.state != MrState::Open {
                return Err(format!("MR #{mr} is not open."));
            }
            if let Some(why) = &m.blocking {
                return Err(format!("MR #{mr} cannot be merged: {why}."));
            }
            let method = m
                .merge_methods
                .first()
                .cloned()
                .unwrap_or(MergeMethod::Merge);
            let delete_source_branch = m.can_delete_source_branch
                && core_forge::delete_source_branch_on_merge(&core.get_settings());
            let card = forge_card(
                format!("merge MR #{mr}"),
                json!({
                    "op": "merge",
                    "repo": repo_path,
                    "mr": format!("#{mr}"),
                    "title": m.title,
                    "branches": format!("{} → {}", m.source_branch, m.target_branch),
                    "method": method_name(&method),
                    "delete_source_branch": delete_source_branch,
                    "head_sha": m.head_sha,
                }),
            );
            Ok(Prepared::Merge {
                mr,
                method,
                delete_source_branch,
                head_sha: m.head_sha,
                card,
            })
        }
    }
}

fn run_prepared(
    core: &AppState,
    repo_path: &str,
    prep: Prepared,
) -> std::result::Result<Value, String> {
    let path = Path::new(repo_path);
    match prep {
        Prepared::OpenMr { input, source, .. } => {
            core_forge::check_pushed(core, path).map_err(|e| e.to_string())?;
            let mr = detached_core::api::create_mr_from(core, repo_path, &input, &source)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "id": mr.number,
                "title": mr.title,
                "url": mr.web_url,
                "sourceBranch": mr.source_branch,
                "targetBranch": mr.target_branch,
                "draft": mr.draft,
            }))
        }
        Prepared::CommentMr { mr, body, .. } => {
            core_forge::mr_action(core, path, mr, &MrAction::Comment { body })
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "mr": mr}))
        }
        Prepared::CommentIssue { issue, body, .. } => {
            core_forge::comment_issue(core, path, issue, &body).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "issue": issue}))
        }
        Prepared::Reply {
            mr, reply_to, body, ..
        } => {
            core_forge::mr_action(core, path, mr, &MrAction::Reply { reply_to, body })
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "mr": mr}))
        }
        Prepared::Resolve {
            mr,
            thread_id,
            resolved,
            ..
        } => {
            core_forge::mr_action(
                core,
                path,
                mr,
                &MrAction::Resolve {
                    thread_id,
                    resolved,
                },
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "mr": mr, "resolved": resolved}))
        }
        Prepared::RetryJob { project, job, .. } => {
            core_forge::job_action(core, path, &project, job, JobAction::Retry)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "job": job}))
        }
        Prepared::CancelPipeline {
            project, pipeline, ..
        } => {
            core_forge::pipeline_action(core, path, &project, pipeline, PipelineAction::Cancel)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "pipeline": pipeline}))
        }
        Prepared::RunPipeline { input, .. } => {
            let p = core_forge::run_pipeline(core, path, &input).map_err(|e| e.to_string())?;
            Ok(json!({
                "id": p.id,
                "ref": p.ref_,
                "sha": p.sha,
                "url": p.web_url,
            }))
        }
        Prepared::Approve { mr, head_sha, .. } => {
            core_forge::mr_action(core, path, mr, &MrAction::Approve { head_sha })
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "mr": mr, "approved": true}))
        }
        Prepared::Merge {
            mr,
            method,
            delete_source_branch,
            head_sha,
            ..
        } => {
            core_forge::mr_action(
                core,
                path,
                mr,
                &MrAction::Merge {
                    method,
                    delete_source_branch,
                    auto_merge: false,
                    head_sha,
                },
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "mr": mr,
                "merged": true,
                "deleteSourceBranch": delete_source_branch,
            }))
        }
    }
}

pub(crate) fn act(
    cx: &mut App,
    who: &Identity,
    me: Entity<Session>,
    mut act: ForgeAct,
) -> Task<std::result::Result<Value, String>> {
    let (scope, defaults, at) = {
        let s = me.read(cx);
        (s.workspace().clone(), s.repos(cx), s.turn_at())
    };
    let Some(at) = at else {
        return Task::ready(Err("The turn ended.".into()));
    };
    let resolved = match who.resolve_repo(&scope, Some(&defaults), act.repo.as_deref(), cx) {
        Ok(r) if r.read_only => {
            return Task::ready(Err(format!(
                "{} is a read-only knowledge base repository.",
                r.name
            )));
        }
        Ok(r) => r,
        Err(e) => return Task::ready(Err(e)),
    };
    let (repo_path, repo_name) = (resolved.path, resolved.name);
    act.repo = Some(repo_path.clone());
    let core = crate::core(cx).clone();
    let (prep_path, prep_name, prep_act) = (repo_path.clone(), repo_name, act.clone());
    let prepared = blocking::run(cx, move || {
        prepare_act(&core, &prep_path, &prep_name, &prep_act)
    });
    crate::spawn_or(
        cx,
        || Err("The forge action request ended.".into()),
        async move |cx| {
            let prep = prepared.await?;
            let card = prep.card();
            let always_confirm = prep.always_confirm();
            let on = prep.invalidation(repo_path.clone());
            let (said, answer) = oneshot::channel();
            let reply = Reply::new(move |a| _ = said.send(a));
            cx.update(|cx| {
                me.update(cx, |s, cx| {
                    if !s.same_turn(Some(at)) {
                        return;
                    }
                    if always_confirm {
                        s.ask_user(card, None, reply, cx);
                    } else {
                        s.ask_action(card, None, reply, cx);
                    }
                });
            });
            let answer = answer
                .await
                .map_err(|_| "The forge action request ended.".to_string())?;
            match answer {
                ReplyAnswer::Allow if cx.update(|cx| me.read(cx).same_turn(Some(at))) => {}
                ReplyAnswer::Reject => return Err("Declined by the user.".into()),
                _ => return Err("The turn ended before the forge action ran.".into()),
            }
            let core = cx.update(|cx| crate::core(cx).clone());
            let exec_path = repo_path.clone();
            let result = cx
                .update(|cx| blocking::run(cx, move || run_prepared(&core, &exec_path, prep)))
                .await;
            if result.is_ok() {
                cx.update(|cx| {
                    if let Some(on) = on {
                        invalidate::publish(cx, &scope, [on].into());
                    }
                    me.update(cx, |s, cx| s.acted(Act::Forge(Box::new(act)), cx));
                });
            }
            result
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_core::types::{AccountInput, HostAccount, MrAction, Provider};
    use detached_forge_fake::{
        Forge, Job, Kind, Mr, MrState, Pipeline as FakePipeline, Project, Seed, Status,
    };
    use gpui::TestAppContext;
    use serde_json::json;

    use super::*;
    use crate::calls::ForgeEdit;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;
    use crate::workspace::Workspace;
    use crate::{invalidate, wait_until};

    /// A resource under `policy` whose loads count up and return `value`'s current one, failing on
    /// None.
    fn counted<T: Clone + Send + 'static>(
        cx: &mut TestAppContext,
        policy: Policy<T>,
        value: &Arc<Mutex<Option<T>>>,
    ) -> (Interest<T>, Arc<Mutex<usize>>) {
        let n = Arc::new(Mutex::new(0));
        let (loads, value) = (n.clone(), value.clone());
        let r = cx.update(|cx| {
            resource::get(cx, "counted".into(), || {
                Resource::new(policy, move |_| {
                    let (n, value) = (loads.clone(), value.clone());
                    move || {
                        *n.lock().unwrap() += 1;
                        let value = value.lock().unwrap().clone();
                        value.ok_or(detached_core::error::Error::Other("down".into()))
                    }
                })
            })
        });
        let held = cx.update(|cx| Interest::new(r, cx));
        settle(cx, &held);
        (held, n)
    }

    fn settle<T: Send + 'static>(cx: &mut TestAppContext, held: &Interest<T>) {
        wait_until(cx, |cx| !held.read(cx).loading());
    }

    /// The loads `secs` on the clock start.
    fn tick<T: Send + 'static>(
        cx: &mut TestAppContext,
        held: &Interest<T>,
        n: &Arc<Mutex<usize>>,
        secs: u64,
    ) -> usize {
        let before = *n.lock().unwrap();
        cx.executor().advance_clock(Duration::from_secs(secs));
        settle(cx, held);
        *n.lock().unwrap() - before
    }

    fn pipeline(status: &str) -> Vec<Pipeline> {
        let p = json!({
            "id": 1, "project": { "host": "h", "path": "g/a" }, "status": status, "ref": "main",
            "sha": "abc", "source": "push", "created": 0, "started": null, "finished": null,
            "webUrl": "", "cancellable": false, "retryable": false,
        });
        vec![serde_json::from_value(p).unwrap()]
    }

    #[gpui::test]
    fn a_pipeline_polls_every_5_s_only_while_it_runs_held_and_shown(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let value = Arc::new(Mutex::new(Some(pipeline("running"))));
        let (held, n) = counted(cx, PIPELINES, &value);
        assert_eq!(tick(cx, &held, &n, 4), 0);
        assert_eq!(tick(cx, &held, &n, 1), 1);
        cx.update(|cx| invalidate::set_visible(cx, false));
        assert_eq!(tick(cx, &held, &n, 5), 0, "the window is hidden");
        cx.update(|cx| invalidate::set_visible(cx, true));
        *value.lock().unwrap() = Some(pipeline("success"));
        assert_eq!(tick(cx, &held, &n, 5), 1);
        assert_eq!(tick(cx, &held, &n, 5), 0, "it no longer runs");
        assert_eq!(tick(cx, &held, &n, 5), 0);
        *value.lock().unwrap() = Some(pipeline("pending"));
        cx.update(|cx| held.refresh(cx));
        settle(cx, &held);
        assert_eq!(tick(cx, &held, &n, 5), 1, "pending polls too");
        assert_eq!(*n.lock().unwrap(), 5);
    }

    #[gpui::test]
    fn the_mr_list_polls_every_60_s(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let value = Arc::new(Mutex::new(Some(Listed::Mrs(vec![]))));
        let (held, n) = counted(cx, MRS, &value);
        assert_eq!(tick(cx, &held, &n, 59), 0);
        assert_eq!(tick(cx, &held, &n, 1), 1);
        assert_eq!(tick(cx, &held, &n, 60), 1);
    }

    #[gpui::test]
    fn the_mr_list_polls_after_a_failed_first_load(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let value = Arc::new(Mutex::new(None));
        let (held, n) = counted(cx, MRS, &value);
        assert!(cx.read(|cx| held.read(cx).error.is_some()));
        *value.lock().unwrap() = Some(Listed::Mrs(vec![]));
        assert_eq!(tick(cx, &held, &n, 60), 1);
        assert!(cx.read(|cx| held.read(cx).value.is_some()));
    }

    #[gpui::test]
    fn pipelines_that_failed_to_load_do_not_poll(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (held, n) = counted(cx, PIPELINES, &Arc::new(Mutex::new(None)));
        assert_eq!(tick(cx, &held, &n, 5), 0);
    }

    #[gpui::test]
    fn forge_reads_match_on_loopback_and_fetch_refreshes_the_branch_mr(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let repo = sb.path("repos/app");
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
        let origin = format!("{}/group/app.git", forge.gitlab());
        sb.git(&repo, &["remote", "add", "origin", &origin]);
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/feature", "HEAD"],
        );
        sb.git(
            &repo,
            &["switch", "-c", "feature", "--track", "origin/feature"],
        );
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let mr = Mr {
            number: 1,
            title: "Add feature".into(),
            description: String::new(),
            author: "tester".into(),
            state: MrState::Open,
            draft: false,
            source_branch: "feature".into(),
            target_branch: "main".into(),
            base_sha: sha.clone(),
            head_sha: sha.clone(),
            source: None,
        };
        let mut seed = Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![mr],
                pipelines: vec![FakePipeline {
                    id: 20,
                    r#ref: "feature".into(),
                    sha,
                    status: Status::Success,
                    jobs: vec![Job {
                        id: 21,
                        name: "build".into(),
                        stage: "test".into(),
                        status: Status::Running,
                        log: "one λ\n".into(),
                    }],
                    source: None,
                }],
                issues: vec![],
                git: None,
            }],
        };
        forge.reset(seed.clone());
        let account = AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: "GitLab".into(),
            token: Some("gitlab-token".into()),
        };
        api::save_account(&sb.state, account).unwrap();
        let path = repo.to_str().unwrap();
        api::mr_action(
            &sb.state,
            path,
            1,
            &MrAction::Comment {
                body: "Review note".into(),
            },
        )
        .unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let folder = repo.parent().unwrap().display().to_string();
        state.add_folder(None, folder).unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| Workspace::get(cx).current().is_some());
        let mrs = cx.update(|cx| {
            let current = Workspace::get(cx).current().unwrap().to_string();
            let scope = Workspace::get(cx).scope().clone();
            Interest::new(super::mrs(cx, scope, &current, MrFilter::Open), cx)
        });
        settle(cx, &mrs);
        cx.read(|cx| match &mrs.read(cx).value {
            Some(Listed::Mrs(l)) => assert_eq!(l.iter().map(|m| m.number).collect::<Vec<_>>(), [1]),
            Some(Listed::Setup(s)) => panic!("{s}"),
            None => panic!("{:?}", mrs.read(cx).error),
        });
        let chip = cx.update(|cx| {
            let scope = Workspace::get(cx).scope().clone();
            Interest::new(current_mr(cx, scope, path, "feature"), cx)
        });
        settle(cx, &chip);
        assert_eq!(
            cx.read(|cx| chip.read(cx).value.as_ref()?.as_ref().map(|mr| mr.number)),
            Some(1)
        );
        let mut client = cx.new_app();
        let _client = crate::boot(&mut client);
        let local = cx.read(|cx| Workspace::get(cx).scope().clone());
        let remote = cx.read(|host| {
            client.update(|cx| {
                Remote::loopback("home".into(), local.id().workspace.clone(), host, cx)
            })
        });
        wait_until(&mut client, |cx| {
            remote.read(cx).state() == &LinkState::Online
        });
        let scope = client.read(|cx| remote.read(cx).scope().clone());
        let read = |cx: &mut TestAppContext, scope: &Scope, cursor| {
            let (list, detail, pipes) = cx.update(|cx| {
                (
                    Interest::new(super::mrs(cx, scope.clone(), path, MrFilter::Open), cx),
                    Interest::new(super::mr(cx, scope.clone(), path, 1), cx),
                    Interest::new(
                        super::pipelines(cx, scope.clone(), path, Some(1), false),
                        cx,
                    ),
                )
            });
            settle(cx, &list);
            settle(cx, &detail);
            settle(cx, &pipes);
            let (list, mr, threads, pipeline) = cx.read(|cx| {
                let detail = detail.read(cx).value.as_ref().unwrap();
                (
                    list.read(cx).value.clone().unwrap(),
                    detail.mr.clone(),
                    detail.threads.clone(),
                    pipes.read(cx).value.as_ref().unwrap()[0].clone(),
                )
            });
            let jobs = cx.update(|cx| {
                Interest::new(
                    super::jobs(cx, scope.clone(), path, &pipeline.project, pipeline.id),
                    cx,
                )
            });
            settle(cx, &jobs);
            let stages = cx.read(|cx| jobs.read(cx).value.clone().unwrap());
            let log =
                cx.read(|cx| scope.job_log(cx, path.into(), pipeline.project.clone(), 21, cursor));
            let chunk = cx.foreground_executor().block_test(log).unwrap();
            (list, mr, threads, pipeline, stages, chunk)
        };
        let home = read(cx, &local, 0);
        let mirror = read(&mut client, &scope, 0);
        assert_eq!(home, mirror);
        assert_eq!(home.2[0].notes[0].body, "Review note");
        assert_eq!(
            (home.5.text.as_str(), home.5.next, home.5.complete),
            ("one λ\n", 7, false)
        );
        forge.append(
            Kind::Gitlab,
            "group/app",
            21,
            "two\n",
            Some(Status::Success),
        );
        let next = read(&mut client, &scope, mirror.5.next).5;
        assert_eq!(
            (next.text.as_str(), next.next, next.complete),
            ("two\n", 11, true)
        );

        let review = |project| {
            let edit = ForgeEdit::Review {
                project,
                number: 1,
                action: MrAction::Approve {
                    head_sha: home.1.head_sha.clone(),
                },
            };
            let done = client.read(|cx| scope.edit_forge(cx, path.into(), edit));
            client.foreground_executor().block_test(done)
        };
        let project = home.1.target_project.clone();
        let stale = detached_core::types::Project {
            path: "group/old".into(),
            ..project.clone()
        };
        let approved = || {
            forge
                .writes()
                .iter()
                .any(|w| w.path.ends_with("/merge_requests/1/approve"))
        };
        assert!(
            review(stale)
                .unwrap_err()
                .to_string()
                .contains("project changed")
        );
        assert!(!approved());
        review(project).unwrap();
        assert!(approved());
        wait_until(cx, |cx| {
            chip.read(cx)
                .value
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|mr| mr.approved)
        });

        seed.projects[0].mrs.clear();
        forge.reset(seed);
        cx.update(|cx| {
            let scope = Workspace::get(cx).local_id().clone();
            invalidate::fetched(cx, &scope, path);
        });
        settle(cx, &chip);
        assert!(cx.read(|cx| matches!(chip.read(cx).value, Some(None))));
    }

    #[gpui::test]
    fn mr_comparison_fetches_missing_objects_on_the_host(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let checkout = sb.clone_pair("host").canonicalize().unwrap();
        let seed = sb.path("seed");
        let base = sb.git(&checkout, &["rev-parse", "HEAD"]);
        let head = sb.commit(&seed, "review.txt", "review\n", "Review change");
        sb.git(
            &seed,
            &["push", "-q", "origin", "HEAD:refs/merge-requests/1/head"],
        );
        let bare = sb.path("origin.git");
        sb.git(&bare, &["update-server-info"]);
        sb.git(
            &checkout,
            &[
                "remote",
                "set-url",
                "origin",
                &format!("{}/group/app.git", forge.gitlab()),
            ],
        );
        let refs = sb.git(&checkout, &["for-each-ref"]);
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![Mr {
                    number: 1,
                    title: "Review change".into(),
                    description: String::new(),
                    author: "tester".into(),
                    state: MrState::Open,
                    draft: false,
                    source_branch: "review".into(),
                    target_branch: "main".into(),
                    base_sha: base.clone(),
                    head_sha: head.clone(),
                    source: None,
                }],
                pipelines: vec![],
                issues: vec![],
                git: Some(bare.display().to_string()),
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        let path = checkout.display().to_string();
        let mr = api::get_mr(&sb.state, &path, 1).unwrap();
        assert!(api::merge_base(&sb.state, &path, &base, &head).is_err());
        let (workspace, _) = api::add_folder_in(&sb.state, None, path.clone()).unwrap();
        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        let host = cx.new_app();
        host.update(|cx| crate::init(core.clone(), cx));
        let remote =
            host.read(|host| cx.update(|cx| Remote::loopback("home".into(), workspace, host, cx)));
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let compare = |fetch| {
            let task = cx.read(|cx| scope.mr_comparison(cx, path.clone(), mr.clone(), fetch));
            cx.foreground_executor().block_test(task)
        };
        assert!(compare(false).is_err());
        let (diff, _) = compare(true).unwrap();
        assert_eq!((diff.base, diff.head), (base, head));
        assert_eq!(diff.files[0].path, "review.txt");
        let fetched = std::fs::read_to_string(checkout.join(".git/FETCH_HEAD")).unwrap();
        assert_eq!(
            fetched.split_whitespace().next(),
            Some(mr.head_sha.as_str())
        );
        let after = detached_core::git::runner::out(
            &core.env(),
            &checkout,
            &["for-each-ref"],
            detached_core::git::runner::Kind::Read,
        )
        .unwrap();
        assert_eq!(after.trim(), refs);
    }

    #[test]
    fn names_what_is_missing_to_load_mrs() {
        let h = |account: Option<&str>, ambiguous, remote: Option<&str>| ForgeHosts {
            mr_remote: remote.map(String::from),
            hosts: vec![HostAccount {
                host: "h".into(),
                remotes: vec!["origin".into()],
                account_id: account.map(String::from),
                ambiguous,
            }],
        };
        let says = |h: ForgeHosts| setup_problem(&h).unwrap_or_default();
        assert_eq!(setup_problem(&h(Some("a"), false, Some("origin"))), None);
        assert!(says(h(None, false, Some("origin"))).starts_with("No account for h"));
        assert!(says(h(None, true, Some("origin"))).starts_with("Several accounts fit h"));
        assert!(says(h(Some("a"), false, None)).starts_with("Choose the remote"));
        assert_eq!(
            says(h(Some("a"), false, Some("up"))),
            "Remote up is not on a forge."
        );
    }

    #[gpui::test]
    fn loaded_mrs_reads_current_mr_and_all_filters(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let dir = sb.path("repos/app");
        std::fs::create_dir_all(&dir).unwrap();
        sb.git(&dir, &["init", "-q"]);
        sb.commit(&dir, "f", "x\n", "initial");
        let sha = sb.git(&dir, &["rev-parse", "HEAD"]);
        sb.git(
            &dir,
            &[
                "remote",
                "add",
                "origin",
                &format!("{}/group/app.git", forge.gitlab()),
            ],
        );
        sb.git(
            &dir,
            &["update-ref", "refs/remotes/origin/DET-101-login", "HEAD"],
        );
        sb.git(
            &dir,
            &[
                "switch",
                "-c",
                "DET-101-login",
                "--track",
                "origin/DET-101-login",
            ],
        );
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![
                    Mr {
                        number: 1,
                        title: "DET-101 Login".into(),
                        description: String::new(),
                        author: "tester".into(),
                        state: MrState::Open,
                        draft: false,
                        source_branch: "DET-101-login".into(),
                        target_branch: "main".into(),
                        base_sha: sha.clone(),
                        head_sha: sha.clone(),
                        source: None,
                    },
                    Mr {
                        number: 2,
                        title: "DET-102 Search".into(),
                        description: String::new(),
                        author: "tester".into(),
                        state: MrState::Open,
                        draft: false,
                        source_branch: "DET-102-search".into(),
                        target_branch: "main".into(),
                        base_sha: sha.clone(),
                        head_sha: sha,
                        source: None,
                    },
                ],
                pipelines: vec![],
                issues: vec![],
                git: None,
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let folder = dir.parent().unwrap().display().to_string();
        state.add_folder(None, folder).unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| Workspace::get(cx).current().is_some());
        let (path, scope) = cx.read(|cx| {
            let w = Workspace::get(cx);
            (w.current().unwrap().to_string(), w.scope().clone())
        });
        wait_until(cx, |cx| {
            crate::repo::Repo::get_in(cx, scope.id(), &path)
                .and_then(crate::repo::Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("DET-101-login")
        });

        let cur = cx.update(|cx| {
            Interest::new(
                super::current_mr(cx, scope.clone(), &path, "DET-101-login"),
                cx,
            )
        });
        settle(cx, &cur);
        let nums: Vec<u64> = cx.read(|cx| {
            super::loaded_mrs(cx, scope.id(), &path)
                .into_iter()
                .map(|m| m.number)
                .collect()
        });
        assert_eq!(nums, vec![1]);

        let mine =
            cx.update(|cx| Interest::new(super::mrs(cx, scope.clone(), &path, MrFilter::Mine), cx));
        settle(cx, &mine);
        let mut nums: Vec<u64> = cx.read(|cx| {
            super::loaded_mrs(cx, scope.id(), &path)
                .into_iter()
                .map(|m| m.number)
                .collect()
        });
        nums.sort();
        assert_eq!(nums, vec![1, 2]);
    }

    #[test]
    fn open_mr_rechecks_branch_and_push_state_and_allows_fork_same_branch() {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let repo = sb.path("repos/app");
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q", "-b", "main"]);
        sb.commit(&repo, "f", "x\n", "initial");
        sb.git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                &format!("{}/group/app.git", forge.gitlab()),
            ],
        );
        sb.git(
            &repo,
            &[
                "remote",
                "add",
                "fork",
                &format!("{}/fork/app.git", forge.gitlab()),
            ],
        );
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/feature", "HEAD"],
        );
        sb.git(
            &repo,
            &["switch", "-c", "feature", "--track", "origin/feature"],
        );
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![
                Project {
                    forge: Kind::Gitlab,
                    path: "group/app".into(),
                    default_branch: "main".into(),
                    mrs: vec![],
                    pipelines: vec![],
                    issues: vec![],
                    git: None,
                },
                Project {
                    forge: Kind::Gitlab,
                    path: "fork/app".into(),
                    default_branch: "main".into(),
                    mrs: vec![],
                    pipelines: vec![],
                    issues: vec![],
                    git: None,
                },
            ],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();

        let path = repo.display().to_string();
        let open_act = |title: &str, target: Option<&str>| ForgeAct {
            op: ForgeOp::OpenMr,
            repo: None,
            mr: None,
            issue: None,
            thread: None,
            pipeline: None,
            job: None,
            title: Some(title.into()),
            description: None,
            target: target.map(String::from),
            draft: None,
            body: None,
            ref_: None,
            workflow: None,
            variables: None,
        };

        // Unpushed commit added while waiting for confirmation is rejected on execute.
        let prep = prepare_act(&sb.state, &path, "app", &open_act("Feat", None)).unwrap();
        sb.commit(&repo, "g", "y\n", "unpushed");
        let err = run_prepared(&sb.state, &path, prep).unwrap_err();
        assert!(err.contains("unpushed"), "{err}");
        assert!(forge.writes().is_empty());

        // Switching to another pushed branch while waiting is rejected on execute.
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/feature", "HEAD"],
        );
        let prep = prepare_act(&sb.state, &path, "app", &open_act("Feat", None)).unwrap();
        sb.git(&repo, &["update-ref", "refs/remotes/origin/other", "HEAD"]);
        sb.git(&repo, &["switch", "-c", "other", "--track", "origin/other"]);
        let err = run_prepared(&sb.state, &path, prep).unwrap_err();
        assert!(err.contains("changed"), "{err}");
        assert!(forge.writes().is_empty());

        // Fork MR with the same branch name as target (`fork/app:main` -> `group/app:main`) is allowed.
        sb.git(&repo, &["update-ref", "refs/remotes/fork/main", "HEAD"]);
        sb.git(&repo, &["switch", "-C", "main", "--track", "fork/main"]);
        assert!(
            prepare_act(
                &sb.state,
                &path,
                "app",
                &open_act("From fork", Some("main"))
            )
            .is_ok()
        );
    }

    #[gpui::test]
    fn per_item_forge_resources_evict_when_their_interest_drops(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let repo = "/tmp/fake-repo";

        let mr = cx.update(|cx| current_mr(cx, scope.clone(), repo, "feat"));
        let mr_weak = mr.downgrade();
        let mr_held = cx.update(|cx| Interest::new(mr, cx));
        drop(mr_held);
        cx.update(|_| {});
        assert!(mr_weak.upgrade().is_none());

        let mr_pipe = cx.update(|cx| pipelines(cx, scope.clone(), repo, Some(7), false));
        let mr_pipe_weak = mr_pipe.downgrade();
        let mr_pipe_held = cx.update(|cx| Interest::new(mr_pipe, cx));
        drop(mr_pipe_held);
        cx.update(|_| {});
        assert!(mr_pipe_weak.upgrade().is_none());

        let all_pipe = cx.update(|cx| pipelines(cx, scope.clone(), repo, None, true));
        let all_pipe_weak = all_pipe.downgrade();
        let all_pipe_held = cx.update(|cx| Interest::new(all_pipe, cx));
        drop(all_pipe_held);
        cx.update(|_| {});
        assert!(all_pipe_weak.upgrade().is_none());

        // Active-branch pipelines stay retained so `loaded_pipelines` can read them without an active view.
        let branch_pipe = cx.update(|cx| pipelines(cx, scope.clone(), repo, None, false));
        let branch_held = cx.update(|cx| Interest::new(branch_pipe, cx));
        drop(branch_held);
        cx.update(|_| {});
        assert!(cx.read(|cx| loaded_pipelines(cx, repo).is_some()));
    }
}
