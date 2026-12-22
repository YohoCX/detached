//! What the next step's button and its menu do.

use detached_core::error::Result;
use detached_core::sessions::acceptance::{Action, Row, Selection};
use detached_core::types::{MergeMethod, MergeRequest, MrAction, PipelineAction, PipelineStatus};
use futures::future::join_all;
use gpui_kit::{App, Context, Task, Window};
use kernel::activity;
use kernel::calls::ForgeEdit;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::super::tell::tell;
use super::facts::{Facts, RepoFacts, set};
use super::{Mission, facts};
use crate::panel;

/// What of a failed check's log the agent gets.
const LOG_TAIL: usize = 12_000;

/// The end of `log`, from the start of a line.
fn tail(log: &str) -> &str {
    if log.len() <= LOG_TAIL {
        return log;
    }
    let mut from = log.len() - LOG_TAIL;
    while !log.is_char_boundary(from) {
        from += 1;
    }
    let rest = &log[from..];
    rest.split_once('\n').map_or(rest, |(_, rest)| rest)
}

fn fix_prompt(job: &str, repo: &str, log: &str) -> String {
    let ask = format!("The check `{job}` failed in {repo}. Find out why, repair it and push.");
    match tail(log).trim() {
        "" => ask,
        log => format!("{ask}\n\nThe end of its log:\n\n```\n{log}\n```"),
    }
}

/// Runs `done` and says when it failed.
pub(in crate::sessions) fn report(done: Task<Result<()>>, cx: &App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}

/// Runs `action` on the repositories whose row allows it.
pub(in crate::sessions) fn accept(
    facts: &Facts,
    action: Action,
    allowed: impl Fn(&Row) -> bool,
    cx: &App,
) {
    let rows = facts.repos.iter().filter_map(|r| facts.row(&r.path, cx));
    let rows: Vec<Selection> = (rows.filter(|r| allowed(r)))
        .filter_map(Row::selection)
        .collect();
    let id = set(cx).map(|s| s.id.clone());
    if let Some(id) = id.filter(|_| !rows.is_empty()) {
        let scope = Workspace::get(cx).scope();
        report(scope.accept_session(cx, id, rows, action), cx);
    }
}

/// Gives the agent the log of the check that failed in `repo`.
pub(super) fn fix(repo: &RepoFacts, cx: &App) {
    let checks = repo.checks(cx);
    let failed = checks
        .iter()
        .find(|c| c.job.status == PipelineStatus::Failed && !c.job.allow_failure);
    let job = failed.map_or_else(|| "pipeline".to_owned(), |c| c.job.name.clone());
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let of = (scope.id().clone(), w.session_id().to_owned());
    let log = failed.map(|c| {
        let project = c.run.project.clone();
        scope.job_log(cx, repo.path.clone(), project, c.job.id, 0)
    });
    let name = repo.name.clone();
    kernel::spawn(cx, async move |cx| {
        let log = match log {
            Some(log) => log.await.map(|log| log.text).unwrap_or_default(),
            None => String::new(),
        };
        cx.update(|cx| {
            let w = Workspace::get(cx);
            if (w.scope().id(), w.session_id()) == (&of.0, of.1.as_str()) {
                tell(fix_prompt(&job, &name, &log), cx);
            }
        });
    })
    .detach();
}

/// Asks the agent to bring the target branch in.
pub(super) fn resolve_prompt(repos: &[&RepoFacts], cx: &App) -> String {
    let lines = repos.iter().filter_map(|r| {
        let mr = r.mr(cx)?;
        let (from, into) = (&mr.source_branch, &mr.target_branch);
        Some(format!("- {}: `{from}` conflicts with `{into}`", r.name))
    });
    let lines: Vec<_> = lines.collect();
    let ask = "Bring the target branch in, resolve the conflicts, check the result and push.";
    format!("{ask}\n\n{}", lines.join("\n"))
}

/// How an open merge request is merged.
#[derive(Clone, Default)]
pub(super) struct How {
    pub method: Option<MergeMethod>,
    pub delete: bool,
    /// When its checks pass.
    pub later: bool,
}

impl How {
    fn action(&self, mr: &MergeRequest) -> MrAction {
        let method = self.method.clone().filter(|m| mr.merge_methods.contains(m));
        let method = method.or_else(|| mr.merge_methods.first().cloned());
        MrAction::Merge {
            method: method.unwrap_or(MergeMethod::Merge),
            delete_source_branch: self.delete && mr.can_delete_source_branch,
            auto_merge: self.later,
            head_sha: mr.head_sha.clone(),
        }
    }
}

impl Mission {
    /// Merges the open merge requests of `repos` on their servers.
    pub(super) fn merge(&mut self, repos: &[String], how: &How, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let facts = self.facts.read(cx);
        let merges: Vec<_> = facts
            .repos
            .iter()
            .filter(|r| repos.contains(&r.path))
            .filter_map(|r| {
                let mr = r.mr(cx)?;
                let edit = ForgeEdit::Review {
                    project: mr.target_project.clone(),
                    number: mr.number,
                    action: how.action(mr),
                };
                let done = scope.edit_forge(cx, r.path.clone(), edit);
                let name = r.name.clone();
                Some(async move { (name, done.await) })
            })
            .collect();
        self.busy = true;
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = join_all(merges).await;
            this.update(cx, |this, cx| {
                for (name, result) in done {
                    if let Err(error) = result {
                        let words = format!("{name} was not merged: {error}");
                        activity::say(words, true, cx);
                    }
                }
                this.busy = false;
                this.facts.clone().update(cx, |facts, cx| facts.refresh(cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// Runs the failed checks of `repo` again, or its whole last run.
pub(in crate::sessions) fn run_again(repo: &RepoFacts, cx: &App) {
    let scope = Workspace::get(cx).scope().clone();
    for run in repo.last_runs(cx).into_iter().filter(|run| run.retryable) {
        let action = match run.status {
            PipelineStatus::Failed => PipelineAction::RetryFailed,
            _ => PipelineAction::Retry,
        };
        let edit = ForgeEdit::Pipeline {
            project: run.project.clone(),
            id: run.id,
            action,
        };
        report(scope.edit_forge(cx, repo.path.clone(), edit), cx);
    }
}

/// Opens the log of a check in the panel.
pub(in crate::sessions) fn open_log(
    repo: &str,
    check: &facts::Check,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let doc = Doc::Job {
        repo: repo.into(),
        project: check.run.project.clone(),
        pipeline: Some(check.run.id),
        id: check.job.id,
        name: check.job.name.clone(),
    };
    move |window, cx| panel::open_doc(doc.clone(), window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_gets_the_end_of_the_log() {
        let short = fix_prompt("lint", "web", "error: unused\n");
        assert!(short.starts_with("The check `lint` failed in web."));
        assert!(short.ends_with("```\nerror: unused\n```"));
        assert!(!fix_prompt("lint", "web", " \n").contains("log"));
        let long: String = (0..5000).map(|n| format!("line {n} ы\n")).collect();
        let end = tail(&long);
        assert!(end.len() <= LOG_TAIL && end.starts_with("line "));
        assert!(end.ends_with("line 4999 ы\n"));
    }
}
