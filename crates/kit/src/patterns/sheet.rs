//! A window over the page: a name, a body that scrolls, the acts at its foot.

use std::rc::Rc;

use gpui_kit::base::{Dialog, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Pixels, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, prelude::FluentBuilder,
};

use crate::basis::Icon;
use crate::basis::{divider, heading, hold_modal, panel, row, scroll};
use crate::controls::{Button, button, icon_button};
use crate::theme::{colors, theme, within};
use crate::tokens::{height, sheet as width, space};

pub(super) type Close = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Sheet {
    id: ElementId,
    face: Face,
    first: Option<FocusHandle>,
}

/// The sheet without the page under it.
#[derive(IntoElement)]
pub(crate) struct Face {
    name: SharedString,
    width: Pixels,
    beside: Option<AnyElement>,
    body: Vec<AnyElement>,
    whole: bool,
    acts: Vec<Button>,
    close: Close,
}

/// `close` is for Esc, the × and a click beside the sheet. The one who shows it takes it away.
pub fn sheet(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Sheet {
    Sheet {
        id: id.into(),
        face: Face {
            name: name.into(),
            width: width::USUAL,
            beside: None,
            body: Vec::new(),
            whole: false,
            acts: Vec::new(),
            close: Rc::new(close),
        },
        first: None,
    }
}

impl Sheet {
    pub fn wide(mut self) -> Self {
        self.face.width = width::WIDE;
        self
    }

    /// Most of the window; its body has all the room and scrolls itself.
    pub fn whole(mut self) -> Self {
        (self.face.width, self.face.whole) = (width::WHOLE, true);
        self
    }

    /// After its name, before the ×.
    pub fn beside(mut self, beside: impl IntoElement) -> Self {
        self.face.beside = Some(beside.into_any_element());
        self
    }

    /// What has the keyboard when the sheet comes up.
    pub fn first(mut self, focus: &FocusHandle) -> Self {
        self.first = Some(focus.clone());
        self
    }

    /// The main act comes last.
    pub fn act(mut self, act: Button) -> Self {
        self.face.acts.push(act);
        self
    }

    pub(crate) fn face(self) -> Face {
        self.face
    }
}

impl ParentElement for Sheet {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.face.body.extend(elements);
    }
}

impl RenderOnce for Sheet {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = hold_modal(self.id.clone(), self.first, window, cx);
        let close = self.face.close.clone();
        stop_escape(
            Dialog::new(cx)
                .focus_handle(focus)
                .backdrop(veil(close.clone(), cx))
                .on_ok(enter)
                .request_close(move |_, window, cx| close(window, cx))
                .popup(
                    div()
                        .id(self.id)
                        .test_support()
                        .role(Role::Dialog)
                        .aria_label(self.face.name.clone())
                        .flex()
                        .flex_col()
                        .max_w_full()
                        .max_h_full()
                        .p(space::XL)
                        .child(within(theme(cx).colors.panel(), self.face)),
                ),
        )
    }
}

/// Keeps Escape handled by a modal from bubbling out to an outer screen such as Settings.
pub(super) fn stop_escape(el: impl IntoElement) -> impl IntoElement {
    div()
        .on_key_down(|e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" {
                cx.stop_propagation();
            }
        })
        .child(el)
}

/// `Dialog` takes Enter for its own; this gives it on to the button that has the keyboard.
fn enter(_: &ClickEvent, _: &mut Window, cx: &mut App) -> bool {
    cx.propagate();
    false
}

/// Dims the page and keeps the pointer off it. `Dialog` takes presses under its backdrop, which this
/// one covers, so it closes by itself.
pub(super) fn veil(close: Close, cx: &App) -> impl IntoElement + use<> {
    div()
        .size_full()
        .occlude()
        .bg(colors(cx).veil())
        .on_any_mouse_down(move |e, window, cx| {
            cx.stop_propagation();
            if e.button == MouseButton::Left {
                close(window, cx);
            }
        })
}

