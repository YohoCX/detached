//! The small round buttons at the end of a row: the × of what can be closed, and others of its size.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ElementId, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window,
};

use super::tip;
use crate::basis::{Icon, ring_inside, target, unselecting};
use crate::theme::colors;
use crate::tokens::{CHEVRON, height};

type Act = Box<dyn Fn(&mut Window, &mut App)>;

/// Not a stop of the keyboard, which closes what has it by a key.
pub fn cross(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Base {
    round(id.into(), Icon::Close, name.into(), Box::new(close), cx).focusable(false)
}

/// It fits a row of any height. Its name comes up under the pointer.
pub fn row_button(
    id: impl Into<ElementId>,
    icon: Icon,
    name: impl Into<SharedString>,
    act: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Base {
    let (name, c) = (name.into(), colors(cx));
    round(id.into(), icon, name.clone(), Box::new(act), cx)
        .relative()
        .focus_visible(move |s| ring_inside(s, c))
        .tooltip(tip(name.clone()))
        .child(target(None, Some(name)))
}

fn round(id: ElementId, icon: Icon, name: SharedString, act: Act, cx: &App) -> Base {
    let c = colors(cx);
    unselecting(Base::new(id))
        .accessibility_label(name)
        .flex_none()
        .size(height::letter())
        .rounded_full()
        .text_color(c.t2)
        .hover(|s| s.bg(c.at).text_color(c.t1))
        .child(icon.size(CHEVRON))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            act(window, cx);
        })
}
