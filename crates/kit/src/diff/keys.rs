// Moved from gpui-component 0.9.0, `diff/mod.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The keys of a diff with the focus.

use gpui_kit::{
    App, ClipboardItem, Context, Focusable, InteractiveElement, KeyBinding, ListOffset, Window,
    actions,
    base::input::{Copy, SelectAll},
};

use super::State;
use crate::tokens::height;

// Names are global to the app, and the old kit has `diff::`.
actions!(
    kit_diff,
    [
        Up, Down, Left, Right, PageUp, PageDown, First, Last, ExtendUp, ExtendDown
    ]
);

pub(super) const CONTEXT: &str = "KitDiff";

/// Binds the keys. Call it once.
pub fn init(cx: &mut App) {
    let on = Some(CONTEXT);
    let [copy, all] = match cfg!(target_os = "macos") {
        true => ["cmd-c", "cmd-a"],
        false => ["ctrl-c", "ctrl-a"],
    };
    cx.bind_keys([
        KeyBinding::new("up", Up, on),
        KeyBinding::new("down", Down, on),
        KeyBinding::new("left", Left, on),
        KeyBinding::new("right", Right, on),
        KeyBinding::new("pageup", PageUp, on),
        KeyBinding::new("pagedown", PageDown, on),
        KeyBinding::new("home", First, on),
        KeyBinding::new("end", Last, on),
        KeyBinding::new("shift-up", ExtendUp, on),
        KeyBinding::new("shift-down", ExtendDown, on),
        KeyBinding::new(copy, Copy, on),
        KeyBinding::new(all, SelectAll, on),
    ]);
}

/// Answers the keys while the diff itself has the focus, and not a field under one of its lines.
pub(super) fn answer<E: InteractiveElement>(body: E, cx: &mut Context<State>) -> E {
    macro_rules! on {
        ($($action:ident => $act:expr),* $(,)?) => {
            body$(.on_action(cx.listener(|state, _: &$action, window, cx| {
                if !state.focus_handle(cx).is_focused(window) {
                    return cx.propagate();
                }
                let act: fn(&mut State, &mut Window, &mut Context<State>) = $act;
                act(state, window, cx);
                cx.notify();
            })))*
        };
    }
    on! {
        Up => |s, _, _| s.list.scroll_by(-height::line()),
        Down => |s, _, _| s.list.scroll_by(height::line()),
        Left => |s, _, _| s.scroll_along(height::line()),
        Right => |s, _, _| s.scroll_along(-height::line()),
        PageUp => |s, _, _| s.list.scroll_by(-s.page()),
        PageDown => |s, _, _| s.list.scroll_by(s.page()),
        First => |s, _, _| s.list.scroll_to(ListOffset::default()),
        Last => |s, _, _| s.list.scroll_to_end(),
        ExtendUp => |s, window, cx| s.extend_lines(false, window, cx),
        ExtendDown => |s, window, cx| s.extend_lines(true, window, cx),
        SelectAll => |s, window, cx| s.select_all(window, cx),
        Copy => |s, _, cx| match s.selected_text(cx) {
            text if text.is_empty() => cx.propagate(),
            text => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        },
    }
}
