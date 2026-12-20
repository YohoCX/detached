use std::path::Path;

use detached_core::council::marks;
use detached_core::council::record::{self, Disposition, End, Event, State};
use detached_core::council::run::{self, Over, Start};
use detached_core::council::{track, tree};
use detached_core::error::{Error, Result};
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, Task};

use super::owners;
use super::summary::{summary, title_of};
use crate::blocking;
use crate::calls::ScopeId;
use crate::workspace::Workspace;

/// Merges a kept finder branch into the local subject branch, fast-forward only, and records it.
pub fn merge(
    repo: &str,
    task: &str,
    run: &str,
    subject: &str,
    branch: &str,
    cx: &mut App,
) -> Task<Result<()>> {
    branch_done(repo, task, run, branch, Some(subject.to_string()), cx)
}

/// Deletes a kept finder branch and its worktree, and records it.
pub fn discard(repo: &str, task: &str, run: &str, branch: &str, cx: &mut App) -> Task<Result<()>> {
    branch_done(repo, task, run, branch, None, cx)
}

fn branch_done(
    repo: &str,
    task: &str,
    run: &str,
    branch: &str,
    into: Option<String>,
    cx: &mut App,
) -> Task<Result<()>> {
    let branch = branch.to_string();
    let done = append([repo, task, run], cx, move |core, path| {
        match &into {
            Some(subject) => tree::merge(core, path, subject, &branch)?,
            None => tree::discard(core, path, &branch)?,
        }
        let merged = into.is_some();
        Ok(Event::BranchDone { branch, merged })
    });
    let repo = repo.to_string();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            done.await?;
            cx.update(|cx| crate::invalidate::status(cx, &repo).detach());
            Ok(())
        },
    )
}

/// Records the owner's disposition of a run's finding; a dismissal needs a reason.
pub fn dispose(
    [repo, task, run, finding]: [&str; 4],
    disposition: Disposition,
    reason: Option<String>,
    cx: &mut App,
) -> Task<Result<()>> {
    let e = track::dispose(finding, disposition, reason);
    append([repo, task, run], cx, move |_, _| e)
}

/// Runs `op` off the main thread and appends the event it returns to the run's record and to its
/// live council's state.
fn append(
    [repo, task, run]: [&str; 3],
    cx: &mut App,
    op: impl FnOnce(&AppState, &Path) -> Result<Event> + Send + 'static,
) -> Task<Result<()>> {
    let scope = Workspace::get(cx).local_id().clone();
    append_in(&scope, [repo, task, run], cx, op)
}

pub(crate) fn append_in(
    scope: &ScopeId,
    [repo, task, run]: [&str; 3],
    cx: &mut App,
    op: impl FnOnce(&AppState, &Path) -> Result<Event> + Send + 'static,
) -> Task<Result<()>> {
    let local = owners(cx)
        .iter()
        .find(|p| {
            let p = p.read(cx);
            p.repo == repo && p.task == task && p.run == run
        })
        .cloned();
    if local.as_ref().is_some_and(|p| p.read(cx).record.is_none()) {
        return Task::ready(Err(Error::Other("Council record is unavailable".into())));
    }
    let core = crate::core(cx).clone();
    let (repo, task, run) = (repo.to_string(), task.to_string(), run.to_string());
    let scope = scope.clone();
    let standalone = local.is_none();
    let done = blocking::run(cx, {
        let (repo, run) = (repo.clone(), run.clone());
        move || {
            let path = Path::new(&repo);
            let e = op(&core, path)?;
            if standalone {
                let dir = run::dir(&core, path, &task, &run)?;
                let lock = core.locks.get(&dir);
                let _guard = lock.lock().unwrap();
                record::Record { dir }.append(record::now(), &e)?;
            }
            Ok::<_, Error>(e)
        }
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let e = done.await?;
            if let Some(p) = local {
                let (ack, result) = oneshot::channel();
                p.update(cx, |p, cx| p.record_event(e, Some(ack), cx));
                result.await.map_err(|e| Error::Other(e.to_string()))??;
            } else {
                cx.update(|cx| super::super::refresh_in(cx, &scope, &repo));
            }
            Ok(())
        },
    )
}

/// Closes a run its app left mid-way: its trusted trees go, and the record ends as interrupted.
pub fn close_interrupted(repo: &str, task: &str, run: &str, cx: &mut App) -> Task<Result<()>> {
    let scope = Workspace::get(cx).local_id().clone();
    close_in(scope, repo, task, run, cx)
}

