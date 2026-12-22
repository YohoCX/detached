//! State signals: a dot, and a pill with one.

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Div, ElementId, FontWeight, InteractiveElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, px,
};

use crate::dot;
use crate::theme::{self, control, radius, space, text, theme};

/// State signal: amber waits, blue works, green ready, red failed, or grey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Wait,
    Ready,
    Fail,
    Neutral,
    Pulse,
}

/// A 6px signal dot; `Pulse` is active work.
pub fn signal_dot(signal: Signal, cx: &App) -> Div {
    let t = theme(cx);
    let color = match signal {
        Signal::Wait => t.wait_dot,
        Signal::Ready => t.ready_dot,
        Signal::Fail => t.fail_dot,
        Signal::Neutral => t.muted,
        Signal::Pulse => t.run_dot,
    };
    dot(color)
}

/// A compact pill with a leading signal dot and label.
pub fn signal_pill(
    id: impl Into<ElementId>,
    signal: Signal,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    let label = label.into();
    let tip = label.clone();
    let (bg, fg) = match signal {
        Signal::Wait => (t.wait_bg, t.wait),
        Signal::Ready => (t.ready_bg, t.ready),
        Signal::Fail => (t.fail_bg, t.fail),
        Signal::Neutral | Signal::Pulse => (t.hover, t.muted),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .min_w_0()
        .max_w(control::signal_pill_max())
        .overflow_hidden()
        .items_center()
        .gap(space::XS)
        .h(theme::scale(px(20.)))
        .px(space::MD)
        .rounded(radius::PILL)
        .bg(bg)
        .text_color(fg)
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(signal_dot(signal, cx))
        .child(div().min_w_0().truncate().child(label))
}
