//! What an enlarged picture shows of the window.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{App, Bounds, IntoElement, Pixels, Point, Styled, Window, canvas, point, px};

/// `at`, moved so that nothing beside the picture shows.
pub(crate) fn inside(at: Point<Pixels>, by: f32, window: &Window) -> Point<Pixels> {
    let most = window.viewport_size().map(|v| v * (1. - 1. / by));
    point(
        at.x.clamp(px(0.), most.width),
        at.y.clamp(px(0.), most.height),
    )
}

/// Fills what floats: an enlarged picture moves to it wherever it comes to stand, `drawn` before.
pub(crate) fn brought(drawn: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    let place = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        if drawn.replace(bounds) != bounds {
            window.defer(cx, move |window, _| bring(bounds, window));
        }
    };
    canvas(place, |_, _, _, _| {}).absolute().inset_0()
}

/// Its top left corner first.
fn bring(what: Bounds<Pixels>, window: &mut Window) {
    let (by, at) = window.magnification();
    let seen = window.viewport_size().map(|v| v / by);
    let to =
        |at: Pixels, seen: Pixels, from: Pixels, long: Pixels| at.max(from + long - seen).min(from);
    let to = point(
        to(at.x, seen.width, what.left(), what.size.width),
        to(at.y, seen.height, what.top(), what.size.height),
    );
    let to = inside(to, by, window);
    if by > 1. && to != at {
        window.magnify(by, to);
    }
}
