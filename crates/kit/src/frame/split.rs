use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, DragMoveEvent, ElementId, Empty, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, RenderOnce, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use crate::theme::colors;
use crate::tokens::{GRIP, HAIR, RING, space};

/// The split whose edge is being dragged.
#[derive(Clone)]
struct Edge(ElementId);

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

type Resize = Rc<dyn Fn(Pixels, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Split {
    id: ElementId,
    main: AnyElement,
    side: AnyElement,
    size: Pixels,
    least: (Pixels, Pixels),
    below: bool,
    first: bool,
    on_resize: Resize,
}

/// `side` on the right is `size` wide, `main` takes the rest; the line between them is dragged. The
/// one who shows it keeps the size.
pub fn split(
    id: impl Into<ElementId>,
    size: Pixels,
    main: impl IntoElement,
    side: impl IntoElement,
    on_resize: impl Fn(Pixels, &mut Window, &mut App) + 'static,
) -> Split {
    Split {
        id: id.into(),
        main: main.into_any_element(),
        side: side.into_any_element(),
        size,
        least: (Pixels::ZERO, Pixels::ZERO),
        below: false,
        first: false,
        on_resize: Rc::new(on_resize),
    }
}

impl Split {
    /// `side` stands under `main`, and `size` is its height.
    pub fn below(mut self) -> Self {
        self.below = true;
        self
    }

    /// `side` stands at the left of `main`.
    pub fn first(mut self) -> Self {
        self.first = true;
        self
    }

    /// What is always left to each.
    pub fn least(mut self, main: Pixels, side: Pixels) -> Self {
        self.least = (main, side);
        self
    }
}

impl RenderOnce for Split {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let (id, below, least, resize) = (self.id.clone(), self.below, self.least, self.on_resize);
        let first = self.first;
        let line = div()
            .rounded_full()
            .group_hover("grip", |s| s.bg(c.t3))
            .map(|d| match below {
                true => d.w(GRIP).h(RING),
                false => d.w(RING).h(GRIP),
            });
        let half = -space::SM / 2. - HAIR;
        let grip = div()
            .id("grip")
            .test_support()
            .group("grip")
            .absolute()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .map(|d| match below {
                true => (d.w_full().h(space::SM).top(half)).cursor_row_resize(),
                false => (d.h_full().w(space::SM))
                    .map(|d| if first { d.right(half) } else { d.left(half) })
                    .cursor_col_resize(),
            })
            .on_drag(Edge(id.clone()), |edge, _, _, cx| cx.new(|_| edge.clone()))
            .child(line);
        let part = || div().flex().flex_col().min_w_0().min_h_0();
        div()
            .id(self.id)
            .test_support()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .when(below, |d| d.flex_col())
            .when(first, |d| d.flex_row_reverse())
            .on_drag_move(move |e: &DragMoveEvent<Edge>, window, cx| {
                if e.drag(cx).0 != id {
                    return;
                }
                let (whole, at) = match below {
                    true => (e.bounds.size.height, e.bounds.bottom() - e.event.position.y),
                    false if first => (e.bounds.size.width, e.event.position.x - e.bounds.left()),
                    false => (e.bounds.size.width, e.bounds.right() - e.event.position.x),
                };
                let most = (whole - least.0).max(least.1);
                resize(at.clamp(least.1, most), window, cx);
            })
            .child(
                part()
                    .flex_1()
                    .map(|d| match below {
                        true => d.min_h(least.0),
                        false => d.min_w(least.0),
                    })
                    .child(self.main),
            )
            .child(
                part()
                    .relative()
                    .flex_none()
                    .border_color(c.line)
                    .map(|d| match below {
                        true => d.h(self.size).min_h(least.1).border_t(HAIR),
                        false => (d.w(self.size).min_w(least.1)).map(|d| {
                            if first {
                                d.border_r(HAIR)
                            } else {
                                d.border_l(HAIR)
                            }
                        }),
                    })
                    .child(self.side)
                    .child(grip),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, point, px};

    use super::*;
    use crate::stage::stage;

    #[gpui_kit::test]
    fn the_edge_goes_with_the_pointer_and_stops_at_the_least(cx: &mut TestAppContext) {
        let size = Rc::new(Cell::new(px(200.)));
        let kept = size.clone();
        let mut cx = stage(cx, move |_, _| {
            let to = kept.clone();
            div().w(px(800.)).h(px(300.)).child(
                split("split", kept.get(), div(), div(), move |s, window, _| {
                    to.set(s);
                    window.refresh();
                })
                .least(px(300.), px(100.)),
            )
        });
        cx.update(|w, cx| {
            let mut drag = |by: f32| {
                let from = w.find("grip").bounds().center();
                w.drag(from, point(from.x + px(by), from.y), cx);
                w.render_frame(cx);
                size.get()
            };
            assert_eq!(drag(-50.), px(250.));
            assert_eq!(drag(400.), px(100.));
            assert_eq!(drag(-700.), px(500.));
        });
    }

    #[gpui_kit::test]
    fn a_first_side_stands_at_the_left_and_grows_to_the_right(cx: &mut TestAppContext) {
        let size = Rc::new(Cell::new(px(200.)));
        let kept = size.clone();
        let mut cx = stage(cx, move |_, _| {
            let to = kept.clone();
            div().w(px(800.)).h(px(300.)).child(
                split("split", kept.get(), div(), div(), move |s, window, _| {
                    to.set(s);
                    window.refresh();
                })
                .first()
                .least(px(300.), px(100.)),
            )
        });
        cx.update(|w, cx| {
            let (whole, from) = (w.find("split").bounds(), w.find("grip").bounds().center());
            assert!(from.x < whole.center().x);
            w.drag(from, point(from.x + px(50.), from.y), cx);
        });
        assert_eq!(size.get(), px(250.));
    }
}
