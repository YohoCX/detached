//! Go to Line's field, over a file or a diff.

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::input::Escape;
use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div,
};
use kit::basis::raised;
use kit::controls::{FieldEvent, FieldState, field};
use kit::tokens::{space, width};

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
    input: Entity<FieldState>,
    invalid: bool,
    _input: Subscription,
}

impl EventEmitter<Goto> for GotoLine {}

impl GotoLine {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| FieldState::new(window, cx).placeholder("Line[:column]"));
        input.update(cx, |i, cx| i.focus(window, cx));
        let events = cx.subscribe(
            &input,
            |this: &mut Self, input, e: &FieldEvent, cx| match e {
                FieldEvent::PressEnter { .. } => {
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
                FieldEvent::Blur => cx.emit(Goto::Closed),
                FieldEvent::Change if this.invalid => {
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
        let fault = "Use a line or line:column, such as 12:3.";
        div()
            .absolute()
            .top(space::SM)
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                raised(cx)
                    .id("viewer.goto")
                    .test_support()
                    .w(width::letters(30))
                    .p(space::XS)
                    .on_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(Goto::Back)))
                    .child(
                        field("viewer.goto.line", &self.input, "Line and column")
                            .fault(self.invalid.then_some(fault)),
                    ),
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
