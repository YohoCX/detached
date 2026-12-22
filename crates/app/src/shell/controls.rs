//! What the rest of the app asks of the window: its pages, its menu, the state of its lists.

use gpui_kit::base::Root;
use gpui_kit::{App, Entity, Window};
use kernel::ui_state;

use super::{Shell, ShellView};
use crate::{dock, keymap, pages, sessions};

const MENU_HIDDEN: &str = "menu.hidden";

pub(super) fn shell(window: &Window, cx: &App) -> Option<Entity<Shell>> {
    let root = window.root::<Root>()??;
    root.read(cx).view().clone().downcast().ok()
}

pub(crate) fn show_labels_after_palette(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            window.focus(&shell.focus, cx);
            shell.labels_after_palette = true;
            cx.notify();
        });
    }
}

pub(crate) fn label_key(key: &gpui_kit::Keystroke, w: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(w, cx)
        && shell.read(cx).labels.is_open()
    {
        shell.update(cx, |s, cx| s.labels.key(key, keymap::navigating(w), w, cx));
    }
}

/// Opens the page `id` in the place of the mission.
pub(crate) fn show_page(id: &str, window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    pages::open(id, window, cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            shell.menu_over = false;
            window.focus(&shell.focus, cx);
            cx.notify();
        });
    }
}

pub(crate) fn show_overview(window: &mut Window, cx: &mut App) {
    show_page(pages::TODAY, window, cx);
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    pages::open(pages::MISSION, window, cx);
    if let Some(shell) = shell(window, cx)
        && shell.read(cx).menu_over
    {
        shell.update(cx, |shell, cx| {
            shell.menu_over = false;
            cx.notify();
        });
    }
}

pub(crate) fn current_view(window: &Window, cx: &App) -> Option<ShellView> {
    shell(window, cx)?;
    Some(match pages::current(window, cx).id.as_ref() {
        pages::TODAY => ShellView::Overview,
        pages::MISSION => ShellView::Session,
        _ => ShellView::Page,
    })
}

pub(crate) fn anchored_event(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overview_state.read(cx).anchored_event.clone())
}

pub(crate) fn set_anchored_event(id: Option<String>, window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.anchored_event = id;
            cx.notify();
        });
    }
}

pub(crate) fn toggle_all_events(window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.show_all_events = !st.show_all_events;
            cx.notify();
        });
    }
}

/// Whether the menu is on screen: beside the page, or over it in a narrow window.
pub(super) fn menu_shown(window: &Window, cx: &App) -> bool {
    if kit::frame::narrow(window) {
        return shell(window, cx).is_some_and(|shell| shell.read(cx).menu_over);
    }
    !ui_state::get(MENU_HIDDEN, cx).unwrap_or(false)
}

/// Whether the menu takes a place of its own beside the page.
pub(super) fn menu_beside(window: &Window, cx: &App) -> bool {
    let place = dock::place(cx);
    let covered = pages::is_open(pages::MISSION, window, cx)
        && place.fill == dock::Fill::Window
        && !place.hidden;
    let hidden = ui_state::get(MENU_HIDDEN, cx).unwrap_or(false);
    !covered && !hidden && !kit::frame::narrow(window)
}

pub(crate) fn set_menu(shown: bool, window: &mut Window, cx: &mut App) {
    if !kit::frame::narrow(window) {
        ui_state::set(MENU_HIDDEN, !shown, cx);
    } else if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            shell.menu_over = shown;
            cx.notify();
        });
    }
    window.refresh();
}

pub(super) fn toggle_menu(window: &mut Window, cx: &mut App) {
    let shown = menu_shown(window, cx);
    set_menu(!shown, window, cx);
}

pub(super) fn toggle_panel(window: &mut Window, cx: &mut App) {
    enter_session(window, cx);
    let columns = dock::columns(super::mission::room(menu_beside(window, cx), window), cx);
    if columns.panel.is_some() && dock::chat(cx).is_some() {
        dock::hide_panel(window, cx);
    } else {
        dock::show_panel(window, cx);
    }
}

/// Leaves the chat alone in the window, and brings the rest back.
pub(super) fn toggle_chat_alone(window: &mut Window, cx: &mut App) {
    enter_session(window, cx);
    if dock::chat(cx).is_none() {
        kernel::activity::say("This mission has no chat yet", false, cx);
        return;
    }
    let alone = !menu_shown(window, cx) && dock::place(cx).hidden;
    if !kit::frame::narrow(window) {
        set_menu(alone, window, cx);
    }
    if alone {
        dock::show_panel(window, cx);
    } else {
        dock::hide_panel(window, cx);
    }
}
