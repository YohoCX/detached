//! What the forge views share: a repo's MRs, its branch's MR and its pipelines.

mod prepare;
mod resources;

use std::path::Path;

use detached_core::asks::Danger;
use detached_core::backend::{Answer as ReplyAnswer, Reply, Tool};
use detached_core::forge as core_forge;
use detached_core::host::{Act, ForgeAct, ForgeOp};
use detached_core::said::{NO_REMOTE, Setup};
use detached_core::state::AppState;
use detached_core::types::{
    CreateMr, ForgeHosts, JobAction, MergeMethod, MrAction, NewMr, PipelineAction, Project,
    RunPipeline,
};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use crate::blocking;
use crate::host::Identity;
use crate::invalidate;
use crate::resource::On;
use crate::session::Session;

pub use resources::*;

pub const ACT_KIND: &str = "forge";

/// Why MRs cannot load for a repo; None when they can.
pub fn setup_problem(h: &ForgeHosts) -> Option<Setup> {
    if h.hosts.is_empty() {
        return Some(Setup::NoRemote(NO_REMOTE.into()));
    }
    let Some(remote) = &h.mr_remote else {
        return Some("Choose the remote to use in Settings.".into());
    };
    let Some(host) = h.hosts.iter().find(|x| x.remotes.contains(remote)) else {
        return Some(format!("Remote {remote} is not on GitLab or GitHub.").into());
    };
    match (&host.account_id, host.ambiguous) {
        (Some(_), _) => None,
        (None, true) => {
            let words = format!(
                "Several accounts fit {}; choose one in Settings.",
                host.host
            );
            Some(words.into())
        }
        (None, false) => Some(Setup::NoAccount(format!(
            "No account for {}; add one in Settings.",
            host.host
        ))),
    }
}

enum Prepared {
    OpenMr {
        input: CreateMr,
        source: NewMr,
        card: Tool,
    },
    SetDraft {
        mr: u64,
        draft: bool,
        danger: Danger,
        card: Tool,
    },
    CloseMr {
        mr: u64,
        danger: Danger,
        card: Tool,
    },
    ReopenMr {
        mr: u64,
        danger: Danger,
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
        danger: Option<Danger>,
        card: Tool,
    },
    CancelPipeline {
        project: Project,
        pipeline: u64,
        card: Tool,
    },
    RunPipeline {
        input: RunPipeline,
        danger: Option<Danger>,
        card: Tool,
    },
    Approve {
        mr: u64,
        head_sha: String,
        danger: Danger,
        card: Tool,
    },
    Merge {
        mr: u64,
        method: MergeMethod,
        delete_source_branch: bool,
        head_sha: String,
        danger: Danger,
        card: Tool,
    },
}

impl Prepared {
    fn card(&self) -> Tool {
        match self {
            Prepared::OpenMr { card, .. }
            | Prepared::SetDraft { card, .. }
            | Prepared::CloseMr { card, .. }
            | Prepared::ReopenMr { card, .. }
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

    fn danger(&self) -> Option<Danger> {
        match self {
            Prepared::SetDraft { danger, .. }
            | Prepared::CloseMr { danger, .. }
            | Prepared::ReopenMr { danger, .. }
            | Prepared::Approve { danger, .. }
            | Prepared::Merge { danger, .. } => Some(danger.clone()),
            Prepared::RetryJob { danger, .. } | Prepared::RunPipeline { danger, .. } => {
                danger.clone()
            }
            _ => None,
        }
    }

    fn invalidation(&self, repo: String) -> Option<On> {
        match self {
            Prepared::OpenMr { .. }
            | Prepared::SetDraft { .. }
            | Prepared::CloseMr { .. }
            | Prepared::ReopenMr { .. }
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

fn prepare_act(
    core: &AppState,
    repo_path: &str,
    repo_name: &str,
    act: &ForgeAct,
) -> std::result::Result<Prepared, String> {
    let path = Path::new(repo_path);
    match act.op {
        ForgeOp::OpenMr => prepare::open_mr(core, path, repo_path, repo_name, act),
        ForgeOp::SetDraft => prepare::set_draft(core, path, repo_path, act),
        ForgeOp::CloseMr => prepare::close_mr(core, path, repo_path, act),
        ForgeOp::ReopenMr => prepare::reopen_mr(core, path, repo_path, act),
        ForgeOp::Comment => prepare::comment(repo_path, act),
        ForgeOp::Reply => prepare::reply(core, path, repo_path, act),
        ForgeOp::Resolve | ForgeOp::Unresolve => prepare::resolve(repo_path, act),
        ForgeOp::RetryJob => prepare::retry_job(core, path, repo_path, act),
        ForgeOp::CancelPipeline => prepare::cancel_pipeline(core, path, repo_path, act),
        ForgeOp::RunPipeline => prepare::run_pipeline(core, path, repo_path, act),
        ForgeOp::Approve => prepare::approve(core, path, repo_path, act),
        ForgeOp::Merge => prepare::merge(core, path, repo_path, act),
    }
}

fn run_prepared(
    core: &AppState,
    repo_path: &str,
    prep: Prepared,
) -> std::result::Result<Value, String> {
    let path = Path::new(repo_path);
    let mr_act =
        |mr, action| core_forge::mr_action(core, path, mr, &action).map_err(|e| e.to_string());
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
        Prepared::SetDraft { mr, draft, .. } => {
            mr_act(mr, MrAction::SetDraft { draft })?;
            Ok(json!({"ok": true, "mr": mr, "draft": draft}))
        }
        Prepared::CloseMr { mr, .. } => {
            mr_act(mr, MrAction::Close)?;
            Ok(json!({"ok": true, "mr": mr, "state": "closed"}))
        }
        Prepared::ReopenMr { mr, .. } => {
            mr_act(mr, MrAction::Reopen)?;
            Ok(json!({"ok": true, "mr": mr, "state": "open"}))
        }
        Prepared::CommentMr { mr, body, .. } => {
            mr_act(mr, MrAction::Comment { body })?;
            Ok(json!({"ok": true, "mr": mr}))
        }
        Prepared::CommentIssue { issue, body, .. } => {
            core_forge::comment_issue(core, path, issue, &body).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "issue": issue}))
        }
        Prepared::Reply {
            mr, reply_to, body, ..
        } => {
            mr_act(mr, MrAction::Reply { reply_to, body })?;
            Ok(json!({"ok": true, "mr": mr}))
        }
        Prepared::Resolve {
            mr,
            thread_id,
            resolved,
            ..
        } => {
            mr_act(
                mr,
                MrAction::Resolve {
                    thread_id,
                    resolved,
                },
            )?;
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
            mr_act(mr, MrAction::Approve { head_sha })?;
            Ok(json!({"ok": true, "mr": mr, "approved": true}))
        }
        Prepared::Merge {
            mr,
            method,
            delete_source_branch,
            head_sha,
            ..
        } => {
            mr_act(
                mr,
                MrAction::Merge {
                    method,
                    delete_source_branch,
                    auto_merge: false,
                    head_sha,
                },
            )?;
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
            let danger = prep.danger();
            let on = prep.invalidation(repo_path.clone());
            let (said, answer) = oneshot::channel();
            let reply = Reply::new(move |a| _ = said.send(a));
            cx.update(|cx| {
                me.update(cx, |s, cx| {
                    if !s.same_turn(Some(at)) {
                        return;
                    }
                    match danger {
                        Some(danger) => s.ask_owner(card, danger, reply, cx),
                        None => s.ask_action(card, None, reply, cx),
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
mod tests;
