use std::path::Path;

use detached_core::asks::{self, Danger, Row};
use detached_core::backend::{self, Tool};
use detached_core::forge as core_forge;
use detached_core::host::{ForgeAct, ForgeOp};
use detached_core::state::AppState;
use detached_core::types::{CreateMr, MergeMethod, MrState, Project, RunPipeline};
use serde_json::{Value, json};

use super::{ACT_KIND, Prepared};

fn forge_card(title: String, input: Value) -> Tool {
    Tool {
        id: backend::random(),
        kind: Some(ACT_KIND.into()),
        title: Some(title),
        input: Some(input),
        ..Default::default()
    }
}

/// The danger of running what is named as a deploy.
fn deploy(core: &AppState, repo: &str, name: &str) -> Option<Danger> {
    asks::deploys(name).then(|| {
        Danger::new(
            Row::Main,
            &format!("run {name}"),
            "It puts something out to others",
        )
        .repo(&asks::repository(core, Path::new(repo)))
    })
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
) -> Result<Project, String> {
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

fn need_mr(act: &ForgeAct) -> Result<u64, String> {
    act.mr
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("{} needs `mr`.", act.op.as_str()))
}

fn need_body(act: &ForgeAct) -> Result<String, String> {
    act.body
        .as_deref()
        .filter(|b| !b.trim().is_empty())
        .map(String::from)
        .ok_or_else(|| format!("{} needs a non-empty `body`.", act.op.as_str()))
}

fn need_thread(act: &ForgeAct) -> Result<String, String> {
    act.thread
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .ok_or_else(|| format!("{} needs `thread`.", act.op.as_str()))
}