fn close_locked(
    core: &AppState,
    path: &Path,
    dir: &Path,
    run: &str,
    mut state: State,
) -> Result<State> {
    let r = record::Record {
        dir: dir.to_path_buf(),
    };
    let root = tree::trusted_root(core, run);
    for f in std::fs::read_dir(root.join("finders"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = f.file_name().to_string_lossy().into_owned();
        let branch = format!("{}/{run}/{name}", tree::PREFIX);
        let sha = state
            .started
            .as_ref()
            .map(|s| s.subject.head_sha.clone())
            .unwrap_or_default();
        if let Ok(left) = tree::finish(core, path, &f.path(), &branch, &sha)
            && left != tree::Left::Nothing
        {
            r.append(
                record::now(),
                &Event::Kept {
                    participant: name,
                    branch,
                    dirty: left == tree::Left::Dirty,
                },
            )?;
        }
    }
    _ = tree::remove(core, path, &root.join("pinned"));
    tree::prune(core, run);
    run::unpin(core, path, run);
    let at = record::now();
    r.append(at, &Event::RunEnded(End::Interrupted))?;
    state.apply(at, &Event::RunEnded(End::Interrupted));
    Ok(state)
}

pub(crate) fn close_in(
    scope: ScopeId,
    repo: &str,
    task: &str,
    run: &str,
    cx: &mut App,
) -> Task<Result<()>> {
    if owners(cx).iter().any(|p| p.read(cx).run == run) {
        return Task::ready(Err(Error::Other("Council has a live owner".into())));
    }
    let core = crate::core(cx).clone();
    let (repo, task, run) = (repo.to_string(), task.to_string(), run.to_string());
    let done = blocking::run(cx, {
        let (repo, run) = (repo.clone(), run.clone());
        move || {
            let path = Path::new(&repo);
            let dir = run::dir(&core, path, &task, &run)?;
            let lock = core.locks.get(&dir);
            let _guard = lock.lock().unwrap();
            let state = State::replay(&record::read(&dir)?);
            if state.started.is_none() || state.ended.is_some() {
                return Err(Error::Other("Council is no longer interrupted".into()));
            }
            close_locked(&core, path, &dir, &run, state)
        }
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let state = done.await?;
            if !state.askers.is_empty() {
                let title = state
                    .started
                    .as_ref()
                    .map(|x| title_of(&x.mode, &x.subject))
                    .unwrap_or_else(|| run.clone());
                let text = summary(&run, &title, &state, None, false);
                for to in state.askers {
                    let sent =
                        cx.update(|cx| crate::inbox::deliver_council(cx, &to, &run, text.clone()));
                    sent.await;
                    cx.update(|cx| crate::inbox::open_conductor(cx, to));
                }
            }
            cx.update(|cx| {
                crate::inbox::untrack_council(cx, run);
                super::super::refresh_in(cx, &scope, &repo);
            });
            Ok(())
        },
    )
}

/// Startup recovery for an agent-started run kept in `messages.json`: closes an interrupted run,
/// delivers any missing final summary to its askers and wakes or opens each conductor.
pub(crate) fn recover_in(run: String, active: detached_core::inbox::ActiveCouncil, cx: &mut App) {
    let scope = ScopeId::local(active.workspace.clone());
    let core = crate::core(cx).clone();
    let (repo, task, id) = (active.repo.clone(), active.task.clone(), run.clone());
    let loaded = blocking::run(cx, move || {
        let path = Path::new(&repo);
        let dir = run::dir(&core, path, &task, &id).ok()?;
        let lock = core.locks.get(&dir);
        let _guard = lock.lock().unwrap();
        let state = record::read(&dir)
            .ok()
            .map(|e| State::replay(&e))
            .filter(|s| s.started.is_some());
        let Some(state) = state else {
            tree::prune(&core, &id);
            run::unpin(&core, path, &id);
            return None;
        };
        if state.ended.is_some() {
            return Some(state);
        }
        close_locked(&core, path, &dir, &id, state).ok()
    });
    crate::spawn(cx, async move |cx| {
        let (state, closed) = match loaded.await {
            Some(s) => (s, true),
            None => (
                State {
                    ended: Some(End::Interrupted),
                    ..Default::default()
                },
                false,
            ),
        };
        let title = state
            .started
            .as_ref()
            .map(|x| title_of(&x.mode, &x.subject))
            .or_else(|| (!active.title.is_empty()).then(|| active.title.clone()))
            .unwrap_or_else(|| run.clone());
        let mut askers = state.askers.clone();
        for a in active.askers {
            if !askers.contains(&a) {
                askers.push(a);
            }
        }
        let text = summary(&run, &title, &state, None, false);
        let msg_id = format!("council:{run}");
        for to in askers {
            let has = cx.update(|cx| {
                crate::inbox::Messages::get(cx)
                    .inbox(&to)
                    .iter()
                    .any(|m| m.id == msg_id)
            });
            if !has {
                let sent =
                    cx.update(|cx| crate::inbox::deliver_council(cx, &to, &run, text.clone()));
                sent.await;
                cx.update(|cx| crate::inbox::open_conductor(cx, to));
            }
        }
        cx.update(|cx| {
            crate::inbox::untrack_council(cx, run);
            if closed {
                super::super::refresh_in(cx, &scope, &active.repo);
            }
        });
    })
    .detach();
}

/// What the start dialog shows for `s`; an MR's, whose fetch can take a while, as an op.
pub fn preview(s: Start, cx: &mut App) -> Task<Result<run::Preview>> {
    let scope = Workspace::get(cx).local_id().clone();
    preview_in(scope, s, cx)
}

pub(crate) fn preview_in(scope: ScopeId, s: Start, cx: &mut App) -> Task<Result<run::Preview>> {
    let Over::Mr(n) = s.over else {
        let core = crate::core(cx).clone();
        return blocking::run(cx, move || run::preview(&core, &s, &Default::default()));
    };
    let (repo, label) = (s.repo.clone(), format!("Check !{n}"));
    let op = move |core: &AppState, id, _: &(dyn Fn(&str) + Sync)| {
        core.op(id, |c| run::preview(core, &s, c))
    };
    let a = crate::activity::Activity::global(cx);
    a.update(cx, |a, cx| a.run_op_in(scope, &repo, &label, op, cx))
}

/// Accepts the trust files the preview showed.
pub fn accept(pv: run::Preview, cx: &App) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || run::accept(&core, &pv))
}

/// Changes Council's trust marks and limits.
pub fn change(cx: &App, f: impl FnOnce(&mut marks::Council) + Send + 'static) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || marks::change(&core, f))
}
