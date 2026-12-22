//! Everything that can be done or opened, found by typing.

use std::rc::Rc;

use gpui_kit::base::actions::Confirm;
use gpui_kit::base::input::InputEvent;
use gpui_kit::base::{Dialog, TestSupportExt};
use gpui_kit::{
    App, Div, ElementId, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, ScrollHandle, Styled, Subscription, Window, div, prelude::FluentBuilder,
};

use crate::basis::{divider, hold, panel};
use crate::controls::{FieldState, Menu, finds, reveal, search};
use crate::theme::{colors, theme, within};
use crate::tokens::{height, sheet, space};

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Palette {
    id: ElementId,
    field: Entity<FieldState>,
    rows: Menu,
    close: Close,
}

/// `rows` are those for the words typed in `field`, the best first. `close` is for Esc, a click
/// beside it and what was picked. The one who shows it takes it away.
pub fn palette(
    id: impl Into<ElementId>,
    field: &Entity<FieldState>,
    rows: Menu,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Palette {
    Palette {
        id: id.into(),
        field: field.clone(),
        rows,
        close: Rc::new(close),
    }
}

/// The row lit with the arrows, if it is not the first one.
struct Lit {
    row: Option<usize>,
    scroll: ScrollHandle,
    _typed: Subscription,
}

impl Palette {
    /// The palette without the page under it.
    pub(crate) fn face(self, window: &mut Window, cx: &mut App) -> Div {
        let field = self.field.clone();
        let lit = window.use_keyed_state((self.id, "lit"), cx, |_, cx| Lit {
            row: None,
            scroll: ScrollHandle::new(),
            _typed: cx.subscribe(&field, |s: &mut Lit, _, e: &InputEvent, _| {
                if matches!(e, InputEvent::Change) {
                    s.row = None;
                    s.scroll.scroll_to_item(0);
                }
            }),
        });
        let rows = Rc::new(self.rows);
        let all: Rc<[usize]> = (0..rows.len()).collect();
        let kept = lit.read(cx).row.filter(|n| rows.at(*n).is_some());
        let at = kept.or_else(|| rows.next(&all, None, false));
        let scroll = lit.read(cx).scroll.clone();
        let drawn = rows.drawn(&all, at, &scroll, cx, |n, _, line| {
            let (lit, rows, close) = (lit.clone(), rows.clone(), self.close.clone());
            line.on_mouse_move(move |_, _, cx| {
                lit.update(cx, |s, cx| {
                    if s.row.replace(n) != Some(n) {
                        cx.notify();
                    }
                });
            })
            .on_click(move |_, window, cx| press(&rows, n, &close, window, cx))
        });
        let typed = (div().flex_none().px(space::LG).py(space::SM))
            .child(search("find", &self.field, "Find", cx).bare());
        let (walked, shown, close) = (rows.clone(), all.clone(), self.close);
        let face = panel(cx)
            .occlude()
            .w(sheet::USUAL)
            .max_w_full()
            .max_h(height::menu())
            .child(typed)
            .child(divider(cx))
            .child(drawn);
        finds(face, move |back, cx| {
            let to = walked.next(&shown, at, back);
            lit.update(cx, |s, cx| {
                s.row = to;
                reveal(&s.scroll, &shown, to);
                cx.notify();
            });
        })
        .when_some(at, |d, at| {
            d.on_action(move |_: &Confirm, window, cx| press(&rows, at, &close, window, cx))
        })
    }
}

/// Closes first, so that what the row opens finds the keyboard where it was.
fn press(rows: &Menu, n: usize, close: &Close, window: &mut Window, cx: &mut App) {
    close(window, cx);
    if let Some(item) = rows.at(n) {
        item.press(window, cx);
    }
}

impl RenderOnce for Palette {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let first = self.field.focus_handle(cx);
        let focus = hold(self.id.clone(), Some(first), window, cx);
        let (id, close) = (self.id.clone(), self.close.clone());
        let place = div()
            .id(id)
            .test_support()
            .max_w_full()
            .px(space::XL)
            .child(within(theme(cx).colors.panel(), self.face(window, cx)));
        Dialog::new(cx)
            .focus_handle(focus)
            .items_start()
            .pt(window.viewport_size().height / 8.)
            .backdrop(div().size_full().bg(colors(cx).veil()))
            .on_ok(|_, _, _| false)
            .request_close(move |_, window, cx| close(window, cx))
            .popup(place)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, VisualTestContext};

    use super::*;
    use crate::controls::{button, item, menu};
    use crate::stage::{press, settle, stage};

    type Ran = Rc<RefCell<Vec<&'static str>>>;

    const ALL: [&str; 3] = ["Fetch", "Finish", "Settings"];

    /// A palette opened from a button; "Finish" is off.
    fn opened(cx: &mut TestAppContext) -> (VisualTestContext, Ran) {
        let (open, ran) = (Rc::new(Cell::new(false)), Ran::default());
        let log = ran.clone();
        let mut cx = stage(cx, move |window, cx| {
            let field = window.use_keyed_state("typed", cx, |window, cx| {
                cx.new(|cx| FieldState::new(window, cx))
            });
            let field = field.read(cx).clone();
            let typed = field.read(cx).value().to_lowercase();
            let found = ALL.iter().filter(|a| a.to_lowercase().contains(&typed));
            let rows = found.fold(menu().group("Acts"), |m, name| {
                let log = log.clone();
                m.item(
                    item(*name, *name)
                        .disabled(*name == "Finish")
                        .on_click(move |_, _| log.borrow_mut().push(name)),
                )
            });
            let (show, hide) = (open.clone(), open.clone());
            div()
                .child(button("open", "Open").on_click(move |_, window, _| {
                    show.set(true);
                    window.refresh();
                }))
                .children(open.get().then(|| {
                    palette("palette", &field, rows, move |window, _| {
                        hide.set(false);
                        window.refresh();
                    })
                }))
        });
        cx.update(|w, cx| w.click("open", cx));
        settle(&mut cx);
        (cx, ran)
    }

    #[gpui_kit::test]
    fn arrows_and_enter_work_while_the_field_has_the_keyboard(cx: &mut TestAppContext) {
        let (mut cx, ran) = opened(cx);
        press(&mut cx, &["down"]);
        cx.update(|w, cx| w.input("s", cx));
        press(&mut cx, &["backspace", "down", "enter"]);
        assert_eq!(*ran.borrow(), ["Settings"], "it passes what is off");
        cx.update(|w, _| {
            assert!(w.try_find("palette").is_none());
            assert_eq!(w.find("open").focused(), Some(true));
        });
    }

    #[gpui_kit::test]
    fn the_first_found_is_lit_and_nothing_found_does_nothing(cx: &mut TestAppContext) {
        let (mut cx, ran) = opened(cx);
        cx.update(|w, cx| w.input("sett", cx));
        press(&mut cx, &["enter"]);
        assert_eq!(*ran.borrow(), ["Settings"]);
        cx.update(|w, cx| w.click("open", cx));
        settle(&mut cx);
        cx.update(|w, cx| w.input("zzz", cx));
        press(&mut cx, &["down", "enter"]);
        assert_eq!(ran.borrow().len(), 1);
        cx.update(|w, _| assert!(w.try_find("palette").is_some()));
        press(&mut cx, &["escape"]);
        cx.update(|w, _| assert!(w.try_find("palette").is_none()));
    }
}
