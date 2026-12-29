use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, DefiniteLength, DragMoveEvent, ElementId, Empty,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render,
    RenderOnce, Role, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder,
};

use crate::basis::{focus_of, ring};
use crate::controls::{Shared, item, menu};
use crate::theme::colors;
use crate::tokens::{GRIP, HAIR, RING, part, radius, space};

/// The split whose edge is being dragged, and how it was drawn when that began.
#[derive(Clone)]
struct Edge(ElementId, Drawn);

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

type Resize = Rc<dyn Fn(Option<f32>, &mut Window, &mut App)>;
type Fold = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Split {
    id: ElementId,
    main: AnyElement,
    side: AnyElement,
    size: DefiniteLength,
    below: bool,
    first: bool,
    closed: bool,
    alone: bool,
    bare: bool,
    on_resize: Resize,
    on_fold: Option<Fold>,
}

/// `side` on the right is `size` wide, `main` takes the rest; the line between them is dragged.
/// `on_resize` gets the part of the whole that `side` takes, or none for the size it had at first;
/// the one who shows it keeps that.
pub fn split(
    id: impl Into<ElementId>,
    size: impl Into<DefiniteLength>,
    main: impl IntoElement,
    side: impl IntoElement,
    on_resize: impl Fn(Option<f32>, &mut Window, &mut App) + 'static,
) -> Split {
    Split {
        id: id.into(),
        main: main.into_any_element(),
        side: side.into_any_element(),
        size: size.into(),
        below: false,
        first: false,
        closed: false,
        alone: false,
        bare: false,
        on_resize: Rc::new(on_resize),
        on_fold: None,
    }
}

/// `side` with no `main`: one of a row, `size` wide, whose right edge is dragged. There is no whole:
/// `on_resize` gets pixels.
pub fn stretch(
    id: impl Into<ElementId>,
    size: Pixels,
    side: impl IntoElement,
    on_resize: impl Fn(Option<f32>, &mut Window, &mut App) + 'static,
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

    /// No line between the parts until the pointer is there.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// `side` folds away when it is dragged well past its least.
    pub fn folds(mut self, fold: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_fold = Some(Rc::new(fold));
        self
    }

    fn least(&self) -> Pixels {
        if self.below { part::LOW } else { part::least() }
    }

    /// The line one drags, or moves by the arrow keys.
    /// `drawn` has the bounds of the whole and of `side`.
    fn grip(&self, drawn: Drawn, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let c = colors(cx);
        let (below, first, alone) = (self.below, self.first, self.alone);
        let (least, edge) = (self.least(), Edge(self.id.clone(), Drawn::default()));
        let line = div()
            .rounded_full()
            .group_hover("grip", |s| s.bg(c.t3))
            .map(|d| match below {
                true => d.w(GRIP).h(RING),
                false => d.w(RING).h(GRIP),
            });
        // Past the line between the parts, which one alone has not.
        let line_at = if alone || self.bare {
            Pixels::ZERO
        } else {
            HAIR
        };
        let half = -space::SM / 2. - line_at;
        let (by_key, by_click, by_menu) = (
            self.on_resize.clone(),
            self.on_resize.clone(),
            self.on_resize.clone(),
        );
        let make = move |_: &mut App| {
            let resize = by_menu.clone();
            let reset = item("reset", "Reset the size");
            menu().item(reset.on_click(move |window, cx| resize(None, window, cx)))
        };
        let menu = Shared::of((self.id.clone(), "menu").into(), Rc::new(make), window, cx);
        let shown = menu.drawn(window, cx);
        let fold = self.on_fold.clone();
        let focus = focus_of(&self.id, window, cx);
        let at_start = drawn.clone();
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
            .on_drag(edge, move |edge, _, _, cx| {
                edge.1.set(at_start.get());
                cx.new(|_| edge.clone())
            })
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let by = match (e.keystroke.key.as_str(), below, first) {
                    ("up", true, _) | ("left", false, false) | ("right", false, true) => space::SM,
                    ("down", true, _) | ("right", false, false) | ("left", false, true) => {
                        -space::SM
                    }
                    ("home" | "enter", ..) => {
                        cx.stop_propagation();
                        return by_key(None, window, cx);
                    }
                    _ => return,
                };
                cx.stop_propagation();
                let (whole, size) = drawn.get();
                match &fold {
                    Some(fold) if by < Pixels::ZERO && size <= least => fold(window, cx),
                    _ => {
                        let to = (size + by).max(least);
                        by_key(
                            Some(if alone { to.as_f32() } else { to / whole }),
                            window,
                            cx,
                        );
                    }
                }
            })
            .on_click(move |e, window, cx| {
                if e.click_count() > 1 {
                    by_click(None, window, cx);
                }
            })
            .on_mouse_down(MouseButton::Right, move |e, window, cx| {
                cx.stop_propagation();
                menu.at(e.position, window, cx);
            })
            .children(shown)
            .child(line)
    }
}

