//! What is done to a branch from the list of them.

use detached_core::types::{DeleteResult, RemoteBranch};
use gpui_kit::{App, Entity, Window};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult};
use kernel::invalidate;
use ui::overlay;

use super::state::{Branch, BranchState};
use super::{SCREEN_ID, open_not_merged};
use crate::repos::CheckoutTarget;
use crate::repos::api::checkout_in;

pub(super) fn checkout_branch(
    state: &Entity<BranchState>,
    b: &Branch,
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
    overlay::close(window, cx);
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
    state: Entity<BranchState>,
    edit: BranchEdit,
    then: impl FnOnce(BranchResult, &mut Window, &mut App) + 'static,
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
    let done = scope.edit_branch(cx, repo.clone(), edit);
    let scope_id = scope.id().clone();
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        cx.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.busy = false;
                cx.notify();
            });
            if !scope_id.is_local() {
                invalidate::status_in(cx, &scope_id, &repo).detach();
            }
            match done {
                Ok(v) => then(v, window, cx),
                Err(e) => notify_error("Branch operation failed", e.to_string(), cx),
            }
        })
        .ok();
    })
    .detach();
}

pub(super) fn return_to_picker(state: &Entity<BranchState>, window: &mut Window, cx: &mut App) {
    state.update(cx, BranchState::load);
    while let Some(active) = overlay::of(window, cx).and_then(|o| o.read(cx).active()) {
        if active == SCREEN_ID {
            break;
        }
        let can_back = overlay::of(window, cx).is_some_and(|o| o.read(cx).can_back());
        if !can_back {
            overlay::close(window, cx);
            break;
        }
        overlay::back(window, cx);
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
        state,
        BranchEdit::Delete {
            name: name.clone(),
            force,
        },
        move |r, window, cx| match r {
            BranchResult::Deleted(DeleteResult::NotMerged { commits }) => {
                open_not_merged(st, name, commits, window, cx);
            }
            BranchResult::Deleted(DeleteResult::Deleted) => {
                kernel::activity::say(format!("Deleted branch {name}"), false, cx);
                return_to_picker(&st, window, cx);
            }
            _ => return_to_picker(&st, window, cx),
        },
        window,
        cx,
    );
}

pub(super) fn notify_error(title: impl Into<String>, details: String, cx: &mut App) {
    let n = Notice {
        level: Level::Error,
        title: title.into(),
        body: Some(detached_core::git::error_summary(&details)),
        ..Notice::default()
    };
    Activity::global(cx).update(cx, |a, cx| a.notify_with_details(n, Some(details), cx));
}

pub(super) fn set_upstream(
    state: Entity<BranchState>,
    branch: String,
    upstream: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let st = state.clone();
    run_edit(
        state,
        BranchEdit::SetUpstream { branch, upstream },
        move |_, window, cx| return_to_picker(&st, window, cx),
        window,
        cx,
    );
}

pub(super) fn delete_remote(
    state: &Entity<BranchState>,
    b: &RemoteBranch,
    full: &str,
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
    overlay::close(window, cx);
    let (remote, name, full) = (b.remote.clone(), b.name.clone(), full.to_string());
    let activity = Activity::global(cx);
    let done = scope.edit_branch(cx, repo, BranchEdit::DeleteRemote { remote, name });
    kernel::spawn(cx, async move |cx| {
        let done = done.await;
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
