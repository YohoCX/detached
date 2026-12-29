//! Rows and tabs a person puts in another order by hand.

use std::cmp::Ordering;

use gpui_kit::{
    App, AppContext, Axis, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
};

use crate::basis::{panel, small};
use crate::theme::colors;
use crate::tokens::{space, width};

/// A row on its way to another place.
#[derive(Clone)]
pub struct Carried<T> {
    pub what: T,
    from: usize,
    title: SharedString,
}

impl<T: 'static> Render for Carried<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx)
            .px(space::MD)
            .py(space::XS)
            .max_w(width::menu_most())
            .child(small(self.title.clone()))
    }
}

/// `row` as the one at `at` in its list along `axis`, which can be dragged to the place of another.
/// `on_drop` gets the one that comes to stand here; it comes after this row from before it and
/// before it from after it, as the line says.
pub fn movable<T: Clone + 'static>(
    id: impl Into<ElementId>,
    axis: Axis,
    at: usize,
    (what, title): (T, SharedString),
    row: impl IntoElement,
    on_drop: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let carried = Carried {
        what,
        from: at,
        title,
    };
    div()
        .id(id)
        .on_drag(carried, |row, _, _, cx| cx.new(|_| row.clone()))
        .drag_over::<Carried<T>>(move |s, row, _, cx| {
            let s = s.border_color(colors(cx).run);
            match (axis, row.from.cmp(&at)) {
                (_, Ordering::Equal) => s,
                (Axis::Vertical, Ordering::Less) => s.border_b_1(),
                (Axis::Vertical, Ordering::Greater) => s.border_t_1(),
                (Axis::Horizontal, Ordering::Less) => s.border_r_1(),
                (Axis::Horizontal, Ordering::Greater) => s.border_l_1(),
            }
        })
        .on_drop(move |row: &Carried<T>, window, cx| {
            if row.from != at {
                on_drop(&row.what, window, cx);
            }
        })
        .child(row)
}
