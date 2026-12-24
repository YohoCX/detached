//! What is done to a branch from the list of them.

use detached_core::error::Result;
use detached_core::types::{DeleteResult, RemoteBranch};
use gpui_kit::{App, Entity, Window};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult};
use kernel::invalidate;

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

pub(super) fn run_edit(
    state: &Entity<BranchState>,
    edit: BranchEdit,
    then: impl FnOnce(Result<BranchResult>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        if s.busy {
            return;
        }
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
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
