//! Shared text tooltips exposed to headless UI tests.

use gpui_kit::base::TestTextExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{AnyView, App, IntoElement, SharedString, Window};

pub(crate) fn text_box(tip: impl Into<SharedString>) -> Tooltip {
    let tip = tip.into();
    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
}

/// Builds a text tooltip whose label is exposed to headless UI tests.
pub fn text(tip: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    text_box(tip).build(window, cx)
}

/// Returns a `.tooltip(...)` closure for a static text label.
pub fn for_text(tip: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let tip = tip.into();
    move |window, cx| text(tip.clone(), window, cx)
}

/// Builds a custom-element tooltip.
pub fn element<E: IntoElement + 'static>(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> AnyView {
    Tooltip::element(build).build(window, cx)
}
