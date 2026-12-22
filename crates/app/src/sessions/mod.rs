mod api;
mod archive;
pub(crate) mod attention;
pub(crate) mod finish;
mod overview;
pub(crate) mod provision;
mod sheet;

pub(crate) use api::*;

use detached_core::sessions::MAIN;
use gpui_kit::{App, IntoElement, Window};

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::pages::{self, PageSpec, Place};
use crate::window::{self, Side};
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
    dock::register_doc(cx, "session-overview", overview::OverviewDoc);
    dock::register_doc(cx, "past-chat", archive::PastChats);
    dock::register_center_page(cx, provision::page);
    dock::register_pane_more(
        cx,
        dock::PaneMore {
            menu: more_menu,
            button: |menu, w, cx| more_button(menu, w, cx).into_any_element(),
        },
    );
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    kernel::workset::register_shell_blocker(cx, crate::terminal::live_in);
    finish::watch(cx);
    register_dock(cx);
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "sessions",
            since: "0.9.0",
            welcome: true,
            order: 20,
            title: "Sessions & Main checkouts",
            steps: vec![crate::tour::Step {
                target: "sessions.row.main",
                title: "Sessions & Main checkouts",
                body: "Main checkouts holds your repos as-is. Add sessions to isolate work in their own worktrees and tabs.",
                chord: Some(crate::tour::Chord::Action("panel.sessions")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "missions",
            since: "0.9.0",
            welcome: true,
            order: 30,
            title: "New mission",
            steps: vec![crate::tour::Step {
                target: "title.newMission",
                title: "New mission",
                body: "Start a mission to pair a task with isolated worktrees and an AI agent.",
                chord: Some(crate::tour::Chord::Action("mission.new")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "screens",
            since: "0.9.0",
            welcome: true,
            order: 90,
            title: "Screens",
            steps: vec![crate::tour::Step {
                target: "rail.review",
                title: "Screens",
                body: "Open files, sessions, changes, preview, checks, processes, workers, events, and git log from the number row.",
                chord: Some(crate::tour::Chord::Keys("Mod+1..9")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "council-ci",
            since: "0.9.3",
            welcome: false,
            order: 20,
            title: "Council and CI screens",
            steps: vec![
                crate::tour::Step {
                    target: "room.council",
                    title: "Council Findings screen",
                    body: "Council Findings now has its own screen, scoped to your live session. Inspect findings here or press R to run Council.",
                    chord: Some(crate::tour::Chord::Action("room.council")),
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen("room.council", "room.council", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "room.ci",
                    title: "CI grouped by repo",
                    body: "CI has its own screen, grouped by repository. By default you see main branches and your current branch or MR only.",
                    chord: Some(crate::tour::Chord::Action("room.ci")),
                    prepare: Some(|w, cx| crate::tour::prepare_screen("room.ci", "room.ci", w, cx)),
                },
                crate::tour::Step {
                    target: "room.ci.showAll",
                    title: "Show all pipelines",
                    body: "Use Show all pipelines (or press A) when you want runs for every branch instead of only main and your current branch or MR.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_screen("room.ci", "room.ci", w, cx)),
                },
            ],
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "finish-session",
            since: "0.9.3",
            welcome: false,
            order: 70,
            title: "Finish session",
            steps: vec![
                crate::tour::Step {
                    target: "overview.finish",
                    title: "Finish a session",
                    body: "Finish a session from its menu, from Finish work here, or by asking your agent to finish it—the finish_session act asks for your approval first.",
                    chord: None,
                    prepare: Some(crate::tour::prepare_overview),
                },
                crate::tour::Step {
                    target: "sessions.archive",
                    title: "What Finish cleans up",
                    body: "Finishing removes the session's managed worktrees (flagging any uncommitted files), closes its chats, and archives the session, which stays in History.",
                    chord: Some(crate::tour::Chord::Action("session.archive")),
                    prepare: Some(crate::tour::prepare_overview),
                },
                crate::tour::Step {
                    target: "overview.history",
                    title: "Work history",
                    body: "Review saved finish summaries—goal, result, checks, and remaining work—anytime from Work history.",
                    chord: None,
                    prepare: Some(crate::tour::prepare_overview),
                },
            ],
        },
    );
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
            "session.addRepo",
            "Add Repository…",
            provision::add as fn(&mut Window, &mut App),
        ),
        (
            "session.archiveCurrent",
            "Archive Session…",
            provision::archive,
        ),
        ("session.rename", "Rename Session…", sheet::rename),
    ]
    .map(|(id, title, handler)| {
        actions::register_when(cx, id, title, Group::View, has_session, handler)
    });
    [
        (
            "mission.new",
            "New mission",
            crate::chat::new_mission as fn(&mut Window, &mut App),
        ),
        ("session.adopt", "Adopt Worktrees…", sheet::adopt),
        ("session.archive", "History", |w, cx| {
            provision::dismiss_new(cx);
            open_archive(w, cx);
        }),
        ("panel.usage", "Usage", |w, cx| {
            provision::dismiss_new(cx);
            open_usage(w, cx);
        }),
        ("panel.sessions", "Show or Hide Sessions", toggle),
        ("panel.changes", "Changes", overview::toggle_changes),
        ("room.preview", "Preview", overview::toggle_preview),
        ("room.council", "Council Findings", overview::toggle_council),
        ("room.ci", "CI", overview::toggle_ci),
        (
            "room.processes",
            "Processes & Files",
            overview::toggle_processes,
        ),
        ("chat.workers", "Workers board", overview::focus_workers),
        ("session.next", "Next Session", |w, cx| step(1, w, cx)),
        ("session.prev", "Previous Session", |w, cx| step(-1, w, cx)),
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

fn toggle(window: &mut Window, cx: &mut App) {
    window::toggle_side(Side::Sessions, window, cx);
}
