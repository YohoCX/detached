//! What other verticals call on `search`.

use gpui_kit::{App, Global, Window};
use kernel::own::{own, owned};
use kernel::workspace::Workspace;
use kit::controls::State;

use super::{Mode, Search};

pub(crate) fn choose_checkout(
    title: &'static str,
    run: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    choose_checkout_in(title, false, run, window, cx);
}

pub(crate) fn choose_checkout_in(
    title: &'static str,
    writable: bool,
    run: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let w = Workspace::get(cx);
    let repos: Vec<_> = w
        .repos_at_hand()
        .iter()
        .filter(|r| !writable || !r.read_only)
        .collect();
    match repos.as_slice() {
        [] => {
            if writable {
                kernel::activity::say("No writable repository", true, cx);
            }
            return;
        }
        [repo] => return run(repo.path.clone(), window, cx),
        _ => {}
    }
    let owner = (w.id().map(str::to_owned), w.session_id().to_owned());
    let s = own::<Search>(cx);
    s.mode = Some(Mode::Checkout(title, writable));
    s.checkout = Some(Box::new(move |repo, window, cx| {
        let w = Workspace::get(cx);
        if w.id() == owner.0.as_deref()
            && w.session_id() == owner.1
            && w.repos_at_hand()
                .iter()
                .any(|r| r.path == repo && (!writable || !r.read_only))
        {
            run(repo, window, cx);
        }
    }));
}

struct MissionMark(fn(&str, &App) -> State);

impl Global for MissionMark {}

/// Says how a mission of the current workspace is marked.
pub(crate) fn register_mission_mark(cx: &mut App, mark: fn(&str, &App) -> State) {
    cx.set_global(MissionMark(mark));
}

pub(super) fn mission_mark(id: &str, cx: &App) -> State {
    let mark = cx.try_global::<MissionMark>();
    mark.map_or(State::Quiet, |mark| (mark.0)(id, cx))
}

pub(crate) fn overlay_open(cx: &App) -> bool {
    owned::<Search>(cx).is_some_and(|s| s.mode.is_some() || s.find)
}
