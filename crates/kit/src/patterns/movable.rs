//! Rows a person puts in another order by hand.

use gpui_kit::{
    App, AppContext, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use crate::basis::{panel, small};
use crate::theme::colors;
use crate::tokens::{space, width};

/// A row on its way to another place.
#[derive(Clone)]
struct Carried<T> {
    what: T,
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

/// `row` as the one at `at` in its list, which can be dragged to the place of another. `on_drop`
/// gets the one that comes to stand here; it comes after this row from above and before it from
/// below, as the line says.
pub fn movable<T: Clone + 'static>(
    id: impl Into<ElementId>,
    at: usize,
    (what, title): (T, SharedString),
    row: impl IntoElement,
    on_drop: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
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
            match row.from.cmp(&at) {
                std::cmp::Ordering::Less => s.border_b_1(),
                std::cmp::Ordering::Equal => s,
                std::cmp::Ordering::Greater => s.border_t_1(),
            }
        })
        .on_drop(move |row: &Carried<T>, window, cx| {
            if row.from != at {
                on_drop(&row.what, window, cx);
            }
        })
        .child(row)
}
