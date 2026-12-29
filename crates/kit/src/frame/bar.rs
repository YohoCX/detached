//! The line over the window: drag, zoom, traffic-light room, and minimize/maximize/close buttons.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, ClickEvent, Decorations, Div, ElementId, Global, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, RenderOnce, Stateful,
    StatefulInteractiveElement, Styled, Tiling, Window, WindowControlArea, point,
    prelude::FluentBuilder,
};

use crate::basis::{Icon, row};
use crate::theme::{colors, within};
use crate::tokens::{ICON_SMALL, height, space, window as width};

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
    height::head() / 2.
}

/// macOS traffic-light origin that puts the lights on `top_line_center()`.
pub fn traffic_light_position() -> Point<Pixels> {
    point(
        space::LG,
        (top_line_center() - width::LIGHTS_CENTER).max(Pixels::ZERO),
    )
}

/// An empty part of the top line that moves the window on drag and zooms on double click.
fn grab(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let id = id.into();
    let held = window.use_keyed_state(id.clone(), cx, |_, _| false);
    let set = |to: bool| {
        let held = held.clone();
        move |cx: &mut App| held.update(cx, |held, _| *held = to)
    };
    let (press, lift, lift_out, leave) = (set(true), set(false), set(false), set(false));
    row()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            if e.click_count == 1 {
                press(cx);
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| lift(cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| lift_out(cx))
        .on_mouse_down_out(move |_, _, cx| leave(cx))
        .on_mouse_move(move |e, window, cx| {
            let was = held.update(cx, |held, _| std::mem::take(held));
            if was && e.pressed_button == Some(MouseButton::Left) {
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

type Act = fn(&mut Window, &mut App);

struct Cross(Act);

impl Global for Cross {}

/// What the cross the app draws does, in every window.
pub fn set_cross(close: Act, cx: &mut App) {
    cx.set_global(Cross(close));
}

/// The line over the whole window, the same on every system: the app's parts between the buttons of
/// the system. Its empty places move the window.
#[derive(IntoElement, Default)]
pub struct Bar {
    lead: Vec<AnyElement>,
    middle: Option<AnyElement>,
    trail: Vec<AnyElement>,
    kind: Option<Chrome>,
}

pub fn bar() -> Bar {
    Bar::default()
}

impl Bar {
    /// At the left; gives way before the rest.
    pub fn lead(mut self, part: impl IntoElement) -> Self {
        self.lead.push(part.into_any_element());
        self
    }

    /// In the middle of the window while both sides have room.
    pub fn middle(mut self, part: impl IntoElement) -> Self {
        self.middle = Some(part.into_any_element());
        self
    }

    /// At the right.
    pub fn trail(mut self, part: impl IntoElement) -> Self {
        self.trail.push(part.into_any_element());
        self
    }

    /// As on another system, for the gallery.
    pub(crate) fn on(mut self, kind: Chrome) -> Self {
        self.kind = Some(kind);
        self
    }
}

impl RenderOnce for Bar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kind = self.kind.unwrap_or_else(|| chrome(window, cx));
        let lights = (kind == Chrome::Mac).then(|| {
            grab("bar.lights", window, cx)
                .test_support()
                .flex_none()
                .ml(-space::MD)
                .w(width::LIGHTS)
                .h_full()
        });
        let before = grab("bar.before", window, cx).test_support();
        let after = grab("bar.after", window, cx).test_support();
        let left = row()
            .flex_1()
            .h_full()
            .children(lights)
            .children(self.lead)
            .child(before.flex_1().h_full());
        let right = row()
            .h_full()
            .map(|d| match self.middle {
                Some(_) => d.flex_1().min_w_auto(),
                None => d.flex_none(),
            })
            .child(after.flex_1().h_full())
            .children(self.trail)
            .children((kind == Chrome::Controls).then(|| buttons(window, cx)));
        let line = row()
            .id("bar")
            .test_support()
            .flex_none()
            .w_full()
            .h(height::head())
            .px(space::MD)
            .child(left)
            .children(self.middle)
            .child(right);
        within(colors(cx).menu(), line)
    }
}

fn buttons(window: &Window, cx: &App) -> Div {
    let close = cx
        .try_global::<Cross>()
        .map_or::<Act, _>(|_, _| {}, |cross| cross.0);
    let c = colors(cx);
    let can = window.window_controls();
    let size = height::control();
    let one = |id: &'static str, icon: Icon, area, act: Act| {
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
                    .on_click(move |_, window, cx| act(window, cx))
            })
    };
    let (minimize, zoom) = (WindowControlArea::Min, WindowControlArea::Max);
    row()
        .flex_none()
        .gap(space::XS / 2.)
        .when(can.minimize, |d| {
            d.child(one("minimize", Icon::Minus, minimize, |w, _| {
                w.minimize_window()
            }))
        })
        .when(can.maximize, |d| {
            let icon = match window.is_maximized() {
                true => Icon::Copy,
                false => Icon::Square,
            };
            d.child(one("zoom", icon, zoom, |w, _| w.zoom_window()))
        })
        .child(one("close", Icon::Close, WindowControlArea::Close, close))
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Modifiers, TestAppContext, div, px, size};

    use super::*;
    use crate::basis::small;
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

    #[gpui_kit::test]
    fn releasing_outside_the_bar_does_not_drag_on_later_hover(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| div().size_full().child(bar().on(Chrome::None)));
        let grab = cx.update(|w, _| w.find("bar.before").bounds());
        let inside = grab.center();
        let below = point(inside.x, grab.bottom() + height::head());
        let left = MouseButton::Left;

        cx.simulate_mouse_down(inside, left, Modifiers::none());
        cx.simulate_mouse_up(below, left, Modifiers::none());
        cx.simulate_mouse_move(inside, None, Modifiers::none());

        cx.simulate_mouse_down(inside, left, Modifiers::none());
        cx.simulate_mouse_up(below, left, Modifiers::none());
        cx.simulate_mouse_move(inside, Some(left), Modifiers::none());

        cx.simulate_mouse_down(inside, left, Modifiers::none());
        cx.simulate_mouse_move(inside, None, Modifiers::none());
        cx.simulate_mouse_move(inside, Some(left), Modifiers::none());
    }

    #[gpui_kit::test]
    fn a_long_lead_gives_way_before_the_middle_and_the_trail(cx: &mut TestAppContext) {
        let long = "a very long title that must give way before the rest ".repeat(6);
        let mut cx = stage(cx, move |_, _| {
            let lead = div()
                .id("lead")
                .test_support()
                .min_w_0()
                .child(small(long.clone()));
            let mid = div()
                .id("mid")
                .test_support()
                .flex_none()
                .w(px(200.))
                .h(height::control());
            let trail = div()
                .id("trail")
                .test_support()
                .flex_none()
                .w(px(120.))
                .h(height::control());
            let line = bar().on(Chrome::None).lead(lead).middle(mid).trail(trail);
            div().size_full().child(line)
        });
        cx.simulate_resize(size(px(800.), px(200.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let at = |id: &'static str| w.find(id).bounds();
            assert!(at("lead").right() <= at("mid").left());
            assert!(at("mid").right() <= at("trail").left());
            assert!(at("trail").right() <= at("bar").right());
        });
    }
}
