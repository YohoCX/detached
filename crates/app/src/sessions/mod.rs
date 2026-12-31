mod api;
mod archive;
pub(crate) mod attention;
mod away;
mod base_pick;
mod changed;
mod changes;
mod checks;
mod delete;
mod finish;
mod mission;
mod pipeline;
pub(crate) mod provision;
mod sheet;
mod state;
mod team;
mod tell;

pub(crate) use api::*;
pub(crate) use away::bring_back;
pub(crate) use finish::drafts::keep_of_ended;
pub(crate) use mission::{answer as answer_task, await_first, open as open_mission, sync_answer};

use gpui_kit::{App, Window};

use crate::actions::{self, Registration};
use crate::dock::{forget_session, register_doc};
use crate::pages::{self, PageSpec, Place};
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
            place: Place::Menu(50),
            badge: None,
            view: |_, w, cx| usage_view(w, cx),
            whole: false,
            floats: true,
        },
    );
    pages::focuses(cx, pages::HISTORY, pages::focus_for::<archive::Archive>);
    pages::focuses(cx, pages::USAGE, pages::focus_for::<archive::UsagePage>);
    crate::seen::on::<archive::Archive>(archive::Archive::set_seen, cx);
    crate::seen::on::<archive::UsagePage>(archive::UsagePage::set_seen, cx);
    window::overlay(cx, sheet::overlay);
    window::overlay(cx, provision::overlay);
    window::overlay(cx, finish::overlay);
    window::overlay(cx, delete::overlay);
    register_doc(cx, "past-chat", archive::PastChats);
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    kernel::workset::register_shell_blocker(cx, crate::terminal::running_in);
    crate::settings::register_close_shells(cx, crate::terminal::close_in);
    crate::repos::register_workspace_activity(cx, state::workspace_activity);
    register_dock(cx);
    finish::register(cx);
    mission::register(cx);
    changes::register(cx);
    checks::register(cx);
    team::register(cx);
    let has_session = |cx: &App| {
        let workspace = Workspace::get(cx);
        workspace.scope().is_connected()
            && workspace
                .sessions()
                .iter()
                .any(|set| set.id == workspace.session_id())
    };
    let session_actions = [
        (
            "work.finish",
            (|w, cx| {
                let id = Workspace::get(cx).session_id().to_string();
                open_finish(&id, w, cx)
            }) as fn(&mut Window, &mut App),
        ),
        ("session.addRepo", provision::add),
        ("session.archiveCurrent", provision::archive),
    ]
    .map(|(id, handler)| actions::register_when(cx, id, has_session, handler));
    let adopt = actions::register_when(
        cx,
        "session.adopt",
        |cx| {
            let w = Workspace::get(cx);
            w.id().is_some() && w.scope().is_connected()
        },
        sheet::adopt,
    );
    [
        ("session.archive", open_archive as fn(&mut Window, &mut App)),
        ("panel.usage", open_usage),
        ("work.finishAll", |w, cx| finish::open(None, w, cx)),
    ]
    .into_iter()
    .map(|(id, f)| actions::register(cx, id, f))
    .chain([adopt])
    .chain(session_actions)
    .collect()
}
