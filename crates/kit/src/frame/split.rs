use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, DragMoveEvent, ElementId, Empty, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, RenderOnce, Role,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use crate::basis::{focus_of, ring};
use crate::controls::{Shared, item, menu};
use crate::theme::colors;
use crate::tokens::{GRIP, HAIR, RING, radius, space};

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
    usual: Option<Pixels>,
    least: (Pixels, Pixels),
    main_most: Option<Pixels>,
    below: bool,
    first: bool,
    closed: bool,
    alone: bool,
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
        usual: None,
        least: (Pixels::ZERO, Pixels::ZERO),
        main_most: None,
        below: false,
        first: false,
        closed: false,
        alone: false,
        on_resize: Rc::new(on_resize),
    }
}

/// `side` with no `main`: one of a row, `size` wide, whose right edge is dragged.
pub fn stretch(
    id: impl Into<ElementId>,
    size: Pixels,
    side: impl IntoElement,
    on_resize: impl Fn(Pixels, &mut Window, &mut App) + 'static,
) -> Split {
    Split {
        alone: true,
        ..split(id, size, Empty, side, on_resize).first()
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

    /// Without `side`: `main` keeps what it had open, such as a menu, when `side` comes or goes.
    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    /// What is always left to each.
    pub fn least(mut self, main: Pixels, side: Pixels) -> Self {
        self.least = (main, side);
        self
    }

    /// The most `main` takes before `side` gets the rest.
    pub fn main_most(mut self, most: Pixels) -> Self {
        self.main_most = Some(most);
        self
    }

    /// The size a double click, Home and the line's menu bring back.
    pub fn usual(mut self, size: Pixels) -> Self {
        self.usual = Some(size);
        self
    }

    /// The line one drags, or moves by the arrow keys.
    fn grip(&self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let c = colors(cx);
        let (below, first, size, usual) = (self.below, self.first, self.size, self.usual);
        let (least, edge) = (self.least.1, Edge(self.id.clone()));
        let line = div()
            .rounded_full()
            .group_hover("grip", |s| s.bg(c.t3))
            .map(|d| match below {
                true => d.w(GRIP).h(RING),
                false => d.w(RING).h(GRIP),
            });
        // Past the line between the parts, which one alone has not.
        let half = -space::SM / 2. - if self.alone { Pixels::ZERO } else { HAIR };
        let (by_key, by_click, by_menu) = (
            self.on_resize.clone(),
            self.on_resize.clone(),
            self.on_resize.clone(),
        );
        let menu = usual.map(|usual| {
            let make = move |_: &mut App| {
                let resize = by_menu.clone();
                let reset = item("reset", "Reset the size");
                menu().item(reset.on_click(move |window, cx| resize(usual, window, cx)))
            };
            Shared::of((self.id.clone(), "menu").into(), Rc::new(make), window, cx)
        });
        let focus = focus_of(&self.id, window, cx);
        div()
            .id("grip")
            .test_support()
            .role(Role::Splitter)
            .aria_label("Size")
            .track_focus(&focus)
            .tab_index(0)
            .group("grip")
            .absolute()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .map(|d| match below {
                true => (d.w_full().h(space::SM).top(half)).cursor_row_resize(),
                false => (d.h_full().top_0().w(space::SM))
                    .map(|d| if first { d.right(half) } else { d.left(half) })
                    .cursor_col_resize(),
            })
            .children(ring(&focus, radius::JOINT, window, cx))
            .on_drag(edge, |edge, _, _, cx| cx.new(|_| edge.clone()))
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let to = match (e.keystroke.key.as_str(), below, first) {
                    ("up", true, _) | ("left", false, false) | ("right", false, true) => {
                        size + space::SM
                    }
                    ("down", true, _) | ("right", false, false) | ("left", false, true) => {
                        size - space::SM
                    }
                    ("home" | "enter", ..) => usual.unwrap_or(size),
                    _ => return,
                };
                cx.stop_propagation();
                by_key(to.max(least), window, cx);
            })
            .when_some(usual, |d, usual| {
                d.on_click(move |e, window, cx| {
                    if e.click_count() > 1 {
                        by_click(usual, window, cx);
                    }
                })
            })
            .when_some(menu, |d, menu| {
                let drawn = menu.drawn(window, cx);
                d.on_mouse_down(MouseButton::Right, move |e, window, cx| {
                    cx.stop_propagation();
                    menu.at(e.position, window, cx);
                })
                .children(drawn)
            })
            .child(line)
    }
}

