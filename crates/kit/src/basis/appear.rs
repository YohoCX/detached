//! How what is new comes into view.

use std::time::Duration;

use gpui_kit::{
    Animation, AnimationElement, AnimationExt, ElementId, IntoElement, Pixels, Styled,
    ease_out_quint,
};

const TIME: Duration = Duration::from_millis(180);

/// `e` fading in and rising by `rise` into its place when it is first drawn under `id`.
pub fn appear<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    e: E,
    rise: Pixels,
) -> AnimationElement<E> {
    let animation = Animation::new(TIME).with_easing(ease_out_quint());
    e.with_animation(id, animation, move |e, t| {
        e.opacity(t).relative().top(rise * (1. - t))
    })
}
