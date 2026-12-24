//! Puts a mission in History and takes it back.

use detached_core::sessions::{MAIN, Member, Workset};
use gpui_kit::{App, Window};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{EditSession, Scope, ScopeId};
use kernel::workset;
use kernel::workspace::Workspace;

use super::provision;
use crate::pages;

/// Puts the current mission in History, or says what still works in it.
pub fn archive(window: &mut Window, cx: &mut App) {
    let Some(set) = provision::selected(cx) else {
        return;
    };
    let scope = Workspace::get(cx).scope().clone();
    match at_work(&scope, &set, None, cx) {
        None => archive_now(set, window, cx),
        Some(why) => provision::ask_to_stop(scope, set, why, cx),
    }
}

pub(crate) fn archive_now(set: Workset, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let seen = in_sight(&set.id, window, cx);
    let task = scope.edit_session(cx, EditSession::Archive(set.id.clone()));
    crate::spawn_window(window, cx, async move |cx| {
        let done = task.await;
        _ = cx.update(|window, cx| match done {
            Ok(_) => {
                leave(&scope, &set.id, seen, window, cx);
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

pub(super) fn in_sight(id: &str, window: &Window, cx: &App) -> bool {
    Workspace::get(cx).session_id() == id && pages::is_open(pages::MISSION, window, cx)
}

/// Goes from a mission that is no longer there; to Home when it was `seen`.
pub(super) fn leave(scope: &Scope, id: &str, seen: bool, window: &mut Window, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| {
        if w.scope().id() == scope.id() && w.session_id() == id {
            w.switch_session(MAIN, cx);
        }
    });
    if seen {
        // The switch opens the mission's page once this update ends.
        window.defer(cx, |window, cx| {
            if in_sight(MAIN, window, cx) {
                pages::open(pages::TODAY, window, cx);
            }
        });
    }
}

/// Ends the shells at their prompts in worktrees that go away.
pub(super) fn close_shells(scope: &Scope, trees: &[Member], window: &mut Window, cx: &mut App) {
    if scope.id().is_local() {
        let paths: Vec<_> = trees.iter().map(|m| m.path.as_str()).collect();
        crate::terminal::close_in(&paths, window, cx);
    }
}

/// What still works in `repos` of the mission, or in all of it; a host answers for its own.
pub(super) fn at_work(
    scope: &Scope,
    set: &Workset,
    repos: Option<&[String]>,
    cx: &App,
) -> Option<String> {
    let why = workset::blocker(scope.id(), set, repos, cx);
    why.filter(|_| scope.id().is_local())
        .map(|why| format!("Still at work: {why}"))
}

/// Takes the mission back out of History as it was.
pub(crate) fn bring_back(id: &ScopeId, mission: &str, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let set = w.sessions_in(id).iter().find(|s| s.id == mission).cloned();
    if let Some((scope, set)) = w.scope_in(id).cloned().zip(set) {
        provision::resume(scope, set, window, cx);
    }
}
