//! Quick Look over the window, and the alerts of what waits.

pub(crate) mod alerts;
mod ask_window;
pub(crate) mod quick_look;

use gpui_kit::{App, Window};

pub(crate) use quick_look::{OnSelect, QuickLookItem};

pub(crate) fn open_quick_look(
    items: Vec<QuickLookItem>,
    index: usize,
    on_select: Option<OnSelect>,
    window: &mut Window,
    cx: &mut App,
) {
    quick_look::open(items, index, on_select, window, cx);
}
