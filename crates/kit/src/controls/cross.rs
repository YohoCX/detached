//! The small × at the end of what can be closed.

use gpui_kit::base::Button as Base;
use gpui_kit::{App, ElementId, InteractiveElement, ParentElement, SharedString, Styled, Window};

use crate::basis::Icon;
use crate::theme::colors;
use crate::tokens::{CHEVRON, height};

/// Not a stop of the keyboard, which closes what has it by a key.
pub fn cross(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Base {
    let c = colors(cx);
    Base::new(id.into())
        .accessibility_label(name.into())
        .focusable(false)
        .flex_none()
        .size(height::letter())
        .rounded_full()
        .text_color(c.t2)
        .hover(|s| s.bg(c.at).text_color(c.t1))
        .child(Icon::Close.size(CHEVRON))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            close(window, cx);
        })
}
