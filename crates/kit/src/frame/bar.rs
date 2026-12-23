//! The window's top line: drag, zoom, traffic-light room, and minimize/maximize/close buttons.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, ClickEvent, Decorations, Div, ElementId, Global, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, Stateful, StatefulInteractiveElement,
    Styled, Tiling, Window, WindowControlArea, point, prelude::FluentBuilder,
};

use crate::basis::{Icon, row};
use crate::theme::colors;
use crate::tokens::{HAIR, ICON_SMALL, height, space, window as width};

const MAC: bool = cfg!(target_os = "macos");
const LINUX: bool = cfg!(target_os = "linux");

/// Which window buttons the system expects in the top line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chrome {
    /// macOS: traffic lights at the top left, drawn by the system.
    Mac,
    /// Linux (floating) and Windows: minimize, maximize and close at the top right.
    Controls,
    /// Full screen, tiling window manager, or server decorations: none.
    None,
}

struct ForcedChrome(Chrome);

impl Global for ForcedChrome {}

/// Overrides the detected system window buttons, for tests.
pub fn set_chrome(kind: Option<Chrome>, cx: &mut App) {
    match kind {
        Some(kind) => cx.set_global(ForcedChrome(kind)),
        None if cx.has_global::<ForcedChrome>() => {
            cx.remove_global::<ForcedChrome>();
        }
        None => {}
    }
    cx.refresh_windows();
}

fn show_linux_controls(maximized: bool, fullscreen: bool, tiling: Tiling) -> bool {
    !fullscreen && (maximized || !(tiling.top && tiling.left && tiling.bottom && tiling.right))
}

fn linux_controls(maximized: bool, fullscreen: bool, decorations: Decorations) -> bool {
    matches!(
        decorations,
        Decorations::Client { tiling } if show_linux_controls(maximized, fullscreen, tiling)
    )
}

pub fn chrome(window: &Window, cx: &App) -> Chrome {
    if window.is_fullscreen() {
        return Chrome::None;
    }
    if let Some(forced) = cx.try_global::<ForcedChrome>() {
        return forced.0;
    }
    if MAC {
        Chrome::Mac
    } else if !LINUX
        || linux_controls(
            window.is_maximized(),
            window.is_fullscreen(),
            window.window_decorations(),
        )
    {
        Chrome::Controls
    } else {
        Chrome::None
    }
}

/// Center Y of the window's top line from the window's top edge.
pub fn top_line_center() -> Pixels {
    space::SM + HAIR + height::head() / 2.
}

/// macOS traffic-light origin that puts the lights on `top_line_center()`.
pub fn traffic_light_position() -> Point<Pixels> {
    point(
        space::LG,
        (top_line_center() - width::LIGHTS_CENTER).max(Pixels::ZERO),
    )
}

/// An empty part of the top line that moves the window on drag and zooms on double click.
pub fn grab(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let id = id.into();
    let held = window.use_keyed_state(id.clone(), cx, |_, _| false);
    let set = |to: bool| {
        let held = held.clone();
        move |cx: &mut App| held.update(cx, |held, _| *held = to)
    };
    let (press, lift, leave) = (set(true), set(false), set(false));
    row()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            if e.click_count == 1 {
                press(cx);
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| lift(cx))
        .on_mouse_down_out(move |_, _, cx| leave(cx))
        .on_mouse_move(move |_, window, cx| {
            if held.update(cx, |held, _| std::mem::take(held)) {
                window.start_window_move();
            }
        })
        .on_click(|click: &ClickEvent, window, _| {
            if click.click_count() == 2 {
                match MAC {
                    true => window.titlebar_double_click(),
                    false => window.zoom_window(),
                }
            }
        })
        .when(LINUX, |d| {
            d.on_mouse_down(MouseButton::Right, |e, window, _| {
                window.show_window_menu(e.position);
            })
        })
}

/// Space for the macOS traffic lights at the left of a top line.
pub fn lights(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    lights_for(id, chrome(window, cx), window, cx)
}

pub(crate) fn lights_for(
    id: impl Into<ElementId>,
    kind: Chrome,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    (kind == Chrome::Mac).then(|| {
        grab(id, window, cx)
            .test_support()
            .flex_none()
            .w(width::LIGHTS)
            .h_full()
            .into_any_element()
    })
}

/// Minimize, maximize and close buttons at the right of a top line, when drawn by the app.
pub fn window_buttons(window: &Window, cx: &App) -> Option<Div> {
    window_buttons_for(chrome(window, cx), window, cx)
}

pub(crate) fn window_buttons_for(kind: Chrome, window: &Window, cx: &App) -> Option<Div> {
    (kind == Chrome::Controls).then(|| buttons(window, cx))
}

