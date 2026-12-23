//! The lines a program wrote, in the letters of code. Long ones scroll sideways.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Div, ElementId, IntoElement, ListHorizontalSizingBehavior, ParentElement, Styled,
    UniformListScrollHandle, Window, uniform_list,
};

use crate::basis::column;
use crate::theme::{colors, theme};
use crate::tokens::{height, radius, space, text as size};

/// `count` lines, each drawn by `line` as high as `height::line`; the place is as wide as the line
/// `widest`. It fills what it stands in.
pub fn log<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    (count, widest): (usize, usize),
    scroll: &UniformListScrollHandle,
    line: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
    cx: &App,
) -> Div {
    let c = colors(cx);
    let lines = uniform_list(id, count, move |range, window, cx| {
        range.map(|n| line(n, window, cx)).collect::<Vec<_>>()
    })
    .track_scroll(scroll)
    .with_width_from_item(Some(widest))
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .test_support()
    .flex_1()
    .min_h_0();
    column()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap_0()
        .p(space::SM)
        .rounded(radius::ROW)
        .bg(c.code)
        .text_color(c.t1)
        .font_family(theme(cx).mono.clone())
        .text_size(size::code())
        .line_height(height::line())
        .whitespace_nowrap()
        .overflow_hidden()
        .child(lines)
}
