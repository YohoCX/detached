//! The strip a window is moved by, and its buttons where the system draws none.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, ClickEvent, Decorations, Div, ElementId, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Stateful, StatefulInteractiveElement, Styled, Window,
    WindowControlArea, div, prelude::FluentBuilder,
};

use crate::basis::{Icon, row};
use crate::theme::colors;
use crate::tokens::{ICON_SMALL, height, space};

const MAC: bool = cfg!(target_os = "macos");
const LINUX: bool = cfg!(target_os = "linux");

/// A part of the window it is moved by.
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
        .on_mouse_down(MouseButton::Left, move |_, _, cx| press(cx))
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

/// Whether the system leaves the window's top to us.
pub(super) fn ours(window: &Window) -> bool {
    match MAC {
        true => !window.is_fullscreen(),
        false => !LINUX || matches!(window.window_decorations(), Decorations::Client { .. }),
    }
}

/// Over the page where the window buttons are ours to draw; macOS puts its own over the menu.
pub(super) fn top(
    corner: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Option<impl IntoElement + use<>> {
    (!MAC && ours(window)).then(|| {
        grab("bar", window, cx)
            .flex_none()
            .h(height::bar())
            .pl(space::SM)
            .children(corner)
            .child(div().flex_1())
            .child(buttons(window, cx))
    })
}

pub(crate) fn buttons(window: &Window, cx: &App) -> Div {
    let c = colors(cx);
    let can = window.window_controls();
    let size = height::bar();
    let one = |id: &'static str, icon: Icon, area, act: fn(&mut Window)| {
        let over = if id == "close" { c.bad } else { c.hov };
        row()
            .id(id)
            .test_support()
            .flex_none()
            .justify_center()
            .size(size)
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
        .gap_0()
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
