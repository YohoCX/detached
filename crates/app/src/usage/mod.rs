//! Usage report app, overlay screen, and per-model pricing Settings page.

mod api;
mod settings;
mod view;

pub use api::*;

use gpui_kit::{App, AppContext, Window};
use ui::overlay;

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::panel::{self, Shelf, ToolSpec};

pub fn register(cx: &mut App) -> Vec<Registration> {
    let app = ToolSpec {
        name: "usage",
        id: "tool.Usage",
        title: "Usage",
        icon: kit::basis::Icon::Chart,
        shelf: Shelf::Hidden,
        action: Some("panel.usage"),
        badge: None,
        view: |w, cx| cx.new(|cx| view::UsageView::new(false, w, cx)).into(),
        shown: None,
        repo: None,
    };
    panel::register_tool(cx, app);
    crate::settings::register_page(
        cx,
        "usage",
        "Usage",
        crate::settings::Group::Agents,
        settings::page,
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "usage-report",
            since: "0.9.4",
            welcome: false,
            order: 10,
            title: "Usage report",
            steps: vec![
                crate::tour::Step {
                    target: "usage.period",
                    title: "Usage report",
                    body: "Open Usage to see tokens, turns, active time, and costs across providers, models, repos, and sessions. Pick a period or custom date range here.",
                    chord: Some(crate::tour::Chord::Action("panel.usage")),
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen(SCREEN_ID, "panel.usage", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "usage.export",
                    title: "Export CSV or open as a tab",
                    body: "Export the active breakdown to CSV, refresh totals, or dock Usage as a tab beside your work.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen(SCREEN_ID, "panel.usage", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "usage.price.add",
                    title: "Per-model pricing",
                    body: "Built-in model prices estimate costs automatically. Override any seen model's USD per million token rates in Settings › Usage.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("usage", w, cx)),
                },
            ],
        },
    );
    vec![actions::register(
        cx,
        "panel.usage",
        "Usage",
        Group::View,
        toggle_screen,
    )]
}

fn open_as_tab(window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    dock::open("usage", window, cx);
}
