//! Pages that still show an older screen, until each gets its own.

use gpui_kit::{AnyView, App, AppContext, Window};
use kit::basis::Icon;

use crate::pages::{self, Page, PageSpec, Place};
use crate::{panel, sessions, settings};

type View = fn(&Page, &mut Window, &mut App) -> AnyView;

pub(super) fn register(cx: &mut App) {
    let pages: [(&'static str, &'static str, Icon, Place, View); 11] = [
        (
            pages::TODAY,
            "Today",
            Icon::Today,
            Place::Menu(10),
            // The window draws it.
            |_, _, cx| cx.new(|_| gpui_kit::Empty).into(),
        ),
        (
            pages::REPOSITORIES,
            "Repositories",
            Icon::Repo,
            Place::Menu(20),
            |_, w, cx| panel::tool_view("repos", w, cx),
        ),
        (
            pages::MACHINES,
            "Machines",
            Icon::Machine,
            Place::Menu(30),
            |_, w, cx| settings::page_view("remote", w, cx),
        ),
        (
            pages::HISTORY,
            "History",
            Icon::History,
            Place::Menu(40),
            |_, w, cx| sessions::archive_view(w, cx),
        ),
        (
            pages::ISSUES,
            "Issues",
            Icon::Overview,
            Place::More(20),
            |_, w, cx| panel::tool_view("jira", w, cx),
        ),
        (
            pages::MERGE_REQUESTS,
            "Merge requests",
            Icon::Mr,
            Place::More(30),
            |_, w, cx| panel::tool_view("mrs", w, cx),
        ),
        (
            pages::PIPELINES,
            "Pipelines",
            Icon::Conductor,
            Place::More(40),
            |_, w, cx| panel::tool_view("pipelines", w, cx),
        ),
        (
            pages::EVENTS,
            "Events",
            Icon::Bell,
            Place::More(50),
            |_, _, cx| cx.new(|_| gpui_kit::Empty).into(),
        ),
        (
            pages::DOCS,
            "Docs",
            Icon::Book,
            Place::More(60),
            |_, w, cx| panel::tool_view("docs", w, cx),
        ),
        (
            pages::PROCESSES,
            "Processes",
            Icon::Terminal,
            Place::More(70),
            |_, w, cx| panel::tool_view("processes", w, cx),
        ),
        (
            pages::REPOSITORY,
            "Repository",
            Icon::Repo,
            Place::Hidden,
            |_, w, cx| panel::tool_view("project", w, cx),
        ),
    ];
    for (id, title, icon, place, view) in pages {
        pages::register(
            cx,
            PageSpec {
                id: id.into(),
                title: title.into(),
                icon,
                place,
                badge: None,
                view,
                whole: false,
            },
        );
    }
}
