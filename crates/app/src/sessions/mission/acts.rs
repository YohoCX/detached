//! What the next step's button and its menu do.

use detached_core::backend::push_output_tail;
use detached_core::error::Result;
use detached_core::processes::gate::Status as GateStatus;
use detached_core::sessions::acceptance::{Action, Row, Selection};
use detached_core::types::{PipelineAction, PipelineStatus, Project};
use gpui_kit::{App, AsyncApp, Task, WeakEntity, Window};
use kernel::activity;
use kernel::calls::{ForgeEdit, Scope};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::super::tell::tell;
use super::Mission;
use super::facts;
use super::facts::{Facts, RepoFacts, set};
use crate::{panel, settings};

/// What of the logs of failed checks the agent gets.
const LOG_TAIL: usize = 12_000;
const MAX_JOB_PAGES: usize = 32;
const MAX_GATE_PAGES: usize = 256;

enum LogSource {
    Job {
        repo: String,
        project: Project,
        id: u64,
    },
    Gate {
        repo: String,
        id: String,
    },
    Inline(String),
    None,
}

/// The end of `log`, from the start of a line.
fn tail(log: &str, most: usize) -> &str {
    if log.len() <= most {
        return log;
    }
    let mut from = log.len() - most;
    while !log.is_char_boundary(from) {
        from += 1;
    }
    let rest = &log[from..];
    rest.split_once('\n').map_or(rest, |(_, rest)| rest)
}

fn fix_prompt(job: &str, repo: &str, log: &str, push: bool) -> String {
    let ask = match push {
        true => format!("The check `{job}` failed in {repo}. Find out why, repair it and push."),
        false => format!("The check `{job}` failed in {repo}. Find out why and repair it."),
    };
    match log.trim() {
        "" => ask,
        log => format!("{ask}\n\nThe end of its log:\n\n```\n{log}\n```"),
    }
}

