mod api;
mod archive;
pub(crate) mod attention;
mod changed;
mod changes;
mod checks;
mod delete;
mod finish;
mod mission;
pub(crate) mod provision;
mod sheet;
mod team;
mod tell;

pub(crate) use api::*;
pub(crate) use mission::open as open_mission;

use detached_core::sessions::MAIN;
use gpui_kit::{App, Window};

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::pages::{self, Page, PageSpec, Place};
use crate::window;
use kernel::workspace::Workspace;

fn register_dock(cx: &mut App) {
    crate::files::register_tell(cx, tell::tell);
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
            floats: false,
        },
    );
    pages::register(
        cx,
        PageSpec {
            id: pages::USAGE.into(),
            title: "Usage".into(),
            icon: kit::basis::Icon::Chart,
            place: Place::Hidden,
            badge: None,
            view: |_, w, cx| usage_view(w, cx),
            whole: false,
            floats: true,
        },
    );
    pages::focuses(cx, pages::USAGE, pages::focus_for::<archive::UsagePage>);
    window::overlay(cx, sheet::overlay);
    window::overlay(cx, provision::overlay);
    window::overlay(cx, finish::overlay);
    window::overlay(cx, delete::overlay);
    dock::register_doc(cx, "past-chat", archive::PastChats);
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    kernel::workset::register_shell_blocker(cx, crate::terminal::live_in);
    finish::watch(cx);
    register_dock(cx);
    mission::register(cx);
    changes::register(cx);
    checks::register(cx);
    team::register(cx);
    let has_session = |cx: &App| {
        let workspace = Workspace::get(cx);
        workspace
            .sessions()
            .iter()
            .any(|set| set.id == workspace.session_id())
    };
    let session_actions = [
        (
            "work.finish",
            "Finish the Mission…",
            (|w, cx| {
                let id = Workspace::get(cx).session_id().to_string();
                open_finish(&id, w, cx)
            }) as fn(&mut Window, &mut App),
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
        ("session.archive", "History", open_archive),
        ("panel.usage", "Usage", open_usage),
        ("work.finishAll", "Finish Every Mission…", |w, cx| {
            finish::open(None, w, cx)
        }),
        ("work.history", "Finished Work", finish::history),
        ("room.processes", "Processes", |w, cx| {
            pages::over(Page::new(pages::PROCESSES), w, cx)
        }),
        ("session.next", "Next Mission", |w, cx| step(1, w, cx)),
        ("session.prev", "Previous Mission", |w, cx| step(-1, w, cx)),
    ]
    .into_iter()
    .map(|(id, title, f)| actions::register(cx, id, title, Group::View, f))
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
