//! The sizes a person drags. Each is kept as its part of the whole, so it goes with the window.

use gpui_kit::{App, DefiniteLength, Pixels, Window, relative};
use kernel::workspace;
use kit::tokens::{part, window as usual};

const MENU: &str = "size.menu";

/// What was dragged; pixels, as 0.11.3 kept them, are over one.
pub(crate) fn share(key: &str, cx: &App) -> Option<f32> {
    workspace::kept::<f32>(key, cx).filter(|part| *part > 0. && *part < 1.)
}

/// The size to draw: `first` until it is dragged.
pub(crate) fn size(key: &str, first: impl Into<DefiniteLength>, cx: &App) -> DefiniteLength {
    share(key, cx).map_or(first.into(), relative)
}

/// Keeps what a line is dragged to.
pub(crate) fn keep(key: &'static str) -> impl Fn(Option<f32>, &mut Window, &mut App) + 'static {
    move |to, _, cx| {
        workspace::keep(key, to, cx);
        cx.refresh_windows();
    }
}

/// How wide the menu is beside a page.
pub(crate) fn menu(window: &Window, cx: &App) -> Pixels {
    let whole = kit::frame::inner_width(window);
    let wide = share(MENU, cx).map_or(usual::rail(), |part| whole * part);
    wide.min(whole - part::least()).max(part::least())
}

pub(crate) fn keep_menu() -> impl Fn(Option<f32>, &mut Window, &mut App) + 'static {
    keep(MENU)
}
