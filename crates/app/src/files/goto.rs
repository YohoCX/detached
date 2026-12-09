//! Go to Line's field, over a file or a diff.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, Role, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};

use crate::ui::{radius, theme};

#[derive(Clone, Copy)]
pub(super) enum Goto {
    /// Enter on a line and column, from 1.
    To(u32, u32),
    /// Enter on no line, or Escape: back to the text.
    Back,
    /// Focus went elsewhere.
    Closed,
}

pub(super) struct GotoLine {
    input: Entity<InputState>,
    invalid: bool,
    _input: Subscription,
}

impl EventEmitter<Goto> for GotoLine {}

impl GotoLine {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Line[:column]"));
        input.update(cx, |i, cx| i.focus(window, cx));
        let events = cx.subscribe(
            &input,
            |this: &mut Self, input, e: &InputEvent, cx| match e {
                InputEvent::PressEnter { .. } => {
                    let value = input.read(cx).value();
                    match parse(&value) {
                        Some((line, col)) => cx.emit(Goto::To(line, col)),
                        None if value.trim().is_empty() => cx.emit(Goto::Back),
                        None => {
                            this.invalid = true;
                            cx.notify();
                        }
                    }
                }
                InputEvent::Blur => cx.emit(Goto::Closed),
                InputEvent::Change if this.invalid => {
                    this.invalid = false;
                    cx.notify();
                }
                _ => {}
            },
        );
        GotoLine {
            input,
            invalid: false,
            _input: events,
        }
    }
}

impl Render for GotoLine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .absolute()
            .top(px(10.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(220.))
                    .rounded(radius::ITEM)
                    .shadow(t.shadow.clone())
                    .on_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(Goto::Back)))
                    .child(Input::new(&self.input))
                    .children(self.invalid.then(|| {
                        let hint = "Use a line or line:column, such as 12:3.";
                        div()
                            .id("viewer.goto.invalid")
                            .test_support()
                            .role(Role::Alert)
                            .aria_label(hint)
                            .p(crate::ui::space::SM)
                            .bg(t.panel_bg)
                            .text_color(t.error)
                            .text_size(crate::ui::text::small())
                            .child(hint)
                    })),
            )
    }
}

fn parse(s: &str) -> Option<(u32, u32)> {
    let positive = |value: &str| {
        let value = value.trim();
        if value.is_empty() || !value.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        value.parse().ok().filter(|&n| n > 0)
    };
    match s.split_once(':') {
        Some((line, column)) => Some((positive(line)?, positive(column)?)),
        None => Some((positive(s)?, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_line_and_an_optional_column() {
        assert_eq!(parse("12:3"), Some((12, 3)));
        assert_eq!(parse("12"), Some((12, 1)));
        for bad in ["", "0", "-2", "x", ":4", "7x:0", "12:0", "12:", "1:2:3"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
