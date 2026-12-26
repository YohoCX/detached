//! What a Council says to those that asked for it, and which run for them.

use detached_core::inbox::ActiveCouncil;
use gpui::{App, Task};

use super::{DETACHED, problem, report_as, save_in_background, write};

/// A Council's result or pause notice into the inbox of a session that asked for it.
pub(crate) fn council(cx: &App, to: &str, run: &str, text: String) {
    council_msg(cx, to, format!("council:{run}"), text);
}

pub(crate) fn council_msg(cx: &App, to: &str, id: String, text: String) {
    let done = report_as(cx, DETACHED, to, id, text);
    save_in_background(cx, done);
}

pub(crate) fn deliver_council(cx: &App, to: &str, run: &str, text: String) -> Task<()> {
    let done = report_as(cx, DETACHED, to, format!("council:{run}"), text);
    crate::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| problem(cx, &e.to_string()));
        }
    })
}

pub(crate) fn track_council(cx: &App, run: String, active: ActiveCouncil) {
    let done = write(
        cx,
        move |s| {
            if s.councils.get(&run) == Some(&active) {
                return Ok(false);
            }
            s.councils.insert(run, active);
            Ok(true)
        },
        None,
    );
    save_in_background(cx, done);
}

pub(crate) fn untrack_council(cx: &App, run: String) {
    let done = write(cx, move |s| Ok(s.councils.remove(&run).is_some()), None);
    save_in_background(cx, done);
}
