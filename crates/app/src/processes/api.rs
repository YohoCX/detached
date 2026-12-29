//! What other verticals call on `processes`.

use detached_core::host::Op;
use gpui_kit::App;
use kernel::calls::Scope;
use kernel::proc::{Edit, State};
use kit::Tone;

/// How a process stands: the color of its mark and its word.
pub(crate) fn stands(state: &State, ready: bool) -> (Tone, String) {
    match state {
        State::Stopped => (Tone::Dim, "Stopped".into()),
        State::Starting => (Tone::Runs, "Starting".into()),
        State::Running if ready => (Tone::Good, "Running · ready".into()),
        State::Running => (Tone::Runs, "Running".into()),
        State::Exited(Some(0)) => (Tone::Dim, "Finished".into()),
        State::Exited(Some(code)) => (Tone::Bad, format!("Failed with code {code}")),
        State::Exited(None) => (Tone::Bad, "Crashed".into()),
        State::Failed(_) => (Tone::Bad, "Failed".into()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stands_distinguishes_stopped_from_unasked_signal_crash() {
        assert_eq!(
            stands(&State::Stopped, false),
            (Tone::Dim, "Stopped".into())
        );
        assert_eq!(
            stands(&State::Exited(None), false),
            (Tone::Bad, "Crashed".into())
        );
    }
}
