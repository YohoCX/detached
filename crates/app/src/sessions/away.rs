//! Puts a mission in History and takes it back.

use detached_core::error::Error;
use detached_core::said::Refusal;
use detached_core::sessions::{Member, Stage, Workset};
use gpui_kit::{App, Window};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{EditSession, Scope, ScopeId};
use kernel::workset::{self, Except};
use kernel::workspace::Workspace;

use super::{forget_session, provision};
use crate::window::Since;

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
    resume(scope, set, window, cx);
}

pub(crate) fn resume(scope: Scope, set: Workset, window: &mut Window, cx: &mut App) {
    let since = Since::now(window, cx);
    resume_with(scope, set, since, |_| true, window, cx);
}

pub(super) fn resume_with(
    scope: Scope,
    set: Workset,
    since: Since,
    stay: impl FnOnce(&App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let recreate = set
        .members
        .iter()
        .any(|m| m.stage != Stage::Pending && !m.state.usable());
    if recreate {
        if since.here(window, cx) && stay(cx) {
            provision::ask_recreate(scope, set.id, set.name, set.members, window, cx);
        } else {
            tell_recreate(&set.name, cx);
        }
        return;
    }
    resume_live(scope, (set.id, set.name), since, stay, window, cx);
}

pub(super) fn resume_live(
    scope: Scope,
    mission: (String, String),
    since: Since,
    stay: impl FnOnce(&App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (id, name) = mission;
    let handle = window.window_handle();
    let done = scope.edit_session(cx, EditSession::Resume(id.clone()));
    kernel::spawn(cx, async move |cx| {
        let done = done.await;
        cx.update(|cx| match done {
            Ok(Some(set)) => {
                let here = handle
                    .update(cx, |_, window, cx| since.here(window, cx))
                    .unwrap_or(false);
                finish_resume(&scope, &set, here && stay(cx), cx);
            }
            Ok(None) => {}
            Err(Error::Refused(Refusal::Recreate(_))) => {
                let shown = handle
                    .update(cx, |_, window, cx| {
                        if !since.here(window, cx) || !stay(cx) {
                            return false;
                        }
                        let members = Workspace::get(cx)
                            .sessions_in(scope.id())
                            .iter()
                            .find(|s| s.id == id)
                            .map_or_else(Vec::new, |s| s.members.clone());
                        provision::ask_recreate(scope, id, name.clone(), members, window, cx);
                        true
                    })
                    .unwrap_or(false);
                if !shown {
                    tell_recreate(&name, cx);
                }
            }
            Err(e) => kernel::activity::say(e.to_string(), true, cx),
        });
    })
    .detach();
}

pub(super) fn finish_resume(scope: &Scope, set: &Workset, enter: bool, cx: &mut App) {
    if enter && Workspace::get(cx).scope().id() == scope.id() {
        Workspace::global(cx).update(cx, |w, cx| {
            w.select_saved_session(scope.id(), &set.id, cx);
        });
    } else {
        let open = ToastAction::Place {
            scope: scope.id().clone(),
            session: Some(set.id.clone()),
        };
        let notice = Notice {
            title: format!("{} is back", set.name),
            action: Some(("Open".into(), open)),
            duration_ms: Some(10_000),
            ..Notice::default()
        };
        kernel::activity::notify(notice, cx);
    }
}

fn tell_recreate(name: &str, cx: &mut App) {
    kernel::activity::say(format!("{name} needs its worktrees made again"), false, cx);
}
