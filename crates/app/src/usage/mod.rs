//! Usage report app, overlay screen, and per-model pricing Settings page.

mod settings;
mod view;

use gpui_kit::{App, AppContext, Window};
use ui::overlay;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec};
use crate::shell;

pub const SCREEN_ID: &str = "usage.screen";

pub fn register(cx: &mut App) -> Vec<Registration> {
    let app = AppSpec {
        name: "usage",
        id: "tool.Usage",
        title: "Usage",
        action: Some("panel.usage"),
        view: |w, cx| cx.new(|cx| view::UsageView::new(false, w, cx)).into(),
        shown: None,
        repo: None,
    };
    dock::register_app(cx, app);
    crate::settings::register_page(
        cx,
        "usage",
        "Usage",
        crate::settings::Group::App,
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

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    if shell::overlay_active(window, cx).as_deref() == Some(SCREEN_ID) {
        shell::close_overlay(window, cx);
        return;
    }
    open_screen(window, cx);
}

pub fn open_screen(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| view::UsageView::new(true, window, cx));
    let body = view.clone();
    let focus = view.clone();
    let layer = ui::Layer::new(
        SCREEN_ID,
        "Usage",
        overlay::Kind::Screen {
            width: overlay::size::SCREEN_W,
            height: overlay::size::SCREEN_H,
        },
        move |_, _| gpui_kit::IntoElement::into_any_element(body.clone()),
    )
    .fixed()
    .watch(&view)
    .focus_with(move |cx| focus.read(cx).focus_handle());
    shell::open_overlay(layer, window, cx);
}

pub(super) fn open_as_tab(window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    dock::open("usage", window, cx);
}
