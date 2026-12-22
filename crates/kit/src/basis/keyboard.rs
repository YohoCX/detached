//! The keys that walk through a group.

use std::rc::Rc;

use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::{App, Axis, InteractiveElement, KeyDownEvent, Window};

/// Where the outside kit binds arrows, Enter, Space and Escape. Bound keys win over those of what
/// the group stands in; plain key handlers would not.
pub(crate) const KEYS: &str = "Select Tree";

/// `group`, whose arrows, Home and End lead from `at` to another of its `n` things;
/// `usize::MAX` stands before the first.
pub(crate) fn walks<E: InteractiveElement>(
    group: E,
    axis: Axis,
    at: usize,
    n: usize,
    go: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> E {
    let last = n.saturating_sub(1);
    let go = Rc::new(move |to: usize, window: &mut Window, cx: &mut App| {
        if to != at && to < n {
            go(to, window, cx);
        }
    });
    let (back, on, ends) = (go.clone(), go.clone(), go);
    let (back_to, on_to) = (at.saturating_sub(1), last.min(at.wrapping_add(1)));
    let group = group.key_context(KEYS);
    let group = match axis {
        Axis::Horizontal => group
            .on_action(move |_: &SelectLeft, window, cx| back(back_to, window, cx))
            .on_action(move |_: &SelectRight, window, cx| on(on_to, window, cx)),
        Axis::Vertical => group
            .on_action(move |_: &SelectUp, window, cx| back(back_to, window, cx))
            .on_action(move |_: &SelectDown, window, cx| on(on_to, window, cx)),
    };
    group.on_key_down(move |e: &KeyDownEvent, window, cx| {
        let to = match e.keystroke.key.as_str() {
            "home" => 0,
            "end" => last,
            _ => return,
        };
        ends(to, window, cx);
        cx.stop_propagation();
    })
}
