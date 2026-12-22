//! Surfaces and the lines things stand in.

use gpui_kit::{
    App, Background, BoxShadow, Div, Hsla, Styled, div, linear_color_stop, linear_gradient, point,
    px,
};

use crate::theme::{Colors, colors};
use crate::tokens::{HAIR, radius, space};

/// Things side by side, centered on one line.
pub fn row() -> Div {
    div().flex().items_center().min_w_0().gap(space::SM)
}

pub fn column() -> Div {
    div().flex().flex_col().min_w_0().gap(space::SM)
}

/// What a page or a tool stands on.
pub fn surface(cx: &App) -> Div {
    column()
        .gap_0()
        .border(HAIR)
        .border_color(colors(cx).ink.opacity(0.1))
        .bg(colors(cx).sheet)
        .rounded(radius::LG)
        .overflow_hidden()
}

/// The thin line around a control or a card.
pub(crate) fn edged<S: Styled>(place: S, c: Colors) -> S {
    place.border(HAIR).border_color(c.line())
}

/// `color` as the light falls on it: brighter at the top.
pub(crate) fn lit(color: Hsla, by: f32) -> Background {
    let at = |l: f32| Hsla {
        l: (color.l + l).clamp(0., 1.),
        ..color
    };
    linear_gradient(
        180.,
        linear_color_stop(at(by), 0.),
        linear_color_stop(at(-by), 1.),
    )
}

pub(crate) fn shade(color: Hsla, y: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }
}

/// The edge that catches the light, inside the top of what is raised.
pub(crate) fn glint(strength: f32) -> BoxShadow {
    BoxShadow {
        inset: true,
        ..shade(gpui_kit::white().opacity(strength), 1., 0.)
    }
}

/// Room for the edge that comes when a thing is picked, so its words do not move.
pub(crate) fn edgeless<S: Styled>(place: S) -> S {
    place
        .border(HAIR)
        .border_color(gpui_kit::transparent_black())
}

/// What stands `high` px above its place: its own light, a thin edge, a shadow under it.
pub(crate) fn lifted<S: Styled>(place: S, color: Hsla, high: f32, c: Colors) -> S {
    let dark = c.dark();
    let (near, far, top) = if dark {
        (0.5, 0.35, 0.07)
    } else {
        (0.08, 0.07, 0.9)
    };
    edged(place, c)
        .bg(lit(color, if dark { 0.012 } else { 0.006 }))
        .shadow(vec![
            shade(gpui_kit::black().opacity(near), 1., 2.),
            shade(gpui_kit::black().opacity(far), high, high * 2.5),
            glint(top),
        ])
}

/// What is pressed most, filled with a strong color; it needs no edge.
pub(crate) fn glossy<S: Styled>(place: S, color: Hsla, c: Colors) -> S {
    let under = if c.dark() { 0.4 } else { 0.16 };
    place.bg(lit(color, 0.035)).shadow(vec![
        shade(gpui_kit::black().opacity(under), 1., 2.),
        glint(0.18),
    ])
}

/// A well in its place: what is typed into, code, the track of a switch.
pub(crate) fn sunk<S: Styled>(place: S, c: Colors) -> S {
    let deep = if c.dark() { 0.6 } else { 0.07 };
    edged(place, c).bg(c.well()).shadow(vec![BoxShadow {
        inset: true,
        ..shade(gpui_kit::black().opacity(deep), 1., 3.)
    }])
}

/// A card on a sheet.
pub fn raised(cx: &App) -> Div {
    let c = colors(cx);
    lifted(column(), c.raised, 4., c)
        .p(space::MD)
        .rounded(radius::MD)
}

/// A menu, a tip or a sheet that floats over everything.
pub fn panel(cx: &App) -> Div {
    let c = colors(cx);
    // Closer to the light than a card.
    let mut near = c.raised;
    near.l = (near.l + 0.015).min(1.);
    lifted(column(), near, 14., c).gap_0().rounded(radius::MD)
}

pub fn divider(cx: &App) -> Div {
    div()
        .w_full()
        .flex_none()
        // Not as thin as its line, or the height could round to nothing.
        .h(px(1.))
        .border_t(HAIR)
        .border_color(colors(cx).line())
}

/// What a row stands on, which tells its color under the pointer and when it is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Ground,
    Sheet,
    Raised,
}

impl On {
    pub fn pointed(self, c: Colors) -> Hsla {
        match self {
            On::Ground | On::Sheet => c.raised,
            On::Raised => c.fill,
        }
    }

    pub fn picked(self, c: Colors) -> Hsla {
        match self {
            On::Ground => c.picked,
            On::Sheet | On::Raised => c.fill,
        }
    }
}
