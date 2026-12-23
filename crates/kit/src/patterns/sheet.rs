//! A window over the page: a name, a body that scrolls, the acts at its foot.

use std::rc::Rc;

use gpui_kit::base::{Dialog, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use crate::basis::Icon;
use crate::basis::{heading, hold, panel, row, scroll};
use crate::controls::{Button, icon_button};
use crate::theme::{colors, theme, within};
use crate::tokens::{sheet as width, space};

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
        let focus = hold(self.id.clone(), self.first, window, cx);
        let close = self.face.close.clone();
        Dialog::new(cx)
            .focus_handle(focus)
            .backdrop(veil(close.clone(), cx))
            .on_ok(|_, _, _| false)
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
            )
    }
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
            .child(div().flex_1().min_w_0().child(heading(self.name)))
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, point, px};

    use super::*;
    use crate::basis::targets;
    use crate::controls::button;
    use crate::stage::{click_held, stage};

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
}
