//! Puts a mission in History and takes it back.

use detached_core::sessions::{Member, Workset};
use gpui_kit::{App, Window};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{EditSession, Scope, ScopeId};
use kernel::workset::{self, Except};
use kernel::workspace::Workspace;

use super::{forget_session, provision};

/// Puts the current mission in History, or says what still works in it.
pub fn archive(window: &mut Window, cx: &mut App) {
    if let Some(set) = provision::selected(cx) {
        archive_set(set, window, cx);
    }
}

/// Puts `set` in History without changing the active mission.
pub(crate) fn archive_set(set: Workset, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    match at_work(&scope, &set, cx) {
        None => archive_now(scope, set, window, cx),
        Some(why) => provision::ask_to_stop(scope, set, why, window, cx),
    }
}

pub(crate) fn archive_now(scope: Scope, set: Workset, window: &mut Window, cx: &mut App) {
    let task = scope.edit_session(cx, EditSession::Archive(set.id.clone()));
    crate::spawn_window(window, cx, async move |cx| {
        let done = task.await;
        _ = cx.update(|_, cx| match done {
            Ok(_) => {
                forget_session(scope.id(), &set.id, cx);
                archived(&scope, &set, cx);
            }
            Err(e) => kernel::activity::say(e.to_string(), true, cx),
        });
    })
    .detach();
}

fn archived(scope: &Scope, set: &Workset, cx: &mut App) {
    let back = ToastAction::BringBack {
        scope: scope.id().clone(),
        id: set.id.clone(),
    };
    let notice = Notice {
        title: format!("{} is in History", set.name),
        action: Some(("Undo".into(), back)),
        duration_ms: Some(10_000),
        ..Default::default()
    };
    kernel::activity::notify(notice, cx);
}

/// Ends the shells at their prompts in worktrees that go away.
pub(super) fn close_shells(scope: &Scope, trees: &[Member], window: &mut Window, cx: &mut App) {
    if scope.id().is_local() {
        let paths: Vec<_> = trees.iter().map(|m| m.path.as_str()).collect();
        crate::terminal::close_in(&paths, window, cx);
    }
}

/// What goes on in the mission once its agents are stopped; a host answers for its own.
pub(super) fn at_work(scope: &Scope, set: &Workset, cx: &App) -> Option<String> {
    let why = workset::blocker(scope.id(), set, None, Except::Agents, cx);
    why.filter(|_| scope.id().is_local())
        .map(|why| format!("Still at work: {why}"))
}

/// Takes the mission back out of History as it was.
pub(crate) fn bring_back(id: &ScopeId, mission: &str, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let Some(scope) = w.scope_in(id).filter(|scope| scope.is_connected()).cloned() else {
        return kernel::activity::say("The mission's machine cannot be reached", true, cx);
    };
    let Some(set) = w.sessions_in(id).iter().find(|s| s.id == mission).cloned() else {
        return kernel::activity::say("The mission is no longer in History", true, cx);
    };
    crate::settings::close_in(window, cx);
    provision::resume(scope, set, window, cx);
}
