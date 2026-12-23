//! How the chat and the panel of a mission share the page.

use gpui_kit::{App, Pixels, Window, px};
use kit::tokens::{space, width, window as size};
use serde::{Deserialize, Serialize};

use super::{Layouts, chats, current_area, docs, layout_key};

pub(crate) const PANEL: f32 = 420.;
const PANEL_LEAST: f32 = 400.;
const CHAT_LEAST: f32 = 420.;
const STEP: f32 = 40.;

fn chat_most() -> Pixels {
    width::input() + space::MD * 2.
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Fill {
    #[default]
    Beside,
    /// The panel has the whole page.
    Page,
    /// And the menu's place too.
    Window,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct Place {
    pub width: f32,
    pub hidden: bool,
    #[serde(skip)]
    pub fill: Fill,
}

impl Default for Place {
    fn default() -> Self {
        Place {
            width: PANEL,
            hidden: false,
            fill: Fill::Beside,
        }
    }
}

/// What is on screen in `room`: whether the chat is, and the width of the panel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Columns {
    pub chat: bool,
    pub panel: Option<Pixels>,
}

fn share(place: Place, chat: bool, panel: bool, chat_focused: bool, room: Pixels) -> Columns {
    let alone = |chat: bool| Columns {
        chat,
        panel: (!chat).then_some(room),
    };
    if !chat {
        return alone(false);
    }
    if !panel || place.hidden {
        return alone(true);
    }
    if place.fill != Fill::Beside {
        return alone(false);
    }
    let panel_least = size::panel_least();
    let chat_least = px(CHAT_LEAST);
    if room < chat_least + panel_least {
        return alone(chat_focused);
    }
    let least = panel_least.max(room - chat_most());
    let most = (room - chat_least).max(least);
    Columns {
        chat: true,
        panel: Some(px(place.width).clamp(least, most)),
    }
}

pub(crate) fn place(cx: &App) -> Place {
    let layouts = cx.try_global::<Layouts>();
    let place = layouts.and_then(|l| l.places.get(&layout_key(cx)));
    place.copied().unwrap_or_default()
}

pub(crate) fn columns(room: Pixels, cx: &App) -> Columns {
    let panel = current_area(cx).is_some_and(|area| !docs(area.read(cx)).is_empty());
    let chat = chats::chat(cx).is_some();
    share(place(cx), chat, panel, chats::chat_focused(cx), room)
}

pub(crate) fn set_place(change: impl FnOnce(&mut Place), window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    let places = &mut cx.default_global::<Layouts>().places;
    change(places.entry(key).or_default());
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
}

pub(crate) fn hide_panel(window: &mut Window, cx: &mut App) {
    set_place(
        |place| {
            place.hidden = true;
            place.fill = Fill::Beside;
        },
        window,
        cx,
    );
    chats::focus(window, cx);
}

/// Puts the panel on screen with the keyboard in it.
pub(crate) fn show_panel(window: &mut Window, cx: &mut App) {
    set_place(|place| place.hidden = false, window, cx);
    if current_area(cx).is_none_or(|area| docs(area.read(cx)).is_empty()) {
        super::open_doc(kernel::doc::Doc::SessionOverview, true, window, cx);
    } else {
        super::panes::focus_half(0, window, cx);
    }
}

pub(super) fn widen(by: f32, window: &mut Window, cx: &mut App) {
    let widen = |place: &mut Place| place.width = (place.width + by * STEP).max(PANEL_LEAST);
    set_place(widen, window, cx);
}

/// Between beside the chat and over `fill`.
pub(crate) fn toggle_fill(fill: Fill, window: &mut Window, cx: &mut App) {
    let turn = |place: &mut Place| {
        place.hidden = false;
        place.fill = if place.fill == fill {
            Fill::Beside
        } else {
            fill
        };
    };
    set_place(turn, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(room: f32, place: Place, chat_focused: bool) -> Columns {
        share(place, true, true, chat_focused, px(room))
    }

    #[test]
    fn the_panel_stands_beside_the_chat_while_both_have_room() {
        let both = |w: f32| Columns {
            chat: true,
            panel: Some(px(w)),
        };
        let wide = Place {
            width: 900.,
            ..Place::default()
        };
        assert_eq!(at(1020., Place::default(), true), both(PANEL));
        assert_eq!(
            at(1200., Place::default(), true),
            both(1200. - f32::from(chat_most())),
            "panel takes the empty sides beyond the chat's largest width"
        );
        assert_eq!(
            at(1200., wide, true),
            both(780.),
            "the chat keeps its least"
        );
        assert_eq!(at(820., Place::default(), false), both(PANEL_LEAST));
    }

    #[test]
    fn one_of_two_is_on_screen_when_they_do_not_fit() {
        let place = Place::default();
        assert_eq!(at(819., place, true).panel, None);
        assert_eq!(at(819., place, false).panel, Some(px(819.)));
        assert!(!at(819., place, false).chat);
    }

    #[test]
    fn a_hidden_or_a_wide_panel_leaves_one_of_two() {
        let place = |hidden, fill| Place {
            hidden,
            fill,
            ..Place::default()
        };
        assert_eq!(at(1200., place(true, Fill::Beside), false).panel, None);
        assert!(!at(1200., place(false, Fill::Page), true).chat);
        let no_chat = share(place(true, Fill::Beside), false, true, false, px(500.));
        assert_eq!(no_chat.panel, Some(px(500.)), "nothing else to show");
    }
}
