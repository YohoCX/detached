//! What stands around every window: the size of its text and, where the system leaves the edge to
//! the app (Linux), its shadow, its line and the places it is resized from.

use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, Decorations, Div, Edges, HitboxBehavior,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render, ResizeEdge, Size,
    Stateful, Styled, Tiling, Window, black, canvas, div, point, prelude::FluentBuilder, px, size,
};

use crate::basis::shade;
use crate::theme::{colors, theme};
use crate::tokens::HAIR;
use crate::tokens::window::{REACH, SHADOW};

struct Edge;

pub(crate) fn init(cx: &mut App) {
    Root::register_plugin::<Edge>(cx, |_, _| Edge);
}

impl RootPlugin for Edge {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_rem_size(px(theme(cx).text));
    }

    fn style(&self, surface: &mut Stateful<Div>, _: &mut Window, cx: &mut App) {
        let theme = theme(cx);
        let style = surface.style();
        style.text.font_family = Some(theme.font.clone());
        style.text.color = Some(theme.colors.t1);
        style.background = Some(theme.colors.bg.into());
    }

    fn decorate(
        &self,
        surface: AnyElement,
        _: &Root,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        match window.window_decorations() {
            Decorations::Server => surface,
            Decorations::Client { tiling } => around(surface, tiling, window, cx),
        }
    }
}

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How wide what stands in the window is, without its shadow and line.
pub fn inner_width(window: &Window) -> Pixels {
    let whole = window.viewport_size().width;
    match window.window_decorations() {
        Decorations::Server => whole,
        Decorations::Client { tiling } => whole - outside(tiling),
    }
}

fn outside(held: Tiling) -> Pixels {
    let at = inset(held);
    at.left + at.right + line(held.left) + line(held.right)
}

fn line(held: bool) -> Pixels {
    if held { Pixels::ZERO } else { HAIR }
}

/// `surface` with its edge; the sides `held` by the screen or a neighbor have none.
fn around(surface: AnyElement, held: Tiling, window: &mut Window, cx: &App) -> AnyElement {
    // Always the whole of it: without it the first resize after a full screen makes the window grow.
    window.set_client_inset(SHADOW);
    let (at, dark) = (inset(held), black());
    let deep = if window.is_window_active() {
        0.18
    } else {
        0.12
    };
    let framed = div()
        .size_full()
        .overflow_hidden()
        .border_color(colors(cx).ring)
        .border_t(line(held.top))
        .border_r(line(held.right))
        .border_b(line(held.bottom))
        .border_l(line(held.left))
        // It must end within `SHADOW`, or the end of the window cuts it.
        .when(!held.is_tiled(), |d| {
            let shades = [(2., 10., -1.), (1., 3., 0.)];
            let shades = shades.map(|(y, blur, spread)| shade(dark.opacity(deep), y, blur, spread));
            d.shadow(shades.to_vec())
        })
        .child(surface);
    div()
        .id("window.edge")
        .relative()
        .size_full()
        .pt(at.top)
        .pr(at.right)
        .pb(at.bottom)
        .pl(at.left)
        .child(framed)
        .when(window.is_resizable(), |d| {
            d.child(cursors(held))
                .on_mouse_down(MouseButton::Left, move |press, window, _| {
                    let grips = grips(window.viewport_size(), held);
                    let grip = grips.iter().rfind(|(_, at)| at.contains(&press.position));
                    if let Some((edge, _)) = grip {
                        window.start_window_resize(*edge);
                    }
                })
        })
        .into_any_element()
}

fn inset(held: Tiling) -> Edges<Pixels> {
    let side = |held: bool| if held { Pixels::ZERO } else { SHADOW };
    Edges {
        top: side(held.top),
        right: side(held.right),
        bottom: side(held.bottom),
        left: side(held.left),
    }
}

