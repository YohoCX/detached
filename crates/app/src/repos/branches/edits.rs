//! What is done to a branch from the list of them.

use std::collections::BTreeSet;

use detached_core::error::Result;
use detached_core::sessions::acceptance::{Action, Outcome, Row, Selection};
use detached_core::types::{DeleteResult, RemoteBranch};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{App, AsyncApp, Entity, Window};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, Scope};
use kernel::invalidate;
use kernel::workset::acceptance;

use super::state::{Branch, BranchState};
use super::{LIST, list, sheets};
use crate::repos::CheckoutTarget;
use crate::repos::api::checkout_in;
use crate::window;

pub(super) fn checkout_branch(state: &Entity<BranchState>, b: &Branch, cx: &mut App) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    let target = match b {
        Branch::Local(b) => CheckoutTarget::Local {
            name: b.name.clone(),
        },
        Branch::Remote(b, _) => CheckoutTarget::Remote {
            remote: b.remote.clone(),
            name: b.name.clone(),
        },
    };
    checkout_in(cx, &scope, &repo, target).detach();
}

/// How the work of `row` goes into its local target branch, where it can: forward, or on top of
/// it where that has moved.
pub(crate) fn lands(row: &Row) -> Option<(Selection, Action)> {
    let action = match (row.can_merge(), row.can_rebase()) {
        (true, _) => Action::Merge,
        (_, true) => Action::Rebase,
        _ => return None,
    };
    Some((row.selection()?, action))
}

/// Re-reads the target before landing so a moved target rebases instead of failing.
async fn refresh_land(
    scope: &Scope,
    id: &str,
    work: Vec<(Selection, Action)>,
    cx: &mut AsyncApp,
) -> Vec<(Selection, Action)> {
    let preview = cx.update(|cx| scope.preview_acceptance(cx, id.to_owned()));
    let Ok(rows) = preview.await else {
        return work;
    };
    work.into_iter()
        .map(|(picked, how)| {
            let row = rows
                .iter()
                .find(|r| r.repo == picked.repo && r.checkout == picked.checkout);
            if let Some((sel, act)) = row.and_then(lands)
                && sel.commit == picked.commit
                && sel.target == picked.target
            {
                (sel, act)
            } else {
                (picked, how)
            }
        })
        .collect()
}

/// Sends that work of the mission `id` on its way and says how it went; the kernel itself tells
/// what failed.
pub(crate) fn land(scope: &Scope, id: &str, work: Vec<(Selection, Action)>, cx: &App) {
    let (scope, id) = (scope.clone(), id.to_owned());
    kernel::spawn(cx, async move |cx| {
        let work = refresh_land(&scope, &id, work, cx).await;
        let batches = [Action::Merge, Action::Rebase].map(|action| {
            let of = work.iter().filter(|(_, how)| *how == action);
            let rows: Vec<_> = of.map(|(picked, _)| picked.clone()).collect();
            (rows, action)
        });
        let mut said = BTreeSet::new();
        // One after the other: a mission runs one batch at a time.
        for (rows, action) in batches {
            if rows.is_empty() {
                continue;
            }
            let done =
                cx.update(|cx| scope.accept_session(cx, id.clone(), rows.clone(), action.clone()));
            if let Err(e) = done.await {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                break;
            }
            let run = cx.update(|cx| acceptance::run(cx, scope.id(), &id));
            let (came, mut comes) = mpsc::unbounded();
            let _watch = cx.update(|cx| {
                cx.observe(&run, move |_, _| {
                    came.unbounded_send(()).ok();
                })
            });
            // From another machine the results come after the answer.
            loop {
                let ended = run.read_with(cx, |run, _| {
                    let all = run.results.iter();
                    let ended = all.filter(|(of, how, _)| rows.contains(of) && *how == action);
                    ended.cloned().collect::<Vec<_>>()
                });
                if ended.len() >= rows.len() {
                    said.extend(ended.iter().filter_map(|(of, _, out)| landed(of, out)));
                    break;
                }
                comes.next().await;
            }
        }
        cx.update(|cx| {
            for words in said {
                kernel::activity::say(words, false, cx);
            }
        });
    })
    .detach();
}

