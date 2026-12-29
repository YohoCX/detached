//! What the rest of the app asks of the window: its pages, its menu, the state of its lists.

use gpui_kit::base::Root;
use gpui_kit::{App, Entity, Window};
use kernel::own::{set_own, take_own};
use kernel::workspace;

use super::{Shell, ShellView};
use crate::dock::{self, Fill, can_hide_panel, set_place};
use crate::{keymap, pages};

const MENU_HIDDEN: &str = "menu.hidden";

pub(super) fn shell(window: &Window, cx: &App) -> Option<Entity<Shell>> {
    let root = window.root::<Root>()??;
    root.read(cx).view().clone().downcast().ok()
}

pub(crate) fn label_key(key: &gpui_kit::Keystroke, w: &mut Window, cx: &mut App) {
    crate::window::note_key(key, w, cx);
    if let Some(shell) = shell(w, cx)
        && shell.read(cx).labels.is_open()
    {
        shell.update(cx, |s, cx| s.labels.key(key, keymap::navigating(w), w, cx));
    }
}

pub(super) fn hide_narrow_menu(window: &mut Window, cx: &mut App) {
    if kit::frame::narrow(window) {
        set_menu(false, window, cx);
    }
}

pub(crate) fn show_overview(window: &mut Window, cx: &mut App) {
    crate::settings::close_in(window, cx);
    pages::open(pages::TODAY, window, cx);
    hide_narrow_menu(window, cx);
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    crate::settings::close_in(window, cx);
    pages::open(pages::MISSION, window, cx);
    hide_narrow_menu(window, cx);
}

pub(crate) fn current_view(window: &Window, cx: &App) -> Option<ShellView> {
    shell(window, cx)?;
    Some(match pages::current(window, cx).id.as_ref() {
        pages::TODAY => ShellView::Overview,
        pages::MISSION => ShellView::Session,
        _ => ShellView::Page,
    })
}

fn menu_covered(window: &Window, cx: &App) -> bool {
    let place = dock::place(cx);
    pages::is_open(pages::MISSION, window, cx) && place.fill == Fill::Window && !place.hidden
}

/// Until the person says otherwise, it leaves the first start alone in the window.
fn menu_hidden(window: &Window, cx: &App) -> bool {
    !crate::tour::runs(window, cx)
        && workspace::kept(MENU_HIDDEN, cx)
            .unwrap_or_else(|| pages::is_open(pages::FIRST, window, cx))
}

/// Whether the menu is on screen: beside the page, or over it in a narrow window.
pub(crate) fn menu_shown(window: &Window, cx: &App) -> bool {
    if menu_covered(window, cx) {
        return false;
    }
    if kit::frame::narrow(window) {
        let page = pages::current(window, cx);
        return shell(window, cx).is_some_and(|s| s.read(cx).menu_over == Some(page));
    }
    !menu_hidden(window, cx)
}

/// Whether the menu takes a place of its own beside the page.
pub(super) fn menu_beside(window: &Window, cx: &App) -> bool {
    !menu_covered(window, cx) && !menu_hidden(window, cx) && !kit::frame::narrow(window)
}

pub(crate) fn set_menu(shown: bool, window: &mut Window, cx: &mut App) {
    apply_menu(shown, true, window, cx);
}

/// Shows or hides the menu for a temporary overlay without changing the saved wide-menu setting.
pub(crate) fn set_menu_temporary(shown: bool, window: &mut Window, cx: &mut App) {
    apply_menu(shown, false, window, cx);
}

fn apply_menu(shown: bool, keep: bool, window: &mut Window, cx: &mut App) {
    if shown && menu_covered(window, cx) {
        set_place(|place| place.fill = Fill::Page, window, cx);
    }
    let narrow = kit::frame::narrow(window);
    if keep && !narrow {
        workspace::keep(MENU_HIDDEN, !shown, cx);
    }
    if let Some(shell) = shell(window, cx) {
        let over = (narrow && shown).then(|| pages::current(window, cx));
        shell.update(cx, |shell, cx| {
            if narrow || !keep {
                shell.menu_over = over;
            }
            if !shown {
                shell.customizing = None;
            }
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
    let columns = dock::columns(
        super::mission::room(menu_beside(window, cx), window, cx),
        cx,
    );
    if columns.panel.is_some() && can_hide_panel(cx) {
        dock::hide_panel(window, cx);
    } else {
        dock::show_panel(window, cx);
    }
}

/// Whether the menu stood beside the page before the chat was left alone.
struct MenuWas(bool);

/// Leaves the chat alone in the window, and brings the rest back.
pub(super) fn toggle_chat_alone(window: &mut Window, cx: &mut App) {
    enter_session(window, cx);
    if dock::chat(cx).is_none() {
        kernel::activity::say("This mission has no chat yet", false, cx);
        return;
    }
    if !menu_shown(window, cx) && dock::place(cx).hidden {
        let was = take_own::<MenuWas>(cx).is_none_or(|was| was.0);
        if was && !kit::frame::narrow(window) {
            set_menu(true, window, cx);
        }
        dock::show_panel(window, cx);
    } else {
        set_own(MenuWas(!menu_hidden(window, cx)), cx);
        set_menu(false, window, cx);
        dock::hide_panel(window, cx);
    }
}

#[derive(Default)]
struct AppActive(bool);

impl gpui_kit::Global for AppActive {}

pub(super) fn set_app_active(active: bool, cx: &mut App) {
    if active {
        cx.set_global(AppActive(true));
    }
}

/// Fires app-wide activation transitions only when leaving or returning to Detached as a whole.
pub(super) fn app_activation(active: bool, cx: &mut App) {
    if !active {
        kernel::spawn(cx, async move |cx| {
            cx.update(|cx| {
                if !crate::window::main_active(cx)
                    && std::mem::replace(&mut cx.default_global::<AppActive>().0, false)
                {
                    kernel::invalidate::deactivated(cx);
                }
            });
        })
        .detach();
    } else if !std::mem::replace(&mut cx.default_global::<AppActive>().0, true) {
        kernel::invalidate::activated(cx);
    }
}
