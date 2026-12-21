//! What other verticals and tests call on `usage`.

use gpui_kit::{App, AppContext, Window};
use ui::overlay;

use crate::shell;

pub const SCREEN_ID: &str = "usage.screen";

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    if shell::overlay_active(window, cx).as_deref() == Some(SCREEN_ID) {
        shell::close_overlay(window, cx);
        return;
    }
    open_screen(window, cx);
}

pub fn open_screen(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| super::view::UsageView::new(true, window, cx));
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
