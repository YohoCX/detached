//! The mark of a mission: how it is, in one round sign.

use std::time::Duration;

use gpui_kit::{
    Animation, AnimationExt, App, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    Role, StatefulInteractiveElement, Styled, Transformation, Window, div, percentage,
    prelude::FluentBuilder, svg,
};

use crate::theme::colors;
use crate::tokens::MARK;

const TURN: Duration = Duration::from_secs(4);
/// It turns too slowly to need more.
const FRAMES: f32 = 20.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// For the person's word.
    Waiting,
    Running,
    /// Its work is done and can be shipped.
    Ready,
    Quiet,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Waiting => "Needs you",
            State::Running => "Working",
            State::Ready => "Ready",
            State::Quiet => "Quiet",
        }
    }
}

#[derive(IntoElement)]
pub struct Mark(State);

/// It reads its state out.
pub fn mark(state: State) -> Mark {
    Mark(state)
}

macro_rules! ring {
    ($body:literal) => {
        concat!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16' fill='none' stroke='#000' ",
            "stroke-width='1.6' stroke-linecap='round' stroke-linejoin='round'>",
            $body,
            "</svg>"
        )
    };
}

const TRACK: &str = ring!("<circle cx='8' cy='8' r='6'/>");
const HALF: &str = ring!(
    "<path d='M8 2a6 6 0 0 1 0 12'/><circle cx='8' cy='8' r='2.2' fill='#000' stroke='none'/>"
);
const PART: &str = ring!("<path d='M8 2a6 6 0 1 1-4.24 10.24'/>");
const DISC: &str = ring!("<circle cx='8' cy='8' r='6.8' fill='#000' stroke='none'/>");
const TICK: &str = ring!("<path d='M5.2 8.3 7.2 10.2 11 6.2' stroke-width='1.8'/>");
const DOTS: &str =
    ring!("<circle cx='8' cy='8' r='6' stroke-linecap='butt' stroke-dasharray='1.6 2.17'/>");

impl RenderOnce for Mark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let layer = |data: &str, color: Hsla| {
            svg()
                .data(data.as_bytes())
                .absolute()
                .inset_0()
                .size(MARK)
                .text_color(color)
        };
        let track = || layer(TRACK, c.t3.opacity(0.35));
        div()
            .id(self.0.word())
            .role(Role::Image)
            .aria_label(self.0.word())
            .relative()
            .flex_none()
            .size(MARK)
            .map(|d| match self.0 {
                State::Waiting => d.child(track()).child(layer(HALF, c.wait)),
                State::Running => {
                    let part = layer(PART, c.run);
                    d.child(track()).child(match window.is_window_active() {
                        true => part
                            .with_animation(
                                "turn",
                                Animation::new(TURN).repeat().with_max_fps(FRAMES),
                                |s, t| s.with_transformation(Transformation::rotate(percentage(t))),
                            )
                            .into_any_element(),
                        false => part.into_any_element(),
                    })
                }
                State::Ready => d.child(layer(DISC, c.good)).child(layer(TICK, c.pane)),
                State::Quiet => d.child(layer(DOTS, c.t3.opacity(0.8))),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::stage::{settle, stage};

    #[gpui_kit::test]
    fn it_turns_only_in_an_active_window_that_may_move(cx: &mut TestAppContext) {
        let drawn = Rc::new(Cell::new(0));
        let count = drawn.clone();
        let mut cx = stage(cx, move |_, _| {
            count.set(count.get() + 1);
            mark(State::Running)
        });
        let turns = |cx: &mut VisualTestContext| {
            settle(cx);
            drawn.set(0);
            for _ in 0..10 {
                cx.executor().advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
            }
            drawn.get() > 5
        };
        assert!(turns(&mut cx));
        cx.update(|_, cx| cx.set_reduce_motion(true));
        assert!(!turns(&mut cx));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        cx.deactivate_window();
        assert!(!turns(&mut cx));
    }
}
