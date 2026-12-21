mod archive;
pub(crate) mod attention;
pub(crate) mod finish;
mod overview;
pub(crate) mod provision;
mod sheet;

pub(crate) use overview::{open_review, open_workers_for_chat};

use detached_core::sessions::{MAIN, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{App, IntoElement, Styled, Window};

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::window::{self, Side};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use ui::{self, Icon};

fn register_dock(cx: &mut App) {
    window::overlay(cx, sheet::overlay);
    window::overlay(cx, provision::overlay);
    dock::register_doc(cx, "session-overview", overview::OverviewDoc);
    dock::register_doc(cx, "session-archive", archive::ArchiveDocs);
    dock::register_doc(cx, "past-chat", archive::ArchiveDocs);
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
                    body: "Finishing removes the session's managed worktrees (flagging any uncommitted files), closes its chats, and archives the session here in Archive.",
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
        ("session.archive", "Session Archive", |w, cx| {
            provision::dismiss_new(cx);
            archive::toggle_screen(w, cx);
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

pub(crate) fn open_archive(window: &mut Window, cx: &mut App) {
    dock::show(Doc::SessionArchive, window, cx);
}

pub(crate) fn expanded(cx: &App) -> Vec<String> {
    let key = Workspace::get(cx).scope().id().ui_key("sidebar.open", &[]);
    kernel::ui_state::get::<Vec<String>>(&key, cx).unwrap_or_else(|| {
        kernel::ui_state::get::<String>(&key, cx)
            .filter(|id| !id.is_empty())
            .into_iter()
            .collect()
    })
}

pub(crate) fn set_expanded(id: &str, open: bool, cx: &mut App) {
    let key = Workspace::get(cx).scope().id().ui_key("sidebar.open", &[]);
    let mut list = expanded(cx);
    if open {
        if !list.iter().any(|s| s == id) {
            list.push(id.to_owned());
        }
    } else {
        list.retain(|s| s != id);
    }
    kernel::ui_state::set(&key, list, cx);
}

pub(crate) fn select(id: &str, window: &mut Window, cx: &mut App) {
    provision::dismiss_new(cx);
    set_expanded(id, true, cx);
    window::enter_session(window, cx);
    let w = Workspace::get(cx);
    if w.session_id() == id && w.shown() == Some(&Doc::SessionArchive) {
        dock::show(Doc::SessionOverview, window, cx);
    } else {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(id, cx));
    }
}

pub(crate) fn select_from_rail(id: &str, window: &mut Window, cx: &mut App) {
    if Workspace::get(cx).session_id() == id
        && window::current_view(window, cx) == Some(window::ShellView::Session)
    {
        open_room(id, window, cx);
    } else {
        resume(id, window, cx);
    }
}

pub(crate) fn resume(id: &str, window: &mut Window, cx: &mut App) {
    select(id, window, cx);
    let w = Workspace::get(cx);
    if w.session_id() == id && w.session_tab_only() {
        let scope = w.scope().id().clone();
        let id = id.to_owned();
        window.defer(cx, move |window, cx| {
            let w = Workspace::get(cx);
            if *w.scope().id() == scope && w.session_id() == id && w.session_tab_only() {
                let area = dock::area(window, cx);
                if dock::docs(area.read(cx)).is_empty() {
                    open_room(&id, window, cx);
                }
            }
        });
    }
}

pub(crate) fn open_room(id: &str, window: &mut Window, cx: &mut App) {
    select(id, window, cx);
    let w = Workspace::get(cx);
    if w.session_id() != id {
        return;
    }
    if !w.session_tab_only() {
        let scope = w.scope().id().clone();
        Workspace::global(cx).update(cx, |w, cx| {
            w.show_in_scope(scope, id.into(), Doc::SessionOverview, true, cx)
        });
    } else if let Some(chat) = crate::chat::chats_of(w.scope().id(), id, cx)
        .into_iter()
        .find(|c| c.conductor)
    {
        chat.open(cx);
    } else {
        crate::chat::new_session_chat(cx);
    }
}

pub(crate) fn shared_branch(set: &Workset) -> Option<&str> {
    let branch = set.members.first()?.branch.as_deref()?;
    set.members
        .iter()
        .all(|m| m.branch.as_deref() == Some(branch))
        .then_some(branch)
}

pub(crate) fn more_menu(cx: &App) -> ui::DrawnMenu {
    let w = Workspace::get(cx);
    let main = w.session_id() == MAIN;
    let mut menu = ui::DrawnMenu::default();
    if !w.session_tab_only() {
        let room = if main { "Checkouts" } else { "Session room" };
        menu = menu.item(room, |w, cx| {
            dock::open_doc(Doc::SessionOverview, true, w, cx)
        });
    }
    if main {
        menu = crate::repos::add_folder_items(menu);
    } else {
        menu = menu.item("Rename session…", |w, cx| {
            actions::dispatch(w, cx, "session.rename")
        });
        if actions::find("session.addRepo").is_some() {
            menu = menu.item("Add repository…", |w, cx| {
                actions::dispatch(w, cx, "session.addRepo")
            });
        }
        if actions::find("session.archiveCurrent").is_some() {
            menu = menu.item("Archive session…", |w, cx| {
                actions::dispatch(w, cx, "session.archiveCurrent")
            });
        }
    }
    if !main {
        let id = w.session_id().to_string();
        let title = w
            .sessions()
            .iter()
            .find(|set| set.id == id)
            .map_or_else(|| id.clone(), |set| set.name.clone());
        menu = menu.item(format!("Finish {title}…"), move |window, cx| {
            finish::open(Some(id.clone()), window, cx);
        });
    }
    menu.item("Session archive", open_archive)
}

pub(crate) fn more_button(
    menu: ui::DrawnMenu,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    menu.button(
        "session.actions",
        ui::titled(
            ui::icon_button("session.more", Icon::More, cx)
                .h(ui::theme::segment::height())
                .min_w(ui::theme::segment::height())
                .px(ui::space::XS),
            "Session actions",
        )
        .test_support(),
        window,
        cx,
    )
}
