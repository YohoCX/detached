//! The ring around what has the keyboard.

use gpui_kit::base::GlobalState;
use gpui_kit::{
    App, BoxShadow, Div, ElementId, FocusHandle, Hsla, InteractiveElement, MouseButton, Pixels,
    Styled, Window, div, point, px,
};

use crate::theme::{Colors, colors};
use crate::tokens::RING;

/// The focus of the control `id`, to track and to ring.
pub(crate) fn focus_of(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    let kept = window.use_keyed_state((id.clone(), "focus"), cx, |_, cx| cx.focus_handle());
    kept.read(cx).clone()
}

/// A press on it leaves the keyboard where it is, so that one goes on typing, and selects no text.
pub(crate) fn unfocused<E: InteractiveElement>(place: E) -> E {
    unselecting(place).on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// A press on it begins no selection of the text around it.
pub fn unselecting<E: InteractiveElement>(place: E) -> E {
    place.on_mouse_down(MouseButton::Left, |_, _, cx| {
        GlobalState::suppress_text_selection(cx);
    })
}

fn color(c: Colors) -> Hsla {
    c.run.opacity(0.6)
}

/// Stands in the control whose corners are `corner`, while the keyboard is on it.
pub(crate) fn ring(focus: &FocusHandle, corner: Pixels, window: &Window, cx: &App) -> Option<Div> {
    (focus.is_focused(window) && window.last_input_was_keyboard())
        .then(|| around(corner, colors(cx)))
}

fn around(corner: Pixels, c: Colors) -> Div {
    let away = RING * 2.;
    div()
        .absolute()
        .top(-away)
        .bottom(-away)
        .left(-away)
        .right(-away)
        .border(RING)
        .border_color(color(c))
        .rounded(corner + away)
}

/// The same inside the edge, for what stands in a scrolling place that would cut it.
pub fn ring_inside<S: Styled>(place: S, c: Colors) -> S {
    place.shadow(vec![BoxShadow {
        color: color(c),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: RING,
        inset: true,
    }])
}
