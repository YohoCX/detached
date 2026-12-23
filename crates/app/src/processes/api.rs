//! What other verticals call on `processes`.

use detached_core::host::Op;
use gpui_kit::App;
use kernel::calls::Scope;
use kernel::proc::Edit;

pub(crate) fn control(scope: &Scope, repo: String, name: String, op: Op, cx: &App) {
    let done = scope.edit_process(cx, repo, Edit::Control { name, op });
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}