pub(super) fn open_mr(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    repo_name: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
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

pub(super) fn comment(repo_path: &str, act: &ForgeAct) -> Result<Prepared, String> {
    let body = need_body(act)?;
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

pub(super) fn reply(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
    let thread = need_thread(act)?;
    let body = need_body(act)?;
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

pub(super) fn resolve(repo_path: &str, act: &ForgeAct) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
    let thread_id = need_thread(act)?;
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

pub(super) fn retry_job(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let job = act
        .job
        .filter(|&j| j > 0)
        .ok_or_else(|| "retry_job needs `job`.".to_string())?;
    let project = resolve_pipeline_project(core, path, act.pipeline, act.mr)?;
    let pipeline = act
        .pipeline
        .filter(|&p| p > 0)
        .ok_or_else(|| "retry_job needs `pipeline`, the one the job is in.".to_string())?;
    let stages =
        core_forge::pipeline_jobs(core, path, &project, pipeline).map_err(|e| e.to_string())?;
    let name = (stages.into_iter().flat_map(|s| s.jobs))
        .find(|j| j.id == job)
        .map(|j| j.name)
        .ok_or_else(|| format!("Pipeline #{pipeline} has no job #{job}."))?;
    let card = forge_card(
        format!("retry job {name} (#{job}, pipeline #{pipeline})"),
        json!({"op": "retry_job", "repo": repo_path, "job": format!("#{job}"), "name": name,
            "pipeline": format!("#{pipeline}")}),
    );
    Ok(Prepared::RetryJob {
        project,
        job,
        danger: deploy(core, repo_path, &name),
        card,
    })
}

pub(super) fn cancel_pipeline(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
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

pub(super) fn run_pipeline(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let project = core_forge::pipeline_project(core, path).map_err(|e| e.to_string())?;
    let branch = match act.ref_.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => r.to_string(),
        None => detached_core::api::repo_status(core, repo_path)
            .map_err(|e| e.to_string())?
            .branch
            .ok_or_else(|| "HEAD is detached; pass `ref` to run_pipeline.".to_string())?,
    };
    let workflows = core_forge::workflows(core, path, &project).map_err(|e| e.to_string())?;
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
    let named = workflow.as_ref().and_then(|id| {
        let known = workflows.iter().find(|w| w.id == *id);
        deploy(core, repo_path, known.map_or(id, |w| &w.name))
            .or_else(|| deploy(core, repo_path, id))
    });
    Ok(Prepared::RunPipeline {
        danger: named,
        input: RunPipeline {
            project,
            branch,
            workflow,
            variables,
        },
        card,
    })
}

pub(super) fn approve(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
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
    let danger = Danger::new(
        Row::Name,
        "approve merge requests",
        "It approves in your name",
    );
    Ok(Prepared::Approve {
        danger: danger.repo(&asks::repository(core, path)),
        mr,
        head_sha: m.head_sha,
        card,
    })
}

pub(super) fn merge(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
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
    let into = &m.target_branch;
    let danger = Danger::new(
        Row::Main,
        &format!("merge into {into}"),
        format!("Others build on {into}"),
    )
    .repo(&asks::repository(core, path))
    .what(format!(
        "Merge #{mr} {} ({} → {into})",
        m.title, m.source_branch
    ));
    Ok(Prepared::Merge {
        danger,
        mr,
        method,
        delete_source_branch,
        head_sha: m.head_sha,
        card,
    })
}

pub(super) fn set_draft(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
    let draft = act
        .draft
        .ok_or_else(|| "set_draft needs `draft`.".to_string())?;
    let m = core_forge::get_mr(core, path, mr).map_err(|e| e.to_string())?;
    if m.state != MrState::Open {
        return Err(format!("MR #{mr} is not open."));
    }
    let (verb, action) = match draft {
        true => ("mark as draft", "mark merge request as draft"),
        false => (
            "mark ready for review",
            "mark merge request ready for review",
        ),
    };
    let card = forge_card(
        format!("{verb} MR #{mr}"),
        json!({
            "op": "set_draft",
            "repo": repo_path,
            "mr": format!("#{mr}"),
            "title": m.title,
            "draft": draft,
        }),
    );
    let danger = Danger::new(
        Row::Main,
        action,
        "It changes the merge request's review state",
    )
    .repo(&asks::repository(core, path))
    .what(format!(
        "{} #{mr} {}",
        if draft { "Mark as draft" } else { "Mark ready" },
        m.title
    ));
    Ok(Prepared::SetDraft {
        mr,
        draft,
        danger,
        card,
    })
}

pub(super) fn close_mr(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
    let m = core_forge::get_mr(core, path, mr).map_err(|e| e.to_string())?;
    if m.state != MrState::Open {
        return Err(format!("MR #{mr} is not open."));
    }
    let card = forge_card(
        format!("close MR #{mr}"),
        json!({
            "op": "close_mr",
            "repo": repo_path,
            "mr": format!("#{mr}"),
            "title": m.title,
        }),
    );
    let danger = Danger::new(
        Row::Main,
        "close merge requests",
        "It closes the merge request",
    )
    .repo(&asks::repository(core, path))
    .what(format!("Close #{mr} {}", m.title));
    Ok(Prepared::CloseMr { mr, danger, card })
}

pub(super) fn reopen_mr(
    core: &AppState,
    path: &Path,
    repo_path: &str,
    act: &ForgeAct,
) -> Result<Prepared, String> {
    let mr = need_mr(act)?;
    let m = core_forge::get_mr(core, path, mr).map_err(|e| e.to_string())?;
    if m.state != MrState::Closed {
        return Err(format!("MR #{mr} is not closed."));
    }
    let card = forge_card(
        format!("reopen MR #{mr}"),
        json!({
            "op": "reopen_mr",
            "repo": repo_path,
            "mr": format!("#{mr}"),
            "title": m.title,
        }),
    );
    let danger = Danger::new(
        Row::Main,
        "reopen merge requests",
        "It reopens the merge request",
    )
    .repo(&asks::repository(core, path))
    .what(format!("Reopen #{mr} {}", m.title));
    Ok(Prepared::ReopenMr { mr, danger, card })
}
