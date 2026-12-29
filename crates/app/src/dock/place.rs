//! How the chat and the panel of a mission share the page.

use gpui_kit::{App, Entity, EntityId, Focusable, Pixels, Window};
use kernel::doc::Doc;
use kernel::own::{own, owned};
use kernel::workspace::Workspace;
use kit::tokens::{files as file_size, part, space, width, window as size};
use serde::{Deserialize, Serialize};

use crate::sizes;

use super::{
    DocTab, Layouts, chats, current_area, docs, file_tabs, hooks, layout_key, panes, tools,
};

const STEP: f32 = 0.03;
const LIST_WIDTH: &str = "size.mission.list";
const FILE_WIDTH: &str = "size.mission.file";

fn chat_most() -> Pixels {
    width::input() + space::MD * 2.
}

fn wide_first() -> Pixels {
    file_size::tree() + file_size::code_least()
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

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct Place {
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
    chosen: Option<f32>,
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
    let both = |panel: Pixels| Columns {
        chat: true,
        panel: Some(panel),
    };
    let least = part::least();
    if let Some(part) = chosen {
        return both((room * part).min(room - least).max(least));
    }
    let panel_first = if wide {
        wide_first()
    } else {
        size::panel_first()
    };
    if room < size::chat_first() + panel_first {
        return alone(chat_focused);
    }
    let want = if wide {
        room * (2. / 3.)
    } else {
        // It takes the empty sides of the chat.
        size::panel().max(room - chat_most())
    };
    both(want.min(room - size::chat_first()))
}

/// Whether the panel is showing an open file or diff, which widens it.
pub(crate) fn wide_mode(cx: &App) -> bool {
    let Some(area) = current_area(cx) else {
        return false;
    };
    let area = area.read(cx);
    panes::groups(area)
        .into_iter()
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
    let layouts = owned::<Layouts>(cx);
    let place = layouts.and_then(|l| l.places.get(&layout_key(cx)));
    place.copied().unwrap_or_default()
}

fn width_key(wide: bool) -> &'static str {
    if wide { FILE_WIDTH } else { LIST_WIDTH }
}

/// Whether the current session has a chat that can take the page when the panel hides.
pub(crate) fn can_hide_panel(cx: &App) -> bool {
    chats::chat(cx).is_some() || chats::chat_comes(cx)
}

pub(crate) fn columns(room: Pixels, cx: &App) -> Columns {
    if let Some(layouts) = owned::<Layouts>(cx) {
        layouts.room.set(room);
    }
    let panel = current_area(cx).is_some_and(|area| !docs(area.read(cx)).is_empty());
    let chat = can_hide_panel(cx);
    let place = place(cx);
    let wide = panel && wide_mode(cx);
    let chosen = sizes::share(width_key(wide), cx);
    let chat_focused = chats::chat_focused(cx);
    share(place, chat, panel, chat_focused, wide, chosen, room)
}

/// What is on screen since the page was last drawn.
pub(super) fn shown(cx: &App) -> Columns {
    let room = owned::<Layouts>(cx).map(|l| l.room.get());
    columns(room.unwrap_or_default(), cx)
}

/// Whether `doc` is currently on screen in the mission's panel.
pub(crate) fn doc_visible(doc: &Doc, cx: &App) -> bool {
    if shown(cx).panel.is_none() {
        return false;
    }
    let Some(area) = current_area(cx) else {
        return false;
    };
    let area = area.read(cx);
    panes::groups(area)
        .into_iter()
        .filter_map(|(_, tabs, selected)| {
            tabs.get(selected)
                .and_then(|id| area.panel(*id))
                .and_then(|p| p.view().downcast::<DocTab>().ok())
        })
        .any(|tab| {
            let tab = tab.read(cx);
            if file_tabs::is_file(doc) {
                file_tabs::is_tool(&tab.doc)
                    && file_tabs::file(cx).is_some_and(|f| f.read(cx).doc == *doc)
            } else {
                tab.doc == *doc
            }
        })
}

/// Whether `view` is the shown tab on a page in front and nothing blocks keyboard focus.
pub(crate) fn can_focus_doc_view(view: EntityId, window: &Window, cx: &App) -> bool {
    if hooks::focus_blocked(cx) {
        return false;
    }
    let Some(doc) = Workspace::get(cx).shown() else {
        return false;
    };
    let matches = |tab: &Entity<DocTab>| {
        let tab = tab.read(cx);
        tab.view.as_ref().is_some_and(|v| v.entity_id() == view) && &tab.doc == doc
    };
    if crate::actions::on_file_tabs(window, cx) {
        return file_tabs::shown_in(window, cx).is_some_and(|tab| matches(&tab));
    }
    if !crate::pages::is_open(crate::pages::MISSION, window, cx) {
        return false;
    }
    let Some(area) = current_area(cx) else {
        return false;
    };
    if !matches!(doc, Doc::Chat { .. } | Doc::Terminal { .. }) && !doc_visible(doc, cx) {
        return false;
    }
    let held = [super::chat(cx), super::file(cx)]
        .into_iter()
        .flatten()
        .chain(super::terminals::visible_tabs(cx))
        .any(|tab| matches(&tab));
    let area = area.read(cx);
    held || docs(area)
        .into_iter()
        .any(|(id, tab)| matches(&tab) && super::active(area).contains(&id))
}

