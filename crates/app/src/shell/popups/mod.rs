//! In-window popups hosted on `ui::overlay`: Ask sheet, Quick Look, Event popover.

pub(crate) mod ask_sheet;
pub(crate) mod event_popover;
pub(crate) mod quick_look;
pub(crate) mod waiting_hud;

use gpui_kit::{
    AnyElement, App, Div, FontWeight, IntoElement, ParentElement, Pixels, Point, SharedString,
    Styled, Window, div,
};

use super::data::RailEvent;
pub(crate) use quick_look::{NoteOpen, OnSelect, QuickLookItem};
use ui::theme::mono;
use ui::{self, radius, space, text, theme};

pub(crate) fn open_ask_sheet_for_session(session_id: &str, window: &mut Window, cx: &mut App) {
    ask_sheet::open_for_session(session_id, window, cx);
}

pub(crate) fn open_quick_look(
    items: Vec<QuickLookItem>,
    index: usize,
    on_select: Option<OnSelect>,
    window: &mut Window,
    cx: &mut App,
) {
    quick_look::open(items, index, on_select, window, cx);
}

pub(crate) fn open_event_popover(
    event: RailEvent,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    event_popover::open(event, at, window, cx);
}

pub(super) fn section_label(label: impl Into<SharedString>, cx: &App) -> Div {
    let text = label.into().to_uppercase();
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(text)
}

pub(super) fn kbd_on_primary(chord: impl Into<SharedString>, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px(space::XS)
        .rounded(radius::KBD)
        .border_1()
        .border_color(t.primary_fg.opacity(0.28))
        .bg(t.primary_fg.opacity(0.16))
        .font_family(mono(cx))
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.primary_fg)
        .child(chord.into())
        .into_any_element()
}
