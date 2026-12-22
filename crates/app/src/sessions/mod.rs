mod api;
mod archive;
pub(crate) mod attention;
mod changed;
mod changes;
mod checks;
pub(crate) mod finish;
mod mission;
pub(crate) mod provision;
mod sheet;
mod team;
mod tell;

pub(crate) use api::*;

use detached_core::sessions::MAIN;
use gpui_kit::{App, Window};

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::pages::{self, PageSpec, Place};
use crate::panel;
use crate::tour::{self, Chord, Guide, Step};
use crate::window;
use kernel::workspace::Workspace;

fn register_dock(cx: &mut App) {
    pages::register(
        cx,
        PageSpec {
            id: pages::HISTORY.into(),
            title: "History".into(),
            icon: kit::basis::Icon::History,
            place: Place::Menu(40),
            badge: None,
            view: |_, w, cx| archive_view(w, cx),
            whole: false,
        },
    );
    window::overlay(cx, sheet::overlay);
    window::overlay(cx, provision::overlay);
    window::overlay(cx, finish::overlay);
    dock::register_doc(cx, "past-chat", archive::PastChats);
    dock::register_center_page(cx, provision::page);
}

fn guides() -> [Guide; 3] {
    let guide = |id, since, order, title, step| Guide {
        id,
        since,
        welcome: true,
        order,
        title,
        steps: vec![step],
    };
    let new = Step {
        target: "menu.new",
        title: "New mission",
        body: "Say what to do and where: an agent works on it in worktrees of its own.",
        chord: Some(Chord::Action("mission.new")),
        prepare: Some(tour::prepare_overview),
    };
    let panel = Step {
        target: "mission.panel.hide",
        title: "The mission's panel",
        body: "Its next step, changes, checks, tasks and files stand beside the chat; more tools are behind +.",
        chord: Some(Chord::Action("panel.rightRail")),
        prepare: Some(tour::prepare_session),
    };
    let end = Step {
        target: "mission.more",
        title: "Finish a mission",
        body: "Finish says what is left and what happens to it. The mission stays in History.",
        chord: None,
        prepare: Some(tour::prepare_session),
    };
    [
        guide("missions", "0.9.0", 30, "New mission", new),
        guide("screens", "0.11.0", 40, "The mission's panel", panel),
        guide("finish-session", "0.11.0", 70, "Finish a mission", end),
    ]
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    crate::repos::register_start_mission(cx, provision::new_chat);
    kernel::workset::register_shell_blocker(cx, crate::terminal::live_in);
    finish::watch(cx);
    register_dock(cx);
    mission::register(cx);
    changes::register(cx);
    checks::register(cx);
    team::register(cx);
    for guide in guides() {
        crate::tour::register_guide(cx, guide);
    }
    let has_session = |cx: &App| {
        let workspace = Workspace::get(cx);
        workspace
            .sessions()
            .iter()
            .any(|set| set.id == workspace.session_id())
    };
    let new_session = actions::register_when(
        cx,
        "session.new",
        "New Session…",
        Group::View,
        |cx| Workspace::get(cx).id().is_some(),
        provision::new,
    );
    let session_actions = [
        (
            "work.finish",
            "Finish the Mission…",
            (|w, cx| open_finish(&Workspace::get(cx).session_id().to_owned(), w, cx))
                as fn(&mut Window, &mut App),
        ),
        (
            "session.addRepo",
            "Add a Repository to the Mission…",
            provision::add,
        ),
        (
            "session.archiveCurrent",
            "Archive the Mission…",
            provision::archive,
        ),
    ]
    .map(|(id, title, handler)| {
        actions::register_when(cx, id, title, Group::View, has_session, handler)
    });
    [
        (
            "session.adopt",
            "Adopt Worktrees…",
            sheet::adopt as fn(&mut Window, &mut App),
        ),
        ("session.archive", "History", |w, cx| {
            provision::dismiss_new(cx);
            open_archive(w, cx);
        }),
        ("panel.usage", "Usage", |w, cx| {
            provision::dismiss_new(cx);
            open_usage(w, cx);
        }),
        ("work.finishAll", "Finish Every Mission…", |w, cx| {
            finish::open(None, w, cx)
        }),
        ("work.history", "Finished Work", finish::history),
        ("room.processes", "Processes", |w, cx| {
            panel::open_tool("processes", w, cx)
        }),
        ("session.next", "Next Mission", |w, cx| step(1, w, cx)),
        ("session.prev", "Previous Mission", |w, cx| step(-1, w, cx)),
    ]
    .into_iter()
    .map(|(id, title, f)| actions::register(cx, id, title, Group::View, f))
    .chain([new_session])
    .chain(session_actions)
    .collect()
}

fn step(by: isize, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let ids: Vec<_> = std::iter::once(MAIN)
        .chain(
            w.sessions()
                .iter()
                .filter(|s| s.visible())
                .map(|s| s.id.as_str()),
        )
        .collect();
    let ix = ids
        .iter()
        .position(|id| *id == w.session_id())
        .unwrap_or_default();
    let next = ids[(ix as isize + by).rem_euclid(ids.len() as isize) as usize].to_string();
    resume(&next, window, cx);
}
