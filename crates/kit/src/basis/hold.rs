use gpui_kit::{App, Context, ElementId, FocusHandle, Subscription, Window};

struct Hold {
    own: FocusHandle,
    inside: Option<FocusHandle>,
    _back: Subscription,
}

/// Takes the keyboard when a thing comes up, to `first` or to the thing itself, and gives it back
/// when the thing goes. The thing tracks the handle this returns.
pub fn hold(
    id: impl Into<ElementId>,
    first: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let hold = window.use_keyed_state(id, cx, |window, cx: &mut Context<Hold>| {
        let own = cx.focus_handle();
        let before = window.focused(cx);
        let inside = first.unwrap_or_else(|| own.clone());
        inside.focus(window, cx);
        let back = cx.on_release_in(window, move |hold: &mut Hold, window, cx| {
            // A click elsewhere has already moved it.
            if window.focused(cx) == hold.inside
                && let Some(before) = &before
            {
                before.focus(window, cx);
            }
        });
        Hold {
            own,
            inside: Some(inside),
            _back: back,
        }
    });
    let own = hold.read(cx).own.clone();
    if own.contains_focused(window, cx) {
        let inside = window.focused(cx);
        hold.update(cx, |hold, _| hold.inside = inside);
    }
    own
}
