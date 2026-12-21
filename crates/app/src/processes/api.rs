//! What other verticals call on `processes`.

use detached_core::host::Op;
use gpui_kit::{App, Window};
use kernel::calls::Scope;
use kernel::doc::Doc;
use kernel::proc::Edit;
use kernel::workspace::Workspace;

use super::RevealRun;
use crate::dock;

pub(crate) fn show_run(repo: String, name: String, w: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    cx.default_global::<RevealRun>().0 = Some((scope, repo.clone(), name));
    dock::open_doc(Doc::Process { repo }, true, w, cx);
}

pub(crate) fn control(scope: &Scope, repo: String, name: String, op: Op, cx: &App) {
    let done = scope.edit_process(cx, repo, Edit::Control { name, op });
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}
