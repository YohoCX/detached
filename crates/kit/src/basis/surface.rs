//! Surfaces and the lines things stand in.

use gpui_kit::{App, BoxShadow, Div, Hsla, Styled, div, point, px};

use crate::theme::{Colors, colors};
use crate::tokens::{radius, space};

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
        .bg(colors(cx).sheet)
        .rounded(radius::LG)
        .overflow_hidden()
}

/// A card on a sheet.
pub fn raised(cx: &App) -> Div {
    column()
        .p(space::MD)
        .bg(colors(cx).raised)
        .rounded(radius::MD)
}

/// A menu, a tip or a sheet that floats over everything.
pub fn panel(cx: &App) -> Div {
    let c = colors(cx);
    // Black shows less on a dark sheet.
    let depth = if c.sheet.l < 0.5 { 1. } else { 0.4 };
    let shadow = |y, blur, alpha: f32| BoxShadow {
        color: gpui_kit::black().opacity(alpha * depth),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    };
    column()
        .gap_0()
        .bg(c.raised)
        .border_1()
        .border_color(c.line())
        .rounded(radius::MD)
        .shadow(vec![shadow(12., 32., 0.35), shadow(2., 6., 0.2)])
}

pub fn divider(cx: &App) -> Div {
    div().h(px(1.)).w_full().flex_none().bg(colors(cx).line())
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
