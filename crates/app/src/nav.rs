use gpui_kit::{App, Window};
use kernel::{doc::Location, nav, workspace::Workspace};

use crate::actions::{self, Group::Navigate, Registration};

pub fn register(cx: &mut App) -> Vec<Registration> {
    vec![
        actions::register_when(
            cx,
            "nav.back",
            "Back",
            Navigate,
            |cx| can_travel(false, cx),
            |w, cx| travel(false, w, cx),
        ),
        actions::register_when(
            cx,
            "nav.forward",
            "Forward",
            Navigate,
            |cx| can_travel(true, cx),
            |w, cx| travel(true, w, cx),
        ),
    ]
}

pub fn can_travel(forward: bool, cx: &App) -> bool {
    nav::has_step(cx, forward, |loc| visible(loc, cx))
}

fn visible(loc: &Location, cx: &App) -> bool {
    let work = Workspace::get(cx);
    loc.doc.is_some() || work.session_repos().iter().any(|r| r.path == loc.repo)
}

fn travel(forward: bool, w: &mut Window, cx: &mut App) {
    while let Some(loc) = nav::step(cx, forward) {
        if visible(&loc, cx) {
            return crate::dock::open_history(loc.into(), w, cx);
        }
    }
    let direction = if forward { "forward" } else { "back" };
    kernel::activity::Activity::global(cx).update(cx, |a, cx| {
        a.say(
            format!("No available position to go {direction} to in this session"),
            false,
            cx,
        );
    });
}