impl RenderOnce for Face {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let close = self.close;
        let head = row()
            .flex_none()
            .p(space::MD)
            .pl(space::LG)
            .child(div().flex_1().min_w_0().child(heading(self.name).whole()))
            .children(self.beside)
            .child(
                icon_button("close", Icon::Close, "Close")
                    .on_click(move |_, window, cx| close(window, cx)),
            );
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .px(space::LG)
            .pb(space::LG)
            .when(self.whole, |d| d.flex_1().min_h_0())
            .children(self.body);
        let body = match self.whole {
            true => body.into_any_element(),
            false => scroll("body", body).into_any_element(),
        };
        let foot = (!self.acts.is_empty()).then(|| {
            row()
                .flex_none()
                .justify_end()
                .p(space::MD)
                .children(self.acts)
        });
        panel(cx)
            .occlude()
            .w(self.width)
            .max_w_full()
            .min_h_0()
            .child(head)
            .when(self.whole, |d| d.h(window.viewport_size().height * 0.8))
            .child(body)
            .children(foot)
    }
}

/// A page floating over the window, with a dimmed backdrop, responsive bounds and its head.
#[derive(IntoElement)]
pub struct Over {
    id: ElementId,
    name: SharedString,
    first: Option<FocusHandle>,
    back: Option<Close>,
    as_page: Option<Close>,
    close: Close,
    body: Option<AnyElement>,
    fits: bool,
}