fn landed(picked: &Selection, out: &Outcome) -> Option<String> {
    let (name, into) = (&picked.commit.branch, picked.target.as_deref()?);
    match out {
        Outcome::Merged => Some(format!("Merged {name} into {into}")),
        Outcome::Rebased { .. } => Some(format!(
            "{name} is on top of {into} now. Run its check again, then merge it"
        )),
        _ => None,
    }
}

pub(super) fn run_edit(
    state: &Entity<BranchState>,
    edit: BranchEdit,
    then: impl FnOnce(Result<BranchResult>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    if state.read(cx).busy {
        let st = state.clone();
        let next = Box::new(move |window: &mut Window, cx: &mut App| {
            run_edit(&st, edit, then, window, cx);
        });
        return state.update(cx, |s, _| s.next.push_back(next));
    }
    state.update(cx, |s, cx| {
        s.busy = true;
        cx.notify();
    });
    let (state, done) = (state.clone(), scope.edit_branch(cx, repo.clone(), edit));
    let scope_id = scope.id().clone();
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        cx.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.busy = false;
                s.refresh(cx);
                cx.notify();
            });
            if !scope_id.is_local() {
                invalidate::status_in(cx, &scope_id, &repo).detach();
            }
            then(done, window, cx);
            if let Some(next) = state.update(cx, |s, _| s.next.pop_front()) {
                next(window, cx);
            }
        })
        .ok();
    })
    .detach();
}

/// Shows the list the sheet that asked came from, in its place.
fn back(state: &Entity<BranchState>, window: &mut Window, cx: &mut App) {
    if !state.read(cx).listed {
        return;
    }
    if window::afloat(window, cx).is_some_and(|name| name != LIST && name.starts_with("branches."))
    {
        list::open(state.clone(), window, cx);
    }
}

pub(super) fn delete_local(
    state: Entity<BranchState>,
    name: String,
    force: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let st = state.clone();
    run_edit(
        &state,
        BranchEdit::Delete {
            name: name.clone(),
            force,
        },
        move |r, window, cx| match r {
            Ok(BranchResult::Deleted(DeleteResult::NotMerged { commits })) => {
                sheets::not_merged(st, name, commits, window, cx);
            }
            Ok(BranchResult::Deleted(DeleteResult::Deleted)) => {
                kernel::activity::say(format!("Deleted branch {name}"), false, cx);
                back(&st, window, cx);
            }
            Ok(_) => back(&st, window, cx),
            Err(e) => notify_error(format!("{name} was not deleted"), e.to_string(), cx),
        },
        window,
        cx,
    );
}

fn notify_error(title: impl Into<String>, details: String, cx: &mut App) {
    let n = Notice {
        level: Level::Error,
        title: title.into(),
        body: Some(detached_core::git::error_summary(&details)),
        ..Notice::default()
    };
    Activity::global(cx).update(cx, |a, cx| a.notify_with_details(n, Some(details), cx));
}

pub(super) fn set_upstream(
    state: &Entity<BranchState>,
    branch: String,
    upstream: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let st = state.clone();
    run_edit(
        state,
        BranchEdit::SetUpstream { branch, upstream },
        move |done, window, cx| match done {
            Ok(_) => back(&st, window, cx),
            Err(e) => notify_error("The tracking branch did not change", e.to_string(), cx),
        },
        window,
        cx,
    );
}

pub(super) fn delete_remote(
    state: &Entity<BranchState>,
    b: &RemoteBranch,
    full: &str,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    let (remote, name, full) = (b.remote.clone(), b.name.clone(), full.to_string());
    let activity = Activity::global(cx);
    let done = scope.edit_branch(cx, repo, BranchEdit::DeleteRemote { remote, name });
    let state = state.downgrade();
    kernel::spawn(cx, async move |cx| {
        let done = done.await;
        state.update(cx, |s, cx| s.refresh(cx)).ok();
        activity.update(cx, |a, cx| match done {
            Ok(_) => a.say(format!("Deleted {full} on the remote"), false, cx),
            Err(e) => {
                let details = e.to_string();
                let n = Notice {
                    level: Level::Error,
                    title: format!("Delete of {full} failed"),
                    body: Some(detached_core::git::error_summary(&details)),
                    ..Notice::default()
                };
                a.notify_with_details(n, Some(details), cx);
            }
        })
    })
    .detach();
}