async fn fetch_log(scope: &Scope, source: LogSource, cx: &mut AsyncApp) -> Result<String> {
    let mut raw = String::new();
    match source {
        LogSource::None => return Ok(raw),
        LogSource::Inline(text) => raw = text,
        LogSource::Job { repo, project, id } => {
            let mut offset = 0;
            for _ in 0..MAX_JOB_PAGES {
                let chunk = cx
                    .update(|cx| scope.job_log(cx, repo.clone(), project.clone(), id, offset))
                    .await?;
                push_output_tail(&mut raw, &chunk.text);
                if !chunk.more || chunk.next <= offset {
                    break;
                }
                offset = chunk.next;
            }
        }
        LogSource::Gate { repo, id } => {
            let mut offset = 0;
            for _ in 0..MAX_GATE_PAGES {
                let page = cx
                    .update(|cx| scope.gate_log(cx, repo.clone(), id.clone(), offset))
                    .await?;
                push_output_tail(&mut raw, &page.text);
                match page.next_offset {
                    Some(next) if next > offset => offset = next,
                    _ => break,
                }
            }
        }
    }
    Ok(detached_core::ansi::strip(&raw))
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

/// Whether the repository's check can run: there is one, and agents may work there.
pub(in crate::sessions) fn can_run_check(row: &Row, cx: &App) -> bool {
    row.can_check() && row.barred.is_none() && settings::agents_may_work(&row.repo, cx)
}

type FailedCheck = (String, String, bool, LogSource);

fn job_check(
    path: &str,
    repo: &str,
    project: &Project,
    job: &detached_core::types::Job,
) -> FailedCheck {
    let source = match job.downstream {
        true => LogSource::None,
        false => LogSource::Job {
            repo: path.to_owned(),
            project: project.clone(),
            id: job.id,
        },
    };
    (job.name.clone(), repo.to_owned(), true, source)
}

async fn load_failed_jobs(
    scope: &Scope,
    pending: Vec<(String, String, Project, u64)>,
    cx: &mut AsyncApp,
) -> std::result::Result<Vec<FailedCheck>, (String, detached_core::error::Error)> {
    let mut out = Vec::new();
    for (path, repo, project, pipeline) in pending {
        let stages = cx
            .update(|cx| scope.pipeline_jobs(cx, path.clone(), project.clone(), pipeline))
            .await
            .map_err(|error| (repo.clone(), error))?;
        let jobs = stages
            .iter()
            .flat_map(|s| &s.jobs)
            .filter(|j| j.status == PipelineStatus::Failed && !j.allow_failure);
        out.extend(jobs.map(|j| job_check(&path, &repo, &project, j)));
    }
    Ok(out)
}

/// Gives the agent every check that failed in `repos`, with the end of its log.
pub(super) fn fix(
    mission: WeakEntity<Mission>,
    facts: &Facts,
    repos: &[&RepoFacts],
    cx: &App,
) -> bool {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let of = (scope.id().clone(), w.session_id().to_owned());
    let mut failed = Vec::new();
    let mut pending = Vec::new();
    for repo in repos {
        let before = failed.len();
        let checks = repo
            .checks(cx)
            .into_iter()
            .filter(|c| c.job.status == PipelineStatus::Failed && !c.job.allow_failure);
        failed.extend(checks.map(|c| job_check(&repo.path, &repo.name, &c.run.project, c.job)));
        let had_forge = failed.len() > before;
        if let Some(row) = facts.row(&repo.path, cx)
            && let Ok(GateStatus::Failed(summary)) = &row.gate
        {
            let source = match &row.gate_log {
                Some(id) => LogSource::Gate {
                    repo: repo.path.clone(),
                    id: id.clone(),
                },
                None => LogSource::Inline(summary.clone()),
            };
            failed.push((
                "Repository's check".to_owned(),
                repo.name.clone(),
                repo.mr(cx).is_some(),
                source,
            ));
        }
        if !had_forge {
            for run in repo.last_runs(cx) {
                if run.status == PipelineStatus::Failed
                    || !repo.jobs_loaded(cx) && kernel::forge::active(&run.status)
                {
                    pending.push((
                        repo.path.clone(),
                        repo.name.clone(),
                        run.project.clone(),
                        run.id,
                    ));
                }
            }
        }
    }
    if failed.is_empty() && pending.is_empty() {
        return false;
    }
    kernel::spawn(cx, async move |cx| {
        match load_failed_jobs(&scope, pending, cx).await {
            Ok(loaded) => failed.extend(loaded),
            Err((repo, error)) => {
                cx.update(|cx| {
                    let _ = mission.update(cx, |m, cx| m.clear_fixing(&of, cx));
                    let why = format!("Could not read the checks of {repo}: {error}");
                    activity::say(why, true, cx);
                });
                return;
            }
        }
        if failed.is_empty() {
            cx.update(|cx| {
                let _ = mission.update(cx, |m, cx| m.clear_fixing(&of, cx));
                activity::say("No failed checks were found", false, cx);
            });
            return;
        }
        let most = LOG_TAIL / failed.len();
        let mut asks = Vec::new();
        for (job, repo, push, source) in failed {
            let log = match fetch_log(&scope, source, cx).await {
                Ok(log) => log,
                Err(error) => {
                    cx.update(|cx| {
                        let _ = mission.update(cx, |m, cx| m.clear_fixing(&of, cx));
                        let why = format!("Could not read the log of {job} in {repo}: {error}");
                        activity::say(why, true, cx);
                    });
                    return;
                }
            };
            asks.push(fix_prompt(&job, &repo, tail(&log, most), push));
        }
        cx.update(|cx| {
            let _ = mission.update(cx, |m, cx| m.clear_fixing(&of, cx));
            let w = Workspace::get(cx);
            if (w.scope().id(), w.session_id()) == (&of.0, of.1.as_str()) {
                tell(asks.join("\n\n"), cx).detach();
            } else {
                activity::say(
                    "Nothing was sent: you left the mission while the log loaded",
                    false,
                    cx,
                );
            }
        });
    })
    .detach();
    true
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

/// Runs the failed checks of `repo` again, or its whole last run.
pub(in crate::sessions) fn run_again(repo: &RepoFacts, cx: &App) {
    let scope = Workspace::get(cx).scope().clone();
    let mut last = repo.last_runs(cx);
    if last.iter().any(|run| run.status == PipelineStatus::Failed) {
        last.retain(|run| run.status == PipelineStatus::Failed);
    }
    for run in last.into_iter().filter(|run| run.retryable) {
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

/// Opens the log of a check in the panel, or the page of the run that it started.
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
    let page = (check.job.downstream).then(|| check.job.web_url.clone());
    move |window, cx| match &page {
        Some(page) => cx.open_url(page),
        None => panel::open_doc(doc.clone(), window, cx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_gets_the_end_of_the_log() {
        let short = fix_prompt("lint", "web", "error: unused\n", true);
        assert!(
            short.starts_with("The check `lint` failed in web. Find out why, repair it and push.")
        );
        assert!(short.ends_with("```\nerror: unused\n```"));
        let local = fix_prompt("Repository's check", "api", "error: bad\n", false);
        assert!(local.starts_with(
            "The check `Repository's check` failed in api. Find out why and repair it."
        ));
        assert!(!fix_prompt("lint", "web", " \n", true).contains("log"));
        let long: String = (0..5000).map(|n| format!("line {n} ы\n")).collect();
        let end = tail(&long, LOG_TAIL);
        assert!(end.len() <= LOG_TAIL && end.starts_with("line "));
        assert!(end.ends_with("line 4999 ы\n"));
    }
}