pub fn over(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Over {
    Over {
        id: id.into(),
        name: name.into(),
        first: None,
        back: None,
        as_page: None,
        close: Rc::new(close),
        body: None,
        fits: false,
    }
}

impl Over {
    pub fn first(mut self, focus: Option<FocusHandle>) -> Self {
        self.first = focus;
        self
    }

    pub fn back(mut self, back: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.back = Some(Rc::new(back));
        self
    }

    pub fn as_page(mut self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.as_page = Some(Rc::new(open));
        self
    }

    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    /// Only as tall as its body, which draws all it has and does not only what is in view.
    pub fn fits(mut self, fits: bool) -> Self {
        self.fits = fits;
        self
    }
}

impl RenderOnce for Over {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = hold_modal(self.id.clone(), self.first, window, cx);
        let close = self.close;
        let (bounds, full) = width::over(window.viewport_size());
        // It grows while its body loads and never shrinks under the pointer.
        let tallest = window.use_keyed_state((self.id.clone(), self.name.clone()), cx, |_, _| {
            width::OVER_LEAST
        });
        let least = (*tallest.read(cx)).min(bounds.height);
        let fits = self.fits && !full;
        let close_btn = close.clone();
        let has_back = self.back.is_some();
        let head = row()
            .flex_none()
            .h(height::bar())
            .px(space::MD)
            .gap(space::SM)
            // The page says its own name; only what stands over it is named here.
            .when_some(self.back, |r, back| {
                r.child(
                    button("page.over.back", "Back")
                        .icon(Icon::Back)
                        .quiet()
                        .on_click(move |_, window, cx| back(window, cx)),
                )
                .child(div().min_w_0().child(heading(self.name.clone())))
            })
            .child(div().flex_1())
            .when_some(self.as_page, |r, open| {
                r.child(
                    button("page.over.asPage", "Open as a page")
                        .quiet()
                        .on_click(move |_, window, cx| open(window, cx)),
                )
            })
            .child(
                icon_button("page.over.close", Icon::Close, "Close")
                    .on_click(move |_, window, cx| close_btn(window, cx)),
            );
        let body = div()
            .map(|d| if fits { d.flex_auto() } else { d.flex_1() })
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .children(self.body);
        let surface = match full {
            true => div().flex().flex_col().bg(colors(cx).popover),
            false => panel(cx),
        }
        .occlude()
        .w_full()
        .flex_auto()
        .min_h_0()
        .overflow_hidden()
        .child(head)
        .when(has_back, |d| d.child(divider(cx)))
        .child(body);
        let frame = div()
            .id(self.id)
            .test_support()
            .role(Role::Dialog)
            .aria_label(self.name)
            .flex()
            .flex_col()
            .w(bounds.width)
            .map(|d| match fits {
                true => d.min_h(least).max_h(bounds.height),
                false => d.h(bounds.height),
            })
            .child(within(theme(cx).colors.panel(), surface))
            .when(fits, |d| {
                let keep = move |at: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
                    tallest.update(cx, |tall, _| *tall = (*tall).max(at.size.height));
                };
                d.relative()
                    .child(canvas(keep, |_, (), _, _| ()).absolute().inset_0())
            });
        // Its head stays in place while it grows.
        let frame = div()
            .flex()
            .flex_col()
            .w(bounds.width)
            .h(bounds.height)
            .child(frame);
        stop_escape(
            Dialog::new(cx)
                .focus_handle(focus)
                .backdrop(veil(close.clone(), cx))
                .on_ok(enter)
                .request_close(move |_, window, cx| close(window, cx))
                .popup(frame),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, point, px};

    use super::*;
    use crate::basis::targets;
    use crate::controls::button;
    use crate::stage::{click_held, settle, shell, stage};

    /// A button that opens a sheet with two acts.
    fn opened(cx: &mut TestAppContext) -> (VisualTestContext, Rc<Cell<bool>>) {
        let open = Rc::new(Cell::new(false));
        let shown = open.clone();
        let mut cx = stage(cx, move |_, _| {
            let (show, hide) = (shown.clone(), shown.clone());
            div()
                .child(button("open", "Open").on_click(move |_, window, _| {
                    show.set(true);
                    window.refresh();
                }))
                .children(shown.get().then(|| {
                    sheet("sheet", "Finish", move |window, _| {
                        hide.set(false);
                        window.refresh();
                    })
                    .act(button("no", "Cancel"))
                    .act(button("yes", "Finish").main())
                }))
        });
        click_held(&mut cx, "open");
        assert!(open.get());
        (cx, open)
    }

    #[gpui_kit::test]
    fn escape_closes_it_and_the_keyboard_goes_back(cx: &mut TestAppContext) {
        let (mut cx, open) = opened(cx);
        cx.update(|w, cx| {
            assert_ne!(w.find("open").focused(), Some(true));
            w.press("escape", cx);
            w.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(!open.get());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("open").focused(), Some(true));
        });
    }

    #[gpui_kit::test]
    fn a_place_that_closed_under_it_does_not_get_the_keyboard(cx: &mut TestAppContext) {
        let (page, over) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(false)));
        let there = page.clone();
        let mut cx = stage(cx, move |window, cx| {
            let over = over.clone();
            let (here, shown) = (there.get(), over.get());
            let show = over.clone();
            shell(window, cx)
                .children(here.then(|| {
                    button("open", "Open").on_click(move |_, window, _| {
                        show.set(true);
                        window.refresh();
                    })
                }))
                .children(shown.then(|| {
                    sheet("sheet", "Finish", move |window, _| {
                        over.set(false);
                        window.refresh();
                    })
                }))
        });
        click_held(&mut cx, "open");
        page.set(false);
        settle(&mut cx);
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        cx.update(|w, _| {
            assert!(w.try_find("sheet").is_none());
            assert_eq!(w.find("shell").focused(), Some(true));
        });
    }

    #[gpui_kit::test]
    fn escape_closes_it_when_the_button_that_had_the_keyboard_is_gone(cx: &mut TestAppContext) {
        let (next, closed) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let (step, close) = (next.clone(), closed.clone());
        let mut cx = stage(cx, move |_, _| {
            let close = close.clone();
            let sheet = sheet("sheet", "Connect", move |_, _| close.set(true));
            match step.get() {
                true => sheet,
                false => sheet.act(button("next", "Next")),
            }
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            while w.find("next").focused() != Some(true) {
                w.press("tab", cx);
            }
        });
        next.set(true);
        settle(&mut cx);
        cx.simulate_keystrokes("escape");
        assert!(closed.get());
    }

    #[gpui_kit::test]
    fn enter_presses_the_button_that_has_the_keyboard(cx: &mut TestAppContext) {
        let pressed = Rc::new(Cell::new(0));
        let count = pressed.clone();
        let mut cx = stage(cx, move |_, _| {
            let count = count.clone();
            sheet("sheet", "Delete?", |_, _| {})
                .act(button("no", "Cancel").on_click(move |_, _, _| count.set(count.get() + 1)))
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            while w.find("no").focused() != Some(true) {
                w.press("tab", cx);
            }
            w.press("enter", cx);
        });
        assert_eq!(pressed.get(), 1);
    }

    #[gpui_kit::test]
    fn the_keyboard_stays_in_it(cx: &mut TestAppContext) {
        let (mut cx, open) = opened(cx);
        cx.update(|w, cx| {
            for _ in 0..5 {
                w.press("tab", cx);
                assert_ne!(w.find("open").focused(), Some(true));
            }
        });
        assert!(open.get());
    }

    #[gpui_kit::test]
    fn what_is_under_it_is_out_of_reach(cx: &mut TestAppContext) {
        let (mut cx, _) = opened(cx);
        cx.update(|w, cx| {
            let names: Vec<_> = targets(w, cx).into_iter().filter_map(|t| t.name).collect();
            assert!(names.iter().any(|n| n == "Close"), "{names:?}");
            assert!(names.iter().all(|n| n != "Open"), "{names:?}");
        });
    }

    #[gpui_kit::test]
    fn a_click_beside_it_closes_it_and_one_inside_does_not(cx: &mut TestAppContext) {
        let (mut cx, open) = opened(cx);
        let inside = cx.update(|w, _| w.find("body").bounds().center());
        cx.simulate_click(inside, Default::default());
        assert!(open.get());
        cx.simulate_mouse_down(point(px(4.), px(4.)), MouseButton::Left, Default::default());
        assert!(!open.get());
    }

    #[gpui_kit::test]
    fn over_sizes_to_window_fills_when_small_and_restores_focus(cx: &mut TestAppContext) {
        let open = Rc::new(Cell::new(false));
        let as_page = Rc::new(Cell::new(false));
        let backed = Rc::new(Cell::new(false));
        let (shown, page_hit, back_hit) = (open.clone(), as_page.clone(), backed.clone());
        let mut cx = stage(cx, move |_, _| {
            let (show, hide, to_page, go_back) = (
                shown.clone(),
                shown.clone(),
                page_hit.clone(),
                back_hit.clone(),
            );
            div()
                .child(button("open", "Open").on_click(move |_, window, _| {
                    show.set(true);
                    window.refresh();
                }))
                .children(shown.get().then(|| {
                    over("page.over", "Pipelines", move |window, _| {
                        hide.set(false);
                        window.refresh();
                    })
                    .back(move |_, _| go_back.set(true))
                    .as_page(move |_, _| to_page.set(true))
                    .body(div().id("over.body"))
                }))
        });
        cx.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
        click_held(&mut cx, "open");
        assert!(open.get());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("page.over").bounds().size,
                gpui_kit::size(px(1092.), px(738.))
            );
            w.click("page.over.back", cx);
            w.click("page.over.asPage", cx);
        });
        assert!(backed.get() && as_page.get());

        cx.simulate_resize(gpui_kit::size(px(640.), px(420.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("page.over").bounds().size,
                gpui_kit::size(px(640.), px(420.))
            );
            w.press("escape", cx);
            w.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(!open.get());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("open").focused(), Some(true));
        });
    }

    #[gpui_kit::test]
    fn escape_in_a_sheet_or_its_menu_does_not_bubble_to_outer_escape_handler(
        cx: &mut TestAppContext,
    ) {
        use crate::controls::{item, menu, menu_button};

        let (outer, inner) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(true)));
        let (outer_hits, open) = (outer.clone(), inner.clone());
        let mut cx = stage(cx, move |window, cx| {
            let (outer_hits, open) = (outer_hits.clone(), open.clone());
            div()
                .size_full()
                .on_key_down(move |e: &KeyDownEvent, _, _| {
                    if e.keystroke.key == "escape" {
                        outer_hits.set(outer_hits.get() + 1);
                    }
                })
                .child(shell(window, cx).children(open.get().then(|| {
                    let close = open.clone();
                    let pick = menu_button(button("pick", "Pick").opens(), |_| {
                        menu().item(item("one", "One"))
                    });
                    sheet("sheet", "Inner", move |window, _| {
                        close.set(false);
                        window.refresh();
                    })
                    .child(pick)
                })))
        });
        cx.update(|w, cx| w.click("pick", cx));
        settle(&mut cx);
        assert!(cx.update(|w, _| w.try_find("one").is_some()));

        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert!(cx.update(|w, _| w.try_find("one").is_none()));
        assert!(inner.get());
        assert_eq!(outer.get(), 0);

        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert!(!inner.get());
        assert_eq!(outer.get(), 0);

        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(outer.get(), 1);
    }
}
