//! Surfaces and the lines things stand in.

use gpui_kit::{App, BoxShadow, Div, Hsla, Pixels, Styled, black, div, point, px};

use crate::theme::{Colors, colors};
use crate::tokens::{HAIR, height, radius, space};

/// Things side by side, centered on one line.
pub fn row() -> Div {
    div().flex().items_center().min_w_0().gap(space::SM)
}

pub fn column() -> Div {
    div().flex().flex_col().min_w_0().gap(space::SM)
}

/// What a page or a tool stands on.
pub fn surface(cx: &App) -> Div {
    let c = colors(cx);
    edged(column(), c.line)
        .gap_0()
        .bg(c.pane)
        .rounded(radius::PANE)
        .overflow_hidden()
}

/// The thin line around a control or a card.
pub(crate) fn edged<S: Styled>(place: S, color: Hsla) -> S {
    place.border(HAIR).border_color(color)
}

pub(crate) fn shade(color: Hsla, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

/// A card on a page.
pub fn raised(cx: &App) -> Div {
    let c = colors(cx);
    edged(column(), c.line)
        .bg(c.card)
        .px(space::LG)
        .py(space::CARD)
        .rounded(radius::CARD)
}

/// A menu, a tip or a sheet that floats over everything.
pub fn panel(cx: &App) -> Div {
    let c = colors(cx);
    let (far, near) = if c.dark() { (0.7, 0.5) } else { (0.3, 0.14) };
    edged(column(), c.ring)
        .gap_0()
        .bg(c.popover)
        .rounded(radius::POPOVER)
        .shadow(vec![
            shade(black().opacity(far), 24., 24., -12.),
            shade(black().opacity(near), 4., 6., -4.),
        ])
}

pub fn divider(cx: &App) -> Div {
    div().w_full().flex_none().h(HAIR).bg(colors(cx).line)
}

/// What a row stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    /// The menu on the left.
    Ground,
    Sheet,
    /// A popover.
    Raised,
}

impl On {
    pub fn height(self) -> Pixels {
        match self {
            On::Sheet => height::row(),
            On::Ground | On::Raised => height::menu_row(),
        }
    }
}

/// A row's fill, at rest and under the pointer.
pub(crate) fn fills(picked: bool, c: Colors) -> (Option<Hsla>, Hsla) {
    match picked {
        true => (Some(c.sel), c.sel),
        false => (None, c.hov),
    }
}