/// How long the whole and `side` were when they were drawn last.
type Drawn = Rc<Cell<(Pixels, Pixels)>>;

/// Writes the length of what it stands in with `set`.
fn measure(below: bool, set: impl Fn(Pixels) + 'static) -> impl IntoElement {
    let measured = move |b: Bounds<Pixels>, _: &mut Window, _: &mut App| {
        set(if below { b.size.height } else { b.size.width });
    };
    canvas(measured, |_, _, _, _| {}).absolute().inset_0()
}

impl RenderOnce for Split {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = (self.id.clone(), "drawn");
        let drawn = window.use_keyed_state(ElementId::from(key), cx, |_, _| Drawn::default());
        let drawn = drawn.read(cx).clone();
        let grip = (!self.closed).then(|| self.grip(drawn.clone(), window, cx));
        let c = colors(cx);
        let least = self.least();
        let (id, below, resize, fold) = (self.id.clone(), self.below, self.on_resize, self.on_fold);
        let (first, alone, bare) = (self.first, self.alone, self.bare);
        let part = || div().flex().flex_col().min_w_0().min_h_0();
        let whole = div().id(self.id).test_support().relative().on_drag_move(
            move |e: &DragMoveEvent<Edge>, window, cx| {
                let Edge(of, start) = e.drag(cx);
                if *of != id {
                    return;
                }
                let (whole_was, side_was) = start.get();
                let (whole, at) = match below {
                    true => (e.bounds.size.height, e.bounds.bottom() - e.event.position.y),
                    false if first => (e.bounds.size.width, e.event.position.x - e.bounds.left()),
                    false => (e.bounds.size.width, e.bounds.right() - e.event.position.x),
                };
                if let Some(fold) = fold.as_ref().filter(|_| at < least / 2.) {
                    cx.stop_active_drag(window);
                    // On the way here it went down to its least.
                    let was = match alone {
                        true => side_was.as_f32(),
                        false => side_was / whole_was,
                    };
                    resize(Some(was), window, cx);
                    return fold(window, cx);
                }
                let to = match alone {
                    true => at.max(least).as_f32(),
                    false => at.clamp(least, (whole - least).max(least)) / whole,
                };
                resize(Some(to), window, cx);
            },
        );
        let (of_whole, of_side) = (drawn.clone(), drawn);
        let line = if alone || bare { Pixels::ZERO } else { HAIR };
        let side_size = measure(below, move |size| {
            of_side.set((of_side.get().0, size + line));
        });
        if alone {
            return whole
                .flex_none()
                .w(self.size)
                .h_full()
                .child(side_size)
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
            .child(measure(below, move |size| {
                of_whole.set((size, of_whole.get().1))
            }))
            .child(
                part()
                    .flex_1()
                    .map(|d| match below {
                        true => d.min_h(least),
                        false => d.min_w(least),
                    })
                    .child(self.main),
            )
            .children((!self.closed).then(|| {
                part()
                    .relative()
                    .flex_initial()
                    .border_color(c.line)
                    .map(|d| match below {
                        true => d
                            .h(self.size)
                            .min_h(least)
                            .when(!bare, |d| d.border_t(HAIR)),
                        false => d.w(self.size).min_w(least).when(!bare, |d| match first {
                            true => d.border_r(HAIR),
                            false => d.border_l(HAIR),
                        }),
                    })
                    .child(side_size)
                    .child(self.side)
                    .children(grip)
            }))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, point, px, relative};

    use super::*;
    use crate::controls::context_menu;
    use crate::stage::{settle, stage};

    /// What the line was dragged to; `folded` once it is put away.
    #[derive(Default)]
    struct Kept {
        to: Cell<Option<f32>>,
        folded: Cell<bool>,
    }

    fn shown(
        cx: &mut TestAppContext,
        make: impl Fn(Split) -> Split + 'static,
    ) -> (VisualTestContext, Rc<Kept>) {
        let kept = Rc::new(Kept::default());
        let of = kept.clone();
        let cx = stage(cx, move |_, _| {
            let (to, fold) = (of.clone(), of.clone());
            let size = of.to.get().map_or(px(200.).into(), relative);
            let main = div().id("main").test_support().size_full();
            let side = div().id("side").test_support().size_full();
            let all = split("split", size, main, side, move |size, window, _| {
                to.to.set(size);
                window.refresh();
            });
            let all = make(all).folds(move |_, _| fold.folded.set(true));
            div().w(px(800.)).h(px(400.)).child(all)
        });
        (cx, kept)
    }

