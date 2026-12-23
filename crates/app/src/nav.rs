use gpui_kit::{App, Window};
use kernel::{doc::Location, nav, workspace::Workspace};

use crate::actions::{self, Group::Navigate, Registration};
use crate::pages;

pub fn register(cx: &mut App) -> Vec<Registration> {
    let back = |w: &mut Window, cx: &mut App| travel(false, w, cx);
    let forward = |w: &mut Window, cx: &mut App| travel(true, w, cx);
    vec![
        actions::register(cx, "nav.back", "Back", Navigate, back),
        actions::register(cx, "nav.forward", "Forward", Navigate, forward),
    ]
}

fn visible(loc: &Location, cx: &App) -> bool {
    let work = Workspace::get(cx);
    loc.doc.is_some() || work.session_repos().iter().any(|r| r.path == loc.repo)
}

/// Inside a floating page first, then among the places of the mission, then among the pages.
fn travel(forward: bool, w: &mut Window, cx: &mut App) {
    if !forward && pages::pop_over(w, cx) {
        return;
    }
    if pages::is_open(pages::MISSION, w, cx) {
        while let Some(loc) = nav::step(cx, forward) {
            if visible(&loc, cx) {
                return crate::dock::open_history(loc.into(), w, cx);
            }
        }
    }
    if !pages::step(forward, w, cx) {
        let direction = if forward { "forward" } else { "back" };
        kernel::activity::say(format!("Nothing to go {direction} to"), false, cx);
    }
}
