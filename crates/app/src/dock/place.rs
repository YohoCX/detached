//! How the chat and the panel of a mission share the page.

use gpui_kit::{App, Pixels, Window, px};
use kernel::doc::Doc;
use kernel::ui_state;
use kit::tokens::{files as file_size, space, width, window as size};
use serde::{Deserialize, Serialize};

use super::{DocTab, Layouts, chats, current_area, docs, file_tabs, layout_key, panes, tools};

pub(crate) const PANEL: f32 = 420.;
const CHAT_LEAST: f32 = 420.;
const STEP: f32 = 40.;
const LIST_WIDTH: &str = "size.panel.list";
const FILE_WIDTH: &str = "size.panel.file";

fn chat_most() -> Pixels {
    width::input() + space::MD * 2.
}

fn wide_least() -> Pixels {
    file_size::tree(0.) + file_size::code_least()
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
    /// The person has not opened or closed it: it comes by itself with the first thing to show.
    #[serde(default)]
    pub awaited: bool,
    #[serde(skip)]
    pub fill: Fill,
}

impl Place {
    /// A new mission is its chat alone.
    pub(super) fn of_new_mission() -> Self {
        Place {
            hidden: true,
            awaited: true,
            ..Place::default()
        }
    }
}

impl Default for Place {
    fn default() -> Self {
        Place {
            width: PANEL,
            hidden: false,
            awaited: false,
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

fn share(
    place: Place,
    chat: bool,
    panel: bool,
    chat_focused: bool,
    wide: bool,
    widths: (f32, Option<f32>),
    room: Pixels,
) -> Columns {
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
    let panel_least = if wide {
        wide_least()
    } else {
        size::panel_least()
    };
    let chat_least = px(CHAT_LEAST);
    if room < chat_least + panel_least {
        return alone(chat_focused);
    }
    let want = if wide {
        widths.1.map(px).unwrap_or(room * (2. / 3.))
    } else {
        px(widths.0)
    };
    let least = panel_least.max(room - chat_most());
    let most = (room - chat_least).max(least);
    Columns {
        chat: true,
        panel: Some(want.clamp(least, most)),
    }
}

/// Whether the panel is showing an open file or diff, which widens it.
pub(crate) fn wide_mode(cx: &App) -> bool {
    let Some(area) = current_area(cx) else {
        return false;
    };
    let area = area.read(cx);
    let zoomed = area.zoomed_group();
    panes::groups(area)
        .into_iter()
        .filter(|(node, ..)| zoomed.is_none_or(|z| z == *node))
        .filter_map(|(_, tabs, selected)| {
            tabs.get(selected)
                .and_then(|id| area.panel(*id))
                .and_then(|p| p.view().downcast::<DocTab>().ok())
        })
        .any(|tab| {
            let tab = tab.read(cx);
            if file_tabs::is_tool(&tab.doc) {
                file_tabs::file(cx).is_some()
            } else {
                tab.view.as_ref().is_some_and(|v| tools::is_wide(v, cx))
            }
        })
}

pub(crate) fn place(cx: &App) -> Place {
    let layouts = cx.try_global::<Layouts>();
    let place = layouts.and_then(|l| l.places.get(&layout_key(cx)));
    place.copied().unwrap_or_default()
}

fn remembered_widths(place: Place, cx: &App) -> (f32, Option<f32>) {
    let list = ui_state::get::<f32>(LIST_WIDTH, cx).unwrap_or(place.width);
    let file = ui_state::get::<f32>(FILE_WIDTH, cx);
    (list, file)
}

pub(crate) fn columns(room: Pixels, cx: &App) -> Columns {
    if let Some(layouts) = cx.try_global::<Layouts>() {
        layouts.room.set(room);
    }
    let panel = current_area(cx).is_some_and(|area| !docs(area.read(cx)).is_empty());
    let chat = chats::chat(cx).is_some();
    let place = place(cx);
    let wide = panel && wide_mode(cx);
    let widths = remembered_widths(place, cx);
    let chat_focused = chats::chat_focused(cx);
    share(place, chat, panel, chat_focused, wide, widths, room)
}

/// What is on screen since the page was last drawn.
fn shown(cx: &App) -> Columns {
    let room = cx.try_global::<Layouts>().map(|l| l.room.get());
    columns(room.unwrap_or_default(), cx)
}

/// The mission's chat, unless the panel stands over it.
pub(crate) fn chat_in_sight(cx: &App) -> Option<Doc> {
    let tab = chats::chat(cx).filter(|_| shown(cx).chat)?;
    Some(tab.read(cx).doc.clone())
}

/// Changes the place as the person wants it, which no longer changes by itself.
pub(crate) fn set_place(change: impl FnOnce(&mut Place), window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    let places = &mut cx.default_global::<Layouts>().places;
    let place = places.entry(key).or_default();
    change(place);
    place.awaited = false;
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
}

/// Puts an awaited panel beside the chat, which keeps the keyboard; it waits on where only one of
/// them has room.
pub(crate) fn bring_panel(cx: &mut App) {
    let key = layout_key(cx);
    let layouts = cx.default_global::<Layouts>();
    let fits = layouts.room.get() >= px(CHAT_LEAST) + size::panel_least();
    let Some(place) = layouts.places.get_mut(&key).filter(|p| fits && p.awaited) else {
        return;
    };
    (place.hidden, place.awaited) = (false, false);
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    cx.refresh_windows();
}

/// Shows the panel for what is opened in it.
pub(super) fn uncover(window: &mut Window, cx: &mut App) {
    if place(cx).hidden {
        set_place(|place| place.hidden = false, window, cx);
    }
}

pub(crate) fn set_panel_width(to: Pixels, window: &mut Window, cx: &mut App) {
    let to = to.as_f32();
    if wide_mode(cx) {
        ui_state::set(FILE_WIDTH, to, cx);
        window.refresh();
    } else {
        ui_state::set(LIST_WIDTH, to, cx);
        set_place(|place| place.width = to, window, cx);
    }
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

/// Puts the panel back beside the chat; false when the chat is in sight or there is none.
pub(super) fn return_to_chat(window: &mut Window, cx: &mut App) -> bool {
    if chats::chat(cx).is_none() || shown(cx).chat {
        return false;
    }
    set_place(|place| place.fill = Fill::Beside, window, cx);
    chats::focus(window, cx);
    true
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
    let now = shown(cx);
    if let Some(width) = now.panel.filter(|_| now.chat) {
        set_panel_width(width + px(by * STEP), window, cx);
    }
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
        share(
            place,
            true,
            true,
            chat_focused,
            false,
            (place.width, None),
            px(room),
        )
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
        assert_eq!(at(820., Place::default(), false), both(400.));
    }

    #[test]
    fn a_file_widens_the_panel_to_two_thirds_and_takes_the_whole_page_when_narrow() {
        let p = Place::default();
        let wide = share(p, true, true, false, true, (PANEL, None), px(1350.));
        assert!(wide.chat);
        assert_eq!(wide.panel, Some(px(900.)));
        let clamped = share(p, true, true, false, true, (PANEL, None), px(1140.));
        assert!(clamped.chat);
        assert_eq!(clamped.panel, Some(px(720.)), "chat keeps its 420 px least");
        let saved = share(p, true, true, false, true, (PANEL, Some(650.)), px(1350.));
        assert_eq!(saved.panel, Some(px(650.)));
        let narrow = share(p, true, true, false, true, (PANEL, None), px(900.));
        assert_eq!(
            narrow,
            Columns {
                chat: false,
                panel: Some(px(900.))
            }
        );
    }

    #[test]
    fn a_place_saved_before_stays_as_it_was() {
        let old: Place = serde_json::from_str(r#"{"width":500.0,"hidden":false}"#).unwrap();
        let as_was = Place {
            width: 500.,
            ..Place::default()
        };
        assert_eq!(old, as_was);
        assert!(!old.awaited);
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
        let no_chat = share(
            place(true, Fill::Beside),
            false,
            true,
            false,
            false,
            (PANEL, None),
            px(500.),
        );
        assert_eq!(no_chat.panel, Some(px(500.)), "nothing else to show");
    }
}
