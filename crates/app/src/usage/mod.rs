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
    .watch(&view)
    .focus_with(move |cx| focus.read(cx).focus_handle());
    shell::open_overlay(layer, window, cx);
}

pub(super) fn open_as_tab(window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    dock::open("usage", window, cx);
}