    fn drag(cx: &mut VisualTestContext, by: (f32, f32)) {
        cx.update(|w, cx| {
            let from = w.find("grip").bounds().center();
            w.drag(from, point(from.x + px(by.0), from.y + px(by.1)), cx);
            w.render_frame(cx);
        });
    }

    #[gpui_kit::test]
    fn the_edge_goes_with_the_pointer_to_the_least_and_past_it_the_side_folds(
        cx: &mut TestAppContext,
    ) {
        type Make = fn(Split) -> Split;
        // How it stands, where its side grows to, the length of the whole and the least.
        let least = part::least().as_f32();
        let all: [(Make, (f32, f32), f32, f32); 3] = [
            (|s| s, (-1., 0.), 800., least),
            (|s| s.first(), (1., 0.), 800., least),
            (|s| s.below(), (0., -1.), 400., part::LOW.as_f32()),
        ];
        for (make, (x, y), whole, least) in all {
            let mut cx = cx.new_app();
            let (mut cx, kept) = shown(&mut cx, make);
            // Where to, and where it then stands.
            for (to, then) in [(240., 240.), (least - 20., least), (whole, whole - least)] {
                let by = cx.update(|w, _| {
                    let side = w.find("side").bounds().size;
                    to - if y == 0. { side.width } else { side.height }.as_f32()
                });
                drag(&mut cx, (x * by, y * by));
                let to = kept.to.get().unwrap() * whole;
                assert!((to - then).abs() < 2., "{to} is not {then}");
            }
            drag(&mut cx, (x * -(whole - 10.), y * -(whole - 10.)));
            assert!(kept.folded.get());
        }
    }

    #[gpui_kit::test]
    fn a_side_that_folds_keeps_the_size_it_had(cx: &mut TestAppContext) {
        let (mut cx, kept) = shown(cx, |s| s);
        drag(&mut cx, (-100., 0.));
        let had = kept.to.get().unwrap();
        let from = cx.update(|w, _| w.find("grip").bounds().center());
        cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
        for by in [20., 200., 290.] {
            let to = point(from.x + px(by), from.y);
            cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
        }
        assert!(kept.folded.get());
        assert!((kept.to.get().unwrap() - had).abs() < 0.005);
    }

    #[gpui_kit::test]
    fn the_size_goes_with_the_whole(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            let side = div().id("side").test_support().size_full();
            div()
                .size_full()
                .child(split("split", relative(0.25), div(), side, |_, _, _| {}))
        });
        for (window, side) in [(2000., 500.), (1000., 250.), (400., part::least().as_f32())] {
            cx.simulate_resize(gpui_kit::size(px(window), px(400.)));
            cx.update(|w, cx| {
                w.render_frame(cx);
                let at = w.find("side").bounds().size.width;
                assert!((at.as_f32() - side).abs() <= 1., "{at} of {window}");
            });
        }
    }

    #[gpui_kit::test]
    fn one_of_a_row_is_stretched_by_its_right_edge(cx: &mut TestAppContext) {
        let size = Rc::new(Cell::new(px(200.)));
        let kept = size.clone();
        let mut cx = stage(cx, move |_, _| {
            let to = kept.clone();
            let second = stretch("second", kept.get(), div(), move |s, window, _| {
                to.set(s.map_or(px(200.), px));
                window.refresh();
            });
            div()
                .flex()
                .w(px(600.))
                .h(px(300.))
                .child(div().flex_none().w(px(150.)))
                .child(second)
        });
        for (by, then) in [(500., px(700.)), (-450., px(250.)), (-200., part::least())] {
            drag(&mut cx, (by, 0.));
            assert_eq!(size.get(), then);
        }
    }

    #[gpui_kit::test]
    fn a_menu_opened_in_the_main_part_stays_when_the_side_comes(cx: &mut TestAppContext) {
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
    fn the_keyboard_moves_the_edge_and_a_double_click_brings_the_first_size(
        cx: &mut TestAppContext,
    ) {
        let (mut cx, kept) = shown(cx, |s| s);
        let width = |cx: &mut VisualTestContext| {
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.find("side").bounds().size.width.as_f32()
            })
        };
        let first = width(&mut cx);
        cx.update(|w, cx| w.click("grip", cx));
        for (key, then) in [("left", 8.), ("left", 16.), ("right", 8.), ("home", 0.)] {
            cx.simulate_keystrokes(key);
            let by = width(&mut cx) - first;
            assert!((by - then).abs() <= 1., "{key}: {by}");
        }
        for _ in 0..30 {
            cx.simulate_keystrokes("right");
            width(&mut cx);
        }
        assert!(kept.folded.get(), "past its least it folds");
        cx.update(|w, cx| w.double_click("grip", cx));
        assert_eq!(kept.to.get(), None);
    }
}
