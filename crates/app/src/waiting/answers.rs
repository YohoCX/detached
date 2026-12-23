//! Answers to what waits, from any place that shows it.

use gpui_kit::App;
use kernel::calls::{FixAction, Scope};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;

use crate::chat;

fn report_result(
    result: detached_core::error::Result<()>,
    success: Option<&str>,
    cx: &mut App,
) -> bool {
    match result {
        Ok(()) => {
            if let Some(message) = success {
                kernel::activity::say(message, false, cx);
            }
            true
        }
        Err(e) => {
            kernel::activity::say(e.to_string(), true, cx);
            false
        }
    }
}

pub(crate) fn act_on_fix(entry: &Entry, merge: bool, cx: &mut App) {
    let Kind::Fix {
        task,
        round,
        finding,
        review,
        ..
    } = &entry.kind
    else {
        return;
    };
    let waiting = Waiting::get(cx);
    if !waiting.entries().any(|pending| pending == entry) || (merge && !review.mergeable) {
        return;
    }
    let scope = if let Some(scope) = &entry.scope {
        chat::route(scope, cx)
    } else {
        let places = waiting.places(&entry.repo);
        let local = Workspace::get(cx).local_id();
        places
            .iter()
            .find(|(ws, _)| ws == &local.workspace)
            .or_else(|| places.first())
            .map(|(ws, _)| Scope::local(ws.clone()))
    };
    let Some(scope) = scope.filter(Scope::is_connected) else {
        return;
    };
    let branch = review.branch.clone();
    let action = if merge {
        FixAction::Merge {
            branch,
            head: review.head.clone(),
            force: false,
        }
    } else {
        FixAction::Discard { branch }
    };
    let job = scope.fix_action(cx, [&*entry.repo, task, round, finding].into(), action);
    kernel::spawn(cx, async move |cx| {
        let result = job.await;
        cx.update(|cx| report_result(result, merge.then_some("Council fix merged"), cx));
    })
    .detach();
}
