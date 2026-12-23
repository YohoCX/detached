//! A small place that opens at a button and keeps the keyboard until it closes.

use std::rc::Rc;

use gpui_kit::base::{FocusTrapElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    RenderOnce, Role, StatefulInteractiveElement, Styled, Window, div,
};

use super::Button;
use super::menu::{Place, afloat, behind};
use crate::basis::{hold, panel};
use crate::theme::{theme, within};
use crate::tokens::{radius, space};

type Draw = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(IntoElement)]
pub struct Popover {
    button: Button,
    draw: Draw,
    bare: bool,
}

/// `button`, which opens what `draw` gives. Esc, a press beside it or on the button close it. It
/// is `(<that of the button>, "popover")`.
pub fn popover<E: IntoElement>(
    button: Button,
    draw: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> Popover {
    Popover {
        button,
        draw: Rc::new(move |window, cx| draw(window, cx).into_any_element()),
        bare: false,
    }
}

impl Popover {
    /// What it shows has a face of its own.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id: ElementId = (self.button.id().clone(), "popover").into();
        let open = window.use_keyed_state(id.clone(), cx, |_, _| false);
        let set = |to: bool| {
            let open = open.clone();
            move |cx: &mut App| {
                open.update(cx, |open, cx| {
                    *open = to;
                    cx.notify();
                })
            }
        };
        let is_open = *open.read(cx);
        let float = is_open.then(|| {
            let focus = hold((id.clone(), "hold"), None, window, cx);
            let face = match self.bare {
                true => div(),
                false => panel(cx).rounded(radius::MENU).p(space::MD),
            };
            let place = face
                .id(id.clone())
                .test_support()
                .role(Role::Dialog)
                .child((self.draw)(window, cx));
            let escape = set(false);
            let place = place
                .on_key_down(move |e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        escape(cx);
                    }
                })
                .focus_trap((id, "trap"), &focus);
            let place = within(theme(cx).colors.panel(), place).into_any_element();
            div()
                .absolute()
                .inset_0()
                .child(behind(window, set(false)))
                .child(afloat(Place::Under, place))
        });
        let show = set(true);
        div()
            .relative()
            .flex()
            .flex_none()
            .child(
                self.button
                    .expanded(is_open)
                    .on_click(move |_, _, cx| show(cx)),
            )
            .children(float)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, point, px};

    use super::*;
    use crate::controls::button;
    use crate::stage::{press, settle, stage};

    #[gpui_kit::test]
    fn it_opens_at_its_button_and_escape_or_a_press_beside_closes(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            popover(button("open", "Open"), |_, _| {
                button("inside", "Inside").into_any_element()
            })
        });
        let shown =
            |cx: &mut gpui_kit::VisualTestContext| cx.update(|w, _| w.try_find("inside").is_some());
        for close in ["escape", "press"] {
            cx.update(|w, cx| w.click("open", cx));
            settle(&mut cx);
            assert!(shown(&mut cx));
            match close {
                "escape" => press(&mut cx, &["escape"]),
                _ => cx.simulate_click(point(px(700.), px(500.)), Default::default()),
            }
            settle(&mut cx);
            assert!(!shown(&mut cx), "{close}");
        }
    }
}
