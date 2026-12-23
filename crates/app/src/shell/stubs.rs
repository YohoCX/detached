//! Pages that still show an older screen, until each gets its own.

use gpui_kit::{AnyView, App, Window};
use kit::basis::Icon;

use crate::pages::{self, Page, PageSpec, Place};
use crate::panel;

type View = fn(&Page, &mut Window, &mut App) -> AnyView;

pub(super) fn register(cx: &mut App) {
    let pages: [(&'static str, &'static str, Icon, Place, View); 5] = [
        (
            pages::ISSUES,
            "Issues",
            Icon::Issue,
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
            Icon::Pipeline,
            Place::More(40),
            |_, w, cx| panel::tool_view("pipelines", w, cx),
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
                floats: true,
            },
        );
    }
}
