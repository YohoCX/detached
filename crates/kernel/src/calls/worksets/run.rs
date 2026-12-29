//! Work on the worktrees of a mission, with its progress.

use super::*;

pub(in crate::calls) fn run(
    run: RunWorkset,
    tag: String,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let (repo, label) = match &run {
        RunWorkset::Create { requests, .. } => (
            requests.first().map(|r| r.repo.as_str()),
            "Provision worktree",
        ),
        RunWorkset::Add { request, .. } => (Some(request.repo.as_str()), "Provision worktree"),
        RunWorkset::Resume(id) => {
            let member = Workspace::get(cx)
                .sessions_in(scope)
                .iter()
                .find(|set| &set.id == id)
                .and_then(|set| set.members.iter().find(|m| !m.state.usable()));
            (
                Some(member.map_or("", |m| m.repo.as_str())),
                "Recreate worktrees",
            )
        }
        RunWorkset::Change {
            id,
            repos,
            action: Change::Remove { .. },
        } => {
            if let Err(e) = check_idle(scope, id, Some(repos), Except::Nothing, cx) {
                return Task::ready(Err(e));
            }
            (repos.first().map(String::as_str), "Remove worktree")
        }
        RunWorkset::Change { repos, .. } => {
            (repos.first().map(String::as_str), "Provision worktree")
        }
    };
    let Some(repo) = repo.map(str::to_owned) else {
        return Task::ready(Err(Error::Other("Select at least one repository".into())));
    };
    let expected_remove: Vec<(String, PathBuf)> = match &run {
        RunWorkset::Change {
            repos,
            action: Change::Remove { expected, .. },
            ..
        } => expected
            .iter()
            .filter(|m| repos.contains(&m.repo) && m.claims_path())
            .map(|m| (m.repo.clone(), PathBuf::from(&m.path)))
            .collect(),
        _ => vec![],
    };
    let is_resume = matches!(&run, RunWorkset::Create { .. } | RunWorkset::Resume(_));
    let ws = scope.workspace.clone();
    let done = Activity::global(cx).update(cx, |activity, cx| {
        activity.run_tagged(
            scope.clone(),
            (&repo, label),
            Some(tag),
            move |core, op, progress| {
                let outcome = core.op(op, |cancel| run_job(core, &ws, run, cancel, progress))?;
                let removed: Vec<_> = expected_remove
                    .into_iter()
                    .filter(|(repo, _)| {
                        outcome
                            .set
                            .members
                            .iter()
                            .find(|m| m.repo == *repo)
                            .is_none_or(|m| m.stage == sessions::Stage::Removed)
                    })
                    .map(|(_, path)| {
                        let real = detached_core::os::real(&path);
                        (path, real)
                    })
                    .collect();
                Ok((outcome, removed))
            },
            cx,
        )
    });
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let outcome = done.await;
            cx.update(|cx| {
                let saved = outcome.as_ref().ok().filter(|(r, _)| !r.discarded);
                workset::publish(&scope, saved.map(|(r, _)| &r.set), cx);
                if let Ok((_, removed)) = &outcome {
                    let refresh_history = !removed.is_empty() || is_resume;
                    chat::close_under(&scope, removed.clone(), cx);
                    if refresh_history {
                        session::history_changed(cx);
                    }
                }
            });
            outcome.map(|(outcome, _)| Reply::Workset(WorksetReply::Ran(outcome)))
        },
    )
}

pub(super) fn run_job(
    core: &AppState,
    ws: &str,
    run: RunWorkset,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<WorksetRun> {
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let (mut set, repos, action) = match run {
        RunWorkset::Create {
            name,
            branch,
            requests,
        } => (
            sessions::begin(core, ws, &name, &branch, &requests)?,
            requests.into_iter().map(|r| r.repo).collect(),
            Change::Provision(None),
        ),
        RunWorkset::Add { id, request } => (
            sessions::begin_add(core, ws, &id, &request)?,
            vec![request.repo],
            Change::Provision(None),
        ),
        RunWorkset::Resume(id) => {
            let set = sessions::resume(core, ws, &id, true)?;
            let repos = set
                .members
                .iter()
                .filter(|m| m.stage == sessions::Stage::Removed)
                .map(|m| m.repo.clone())
                .collect();
            (set, repos, Change::Provision(None))
        }
        RunWorkset::Change { id, repos, action } => (sessions::get(core, ws, &id)?, repos, action),
    };
    let (mut error, mut kept) = (None, vec![]);
    for repo in &repos {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if repos.len() > 1 && matches!(action, Change::Remove { .. }) {
            progress(&format!("Working on {repo}"));
        }
        let job = Job {
            ws,
            id: &set.id,
            repo,
            cancel,
            progress,
        };
        let result = match &action {
            Change::Provision(branch) => {
                sessions::provision(core, job, branch.as_deref()).map(|set| (set, vec![]))
            }
            Change::Remove {
                force,
                drop_member,
                expected,
            } => expected
                .iter()
                .find(|member| &member.repo == repo)
                .ok_or_else(|| Error::Other("Inspect the worktree before removing it".into()))
                .and_then(|member| {
                    sessions::remove_checked(core, job, *force, *drop_member, Some(member))
                }),
        };
        match result {
            Ok((next, stay)) => {
                set = next;
                kept.extend(stay);
            }
            Err(e) => {
                error = Some(e.to_string());
                break;
            }
        }
    }
    let stopped = cancel.load(Ordering::SeqCst);
    if !stopped
        && error.is_none()
        && set.archived.is_some()
        && matches!(action, Change::Provision(_))
        && set.members.iter().all(|m| {
            m.stage != sessions::Stage::Removed
                && (!repos.contains(&m.repo) || m.stage == sessions::Stage::Ready)
        })
    {
        match sessions::resume(core, ws, &set.id, false) {
            Ok(open) => set = open,
            Err(e) => error = Some(e.to_string()),
        }
    }
    let discarded = set.draft && sessions::discard_draft(core, ws, &set.id)?;
    Ok(WorksetRun {
        set,
        discarded,
        stopped,
        error,
        kept,
    })
}
