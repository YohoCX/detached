//! What other verticals call on `search`.

use detached_core::types::RepoInfo;
use gpui_kit::{App, Global, Window};
use kernel::own::{own, owned};
use kernel::workspace::Workspace;
use kit::controls::State;

use super::{Mode, Search};

pub(crate) fn choose_checkout(
    title: &'static str,
    writes: bool,
    run: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    match &checkouts(writes, cx)[..] {
        [] => {
            if writes {
                kernel::activity::say("No writable repository", true, cx);
            }
            return;
        }
        [repo] => return run(repo.path.clone(), window, cx),
        _ => {}
    }
    let w = Workspace::get(cx);
    let owner = (w.id().map(str::to_owned), w.session_id().to_owned());
    let s = own::<Search>(cx);
    s.find = false;
    s.mode = Some(Mode::Checkout(title, writes));
    s.checkout = Some(Box::new(move |repo, window, cx| {
        let w = Workspace::get(cx);
        if w.id() == owner.0.as_deref()
            && w.session_id() == owner.1
            && checkouts(writes, cx).iter().any(|r| r.path == repo)
        {
            run(repo, window, cx);
        }
    }));
}

/// Where a chosen checkout may be; one that is only read is none to write in.
pub(super) fn checkouts(writes: bool, cx: &App) -> Vec<RepoInfo> {
    let w = Workspace::get(cx);
    let all = w.repos_at_hand().iter();
    all.filter(|r| !(writes && w.is_read_only(&r.path)))
        .cloned()
        .collect()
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