/// Where a window of `all` is resized from; the corners come last and lie over the sides.
fn grips(all: Size<Pixels>, held: Tiling) -> Vec<(ResizeEdge, Bounds<Pixels>)> {
    use ResizeEdge::*;
    let at = inset(held);
    let line = Bounds::from_corners(
        point(at.left, at.top),
        point(all.width - at.right, all.height - at.bottom),
    );
    let whole = line.dilate(REACH);
    let band = REACH * 2.;
    let (left, top) = (whole.left(), whole.top());
    let (right, bottom) = (whole.right() - band, whole.bottom() - band);
    let Size { width, height } = whole.size;
    let grip = |x, y, width, height| Bounds::new(point(x, y), size(width, height));
    [
        (Top, held.top, grip(left, top, width, band)),
        (Bottom, held.bottom, grip(left, bottom, width, band)),
        (Left, held.left, grip(left, top, band, height)),
        (Right, held.right, grip(right, top, band, height)),
        (TopLeft, held.top || held.left, grip(left, top, band, band)),
        (
            TopRight,
            held.top || held.right,
            grip(right, top, band, band),
        ),
        (
            BottomLeft,
            held.bottom || held.left,
            grip(left, bottom, band, band),
        ),
        (
            BottomRight,
            held.bottom || held.right,
            grip(right, bottom, band, band),
        ),
    ]
    .into_iter()
    .filter(|(_, held, _)| !held)
    .map(|(edge, _, at)| (edge, at))
    .collect()
}

fn cursors(held: Tiling) -> impl IntoElement {
    canvas(
        move |_, window, _| {
            let grips = grips(window.viewport_size(), held).into_iter();
            let hitbox = |(edge, at)| (edge, window.insert_hitbox(at, HitboxBehavior::Normal));
            grips.map(hitbox).collect::<Vec<_>>()
        },
        |_, grips, window, _| {
            for (edge, hitbox) in grips {
                window.set_cursor_style(cursor(edge), &hitbox);
            }
        },
    )
    .absolute()
    .inset_0()
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    use ResizeEdge::*;
    match edge {
        Top | Bottom => CursorStyle::ResizeUpDown,
        Left | Right => CursorStyle::ResizeLeftRight,
        TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
        TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::base::TestSupportExt;
    use gpui_kit::base::test_support::texts;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::basis::small;
    use crate::stage::stage;

    /// What a press at `x`, `y` of a window of 1000 × 800 resizes.
    #[track_caller]
    fn check(held: Tiling, x: f32, y: f32, is: Option<ResizeEdge>) {
        let grips = grips(size(px(1000.), px(800.)), held);
        let grip = grips
            .iter()
            .rfind(|(_, at)| at.contains(&point(px(x), px(y))));
        assert_eq!(grip.map(|(edge, _)| *edge), is, "at {x}, {y}, {held:?}");
    }

    #[test]
    fn a_window_is_resized_at_its_line_and_not_in_its_shadow() {
        use ResizeEdge::*;
        let free = Tiling::default();
        check(free, 500., 20., Some(Top));
        check(free, 500., 780., Some(Bottom));
        check(free, 20., 400., Some(Left));
        check(free, 980., 400., Some(Right));
        check(free, 18., 22., Some(TopLeft));
        check(free, 982., 22., Some(TopRight));
        check(free, 18., 782., Some(BottomLeft));
        check(free, 982., 782., Some(BottomRight));
        check(free, 500., 10., None);
        check(free, 500., 30., None);
        check(free, 5., 5., None);
    }

    #[test]
    fn a_side_held_by_the_screen_is_not_resized() {
        use ResizeEdge::*;
        let left_half = Tiling {
            right: false,
            ..Tiling::tiled()
        };
        check(left_half, 980., 400., Some(Right));
        check(left_half, 980., 1., Some(Right));
        check(left_half, 1., 400., None);
        check(left_half, 500., 1., None);
        check(Tiling::tiled(), 1., 1., None);
    }

    #[gpui_kit::test]
    fn what_is_in_the_window_stands_within_its_line(cx: &mut TestAppContext) {
        for (held, at) in [(Tiling::default(), 21.), (Tiling::tiled(), 0.)] {
            let mut cx = stage(cx, move |window, cx| {
                around(small("Inside").into_any_element(), held, window, cx)
            });
            cx.update(|w, _| {
                let text = texts(w).into_iter().find(|t| t.text() == "Inside").unwrap();
                assert_eq!(text.bounds().origin, point(px(at), px(at)));
            });
        }
    }

    #[gpui_kit::test]
    fn the_width_inside_is_what_the_edge_leaves(cx: &mut TestAppContext) {
        let half = Tiling {
            right: false,
            ..Tiling::tiled()
        };
        for held in [Tiling::default(), half, Tiling::tiled()] {
            let mut cx = stage(cx, move |window, cx| {
                let body = div().id("inside").test_support().size_full();
                around(body.into_any_element(), held, window, cx)
            });
            cx.update(|w, _| {
                let inside = w.viewport_size().width - outside(held);
                assert_eq!(w.find("inside").bounds().size.width, inside, "{held:?}");
            });
        }
    }
}