impl RenderOnce for Split {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let grip = (!self.closed).then(|| self.grip(window, cx));
        let c = colors(cx);
        let (id, below, least, main_most, resize) = (
            self.id.clone(),
            self.below,
            self.least,
            self.main_most,
            self.on_resize,
        );
        let (first, alone) = (self.first, self.alone);
        let part = || div().flex().flex_col().min_w_0().min_h_0();
        let whole = div().id(self.id).test_support().on_drag_move(
            move |e: &DragMoveEvent<Edge>, window, cx| {
                if e.drag(cx).0 != id {
                    return;
                }
                let (whole, at) = match below {
                    true => (e.bounds.size.height, e.bounds.bottom() - e.event.position.y),
                    false if first => (e.bounds.size.width, e.event.position.x - e.bounds.left()),
                    false => (e.bounds.size.width, e.bounds.right() - e.event.position.x),
                };
                let side_least = match main_most {
                    Some(most) => least.1.max(whole - most),
                    None => least.1,
                };
                let most = match alone {
                    true => Pixels::MAX,
                    false => (whole - least.0).max(side_least),
                };
                resize(at.clamp(side_least, most), window, cx);
            },
        );
        if alone {
            return whole
                .relative()
                .flex_none()
                .w(self.size)
                .h_full()
                .child(self.side)
                .children(grip);
        }
        whole
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .when(below, |d| d.flex_col())
            .when(first, |d| d.flex_row_reverse())
            .child(
                part()
                    .flex_1()
                    .map(|d| match below {
                        true => d.min_h(least.0),
                        false => d.min_w(least.0),
                    })
                    .child(self.main),
            )
            .children((!self.closed).then(|| {
                part()
                    .relative()
                    .flex_initial()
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
                    .children(grip)
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, point, px};

    use super::*;
    use crate::controls::context_menu;
    use crate::stage::{settle, stage};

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
    fn one_of_a_row_is_stretched_by_its_right_edge(cx: &mut TestAppContext) {
        let size = Rc::new(Cell::new(px(200.)));
        let kept = size.clone();
        let mut cx = stage(cx, move |_, _| {
            let to = kept.clone();
            let second = stretch("second", kept.get(), div(), move |s, window, _| {
                to.set(s);
                window.refresh();
            });
            div()
                .flex()
                .w(px(600.))
                .h(px(300.))
                .child(div().flex_none().w(px(150.)))
                .child(second.least(px(0.), px(120.)))
        });
        cx.update(|w, cx| {
            let mut drag = |by: f32| {
                let from = w.find("grip").bounds().center();
                w.drag(from, point(from.x + px(by), from.y), cx);
                w.render_frame(cx);
                size.get()
            };
            assert_eq!(drag(500.), px(700.));
            assert_eq!(drag(-450.), px(250.));
            assert_eq!(drag(-200.), px(120.));
        });
    }

    #[gpui_kit::test]
    fn a_menu_in_the_main_part_stays_open_when_the_side_comes(cx: &mut TestAppContext) {
        let open = Rc::new(Cell::new(false));
        let shown = open.clone();
        let mut cx = stage(cx, move |_, _| {
            let set = shown.clone();
            let line = div().id("line").test_support().size(px(40.));
            let line = context_menu("menu", line, move |_| {
                set.set(true);
                menu().item(item("copy", "Copy"))
            });
            let side = div().id("side").test_support().size(px(40.));
            split("split", px(200.), line, side, |_, _, _| {}).closed(!shown.get())
        });
        assert!(cx.update(|w, _| w.try_find("side").is_none()));
        cx.update(|w, cx| w.right_click("line", cx));
        settle(&mut cx);
        cx.update(|w, _| {
            assert!(w.try_find("side").is_some());
            assert!(w.try_find("copy").is_some());
        });
    }

    #[gpui_kit::test]
    fn the_keyboard_moves_the_edge_and_a_double_click_brings_the_usual_size(
        cx: &mut TestAppContext,
    ) {
        let size = Rc::new(Cell::new(px(200.)));
        let kept = size.clone();
        let mut cx = stage(cx, move |_, _| {
            let to = kept.clone();
            div().w(px(800.)).h(px(300.)).child(
                split("split", kept.get(), div(), div(), move |s, window, _| {
                    to.set(s);
                    window.refresh();
                })
                .least(px(300.), px(190.))
                .usual(px(240.)),
            )
        });
        cx.update(|w, cx| w.click("grip", cx));
        for (key, then) in [
            ("left", 208.),
            ("right", 200.),
            ("right", 192.),
            ("right", 190.),
        ] {
            cx.simulate_keystrokes(key);
            assert_eq!(size.get(), px(then), "{key}");
        }
        cx.simulate_keystrokes("home");
        assert_eq!(size.get(), px(240.));
        size.set(px(300.));
        cx.update(|w, cx| {
            w.refresh();
            w.render_frame(cx);
            w.double_click("grip", cx);
        });
        assert_eq!(size.get(), px(240.));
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

    #[gpui_kit::test]
    fn main_most_gives_the_side_what_main_cannot_use(cx: &mut TestAppContext) {
        let size = Rc::new(Cell::new(px(300.)));
        let kept = size.clone();
        let mut cx = stage(cx, move |_, _| {
            let to = kept.clone();
            div().w(px(800.)).h(px(300.)).child(
                split("split", kept.get(), div(), div(), move |s, window, _| {
                    to.set(s);
                    window.refresh();
                })
                .least(px(300.), px(100.))
                .main_most(px(500.)),
            )
        });
        cx.update(|w, cx| {
            let from = w.find("grip").bounds().center();
            w.drag(from, point(from.x + px(200.), from.y), cx);
        });
        assert_eq!(size.get(), px(300.));
    }
}