/// The mission's chat, unless the panel stands over it.
pub(crate) fn chat_in_sight(cx: &App) -> Option<Doc> {
    let tab = chats::chat(cx).filter(|_| shown(cx).chat)?;
    Some(tab.read(cx).doc.clone())
}

/// Whether one looks at the panel where the chat, which is still to come, has no room beside it.
pub(crate) fn panel_alone(cx: &App) -> bool {
    chats::chat_comes(cx) && !shown(cx).chat
}

/// Brings the chat in sight, with the keyboard in it.
pub(crate) fn to_chat(window: &mut Window, cx: &mut App) {
    set_place(|place| place.fill = Fill::Beside, window, cx);
    chats::focus(window, cx);
}

/// Gives the keyboard to what is in sight: the chat, else the panel.
pub(crate) fn focus_seen(window: &mut Window, cx: &mut App) {
    if !hooks::focus_blocked(cx) && !(shown(cx).chat && chats::focus(window, cx)) {
        focus_panel(window, cx);
    }
}

/// Moves the keyboard to the half of the panel one was in.
pub(super) fn focus_panel(window: &mut Window, cx: &mut App) {
    let half = current_area(cx).map_or(0, |area| panes::focus_index(area.read(cx), cx));
    panes::focus_half(half, window, cx);
}

/// Opens over it the bar that finds words.
pub(crate) fn find_in_chat(window: &mut Window, cx: &mut App) {
    to_chat(window, cx);
    if let Some(chat) = chats::chat(cx) {
        kit::find::open_at(chat.read(cx).focus_handle(cx), window, cx);
    }
}

/// Changes the place as the person wants it. A panel they showed or hid no longer comes by itself.
pub(crate) fn set_place(change: impl FnOnce(&mut Place), window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    let places = &mut own::<Layouts>(cx).places;
    let place = places.entry(key).or_default();
    let hidden = place.hidden;
    change(place);
    place.awaited &= place.hidden == hidden;
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
}

/// Puts an awaited panel beside the chat, which keeps the keyboard; it waits on where only one of
/// them has room.
pub(crate) fn bring_panel(cx: &mut App) {
    let key = layout_key(cx);
    let layouts = own::<Layouts>(cx);
    let fits = layouts.room.get() >= size::chat_first() + size::panel_first();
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

/// `to` is the part of the page that the panel takes.
pub(crate) fn set_panel_width(to: Option<f32>, window: &mut Window, cx: &mut App) {
    sizes::keep(width_key(wide_mode(cx)))(to, window, cx);
}

pub(crate) fn hide_panel(window: &mut Window, cx: &mut App) {
    if !can_hide_panel(cx) {
        return;
    }
    set_place(
        |place| {
            (place.hidden, place.awaited) = (true, false);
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
    let room = own::<Layouts>(cx).room.get();
    if room <= Pixels::ZERO {
        return;
    }
    let least = part::least() / room;
    if least >= 0.5 {
        return;
    }
    if let Some(width) = now.panel.filter(|_| now.chat) {
        let to = (width / room + by * STEP).clamp(least, 1. - least);
        set_panel_width(Some(to), window, cx);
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
    use gpui_kit::px;

    use super::*;

    fn at(room: f32, place: Place, chat_focused: bool) -> Columns {
        share(place, true, true, chat_focused, false, None, px(room))
    }

    /// The panel beside the chat, which is there.
    fn beside(wide: bool, chosen: Option<f32>, room: f32) -> Option<f32> {
        let all = share(Place::default(), true, true, false, wide, chosen, px(room));
        all.panel.filter(|_| all.chat).map(|w| w.as_f32().round())
    }

    #[test]
    fn the_panel_stands_beside_the_chat_while_both_have_room() {
        let empty_sides = 1400. - f32::from(chat_most());
        for (wide, chosen, room, panel) in [
            (false, None, 1020., Some(420.)),
            (false, None, 1400., Some(empty_sides)),
            (false, None, 820., Some(400.)),
            (false, None, 819., None),
            (true, None, 1350., Some(900.)),
            (true, None, 1140., Some(720.)),
            (true, None, 900., None),
        ] {
            assert_eq!(beside(wide, chosen, room), panel, "{wide} {room}");
        }
    }

    #[test]
    fn a_dragged_panel_is_any_part_of_any_room_down_to_its_least() {
        let least = part::least().as_f32();
        for wide in [false, true] {
            for (part, room, panel) in [
                (0.5, 1600., 800.),
                (0.5, 700., 350.),
                (0.01, 1600., least),
                (0.99, 1600., 1600. - least),
            ] {
                assert_eq!(beside(wide, Some(part), room), Some(panel), "{part} {room}");
            }
        }
    }

    #[test]
    fn a_place_saved_before_stays_as_it_was() {
        let old: Place = serde_json::from_str(r#"{"width":500.0,"hidden":true}"#).unwrap();
        let hidden = true;
        assert_eq!(
            old,
            Place {
                hidden,
                ..Place::default()
            }
        );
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
        let hidden = place(true, Fill::Beside);
        let no_chat = share(hidden, false, true, false, false, None, px(500.));
        assert_eq!(no_chat.panel, Some(px(500.)), "nothing else to show");
    }
}