/// An empty top line for a page that has none of its own.
pub fn top_bar(
    id: impl Into<ElementId>,
    corner: Option<AnyElement>,
    top_left: bool,
    top_right: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    top_bar_for(
        id.into(),
        chrome(window, cx),
        corner,
        (top_left, top_right),
        window,
        cx,
    )
}

fn top_bar_for(
    id: ElementId,
    kind: Chrome,
    corner: Option<AnyElement>,
    (top_left, top_right): (bool, bool),
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let lead = top_left
        .then(|| lights_for((id.clone(), "lights"), kind, window, cx))
        .flatten();
    let has_lights = lead.is_some();
    let trail = top_right
        .then(|| window_buttons_for(kind, window, cx))
        .flatten();
    row()
        .id(id.clone())
        .test_support()
        .flex_none()
        .w_full()
        .h(height::head())
        .when(!has_lights, |d| d.pl(space::MD))
        .pr(space::MD)
        .children(lead)
        .children(corner.filter(|_| top_left))
        .child(
            grab((id, "grab"), window, cx)
                .test_support()
                .flex_1()
                .h_full(),
        )
        .children(trail)
        .into_any_element()
}

pub(crate) fn buttons(window: &Window, cx: &App) -> Div {
    let c = colors(cx);
    let can = window.window_controls();
    let size = height::control();
    let one = |id: &'static str, icon: Icon, area, act: fn(&mut Window)| {
        let over = if id == "close" { c.bad } else { c.hov };
        row()
            .id(id)
            .test_support()
            .flex_none()
            .justify_center()
            .size(size)
            .rounded_full()
            .text_color(c.t2)
            .hover(|s| {
                s.bg(over)
                    .text_color(if id == "close" { c.bg } else { c.t1 })
            })
            .window_control_area(area)
            .child(icon.size(ICON_SMALL))
            // Windows acts on the area itself.
            .when(!cfg!(windows), |d| {
                d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, _| act(window))
            })
    };
    let (minimize, zoom) = (WindowControlArea::Min, WindowControlArea::Max);
    row()
        .flex_none()
        .gap(space::XS / 2.)
        .when(can.minimize, |d| {
            d.child(one("minimize", Icon::Minus, minimize, |w| {
                w.minimize_window()
            }))
        })
        .when(can.maximize, |d| {
            let icon = match window.is_maximized() {
                true => Icon::Copy,
                false => Icon::Square,
            };
            d.child(one("zoom", icon, zoom, |w| w.zoom_window()))
        })
        .child(one(
            "close",
            Icon::Close,
            WindowControlArea::Close,
            Window::remove_window,
        ))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, div};

    use super::*;
    use crate::stage::stage;

    #[test]
    fn tiled_and_server_decorated_linux_windows_show_no_controls() {
        let all = Tiling {
            top: true,
            left: true,
            bottom: true,
            right: true,
        };
        let floating = Tiling {
            top: false,
            left: false,
            bottom: false,
            right: false,
        };
        let half = Tiling {
            top: true,
            left: true,
            bottom: true,
            right: false,
        };
        assert!(!show_linux_controls(false, false, all));
        assert!(show_linux_controls(true, false, all));
        assert!(show_linux_controls(false, false, floating));
        assert!(show_linux_controls(true, false, floating));
        assert!(show_linux_controls(false, false, half));
        assert!(!show_linux_controls(false, true, floating));
        assert!(!show_linux_controls(true, true, all));

        assert!(!linux_controls(false, false, Decorations::Server));
        assert!(!linux_controls(true, false, Decorations::Server));
        assert!(!linux_controls(
            false,
            false,
            Decorations::Client { tiling: all }
        ));
        assert!(linux_controls(
            true,
            false,
            Decorations::Client { tiling: all }
        ));
        assert!(linux_controls(
            false,
            false,
            Decorations::Client { tiling: floating }
        ));
        assert!(linux_controls(
            false,
            false,
            Decorations::Client { tiling: half }
        ));
        assert!(!linux_controls(
            true,
            true,
            Decorations::Client { tiling: all }
        ));
    }

    #[test]
    fn traffic_lights_share_the_top_line_center() {
        assert_eq!(
            traffic_light_position().y + width::LIGHTS_CENTER,
            top_line_center()
        );
    }

    #[gpui_kit::test]
    fn full_screen_clears_window_buttons_and_lights(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| div());
        cx.update(|w, cx| {
            set_chrome(Some(Chrome::Mac), cx);
            assert_eq!(chrome(w, cx), Chrome::Mac);
            w.toggle_fullscreen();
            assert_eq!(chrome(w, cx), Chrome::None);
            w.toggle_fullscreen();
            set_chrome(Some(Chrome::Controls), cx);
            assert_eq!(chrome(w, cx), Chrome::Controls);
            set_chrome(Some(Chrome::None), cx);
            assert_eq!(chrome(w, cx), Chrome::None);
            set_chrome(None, cx);
        });
    }
}
