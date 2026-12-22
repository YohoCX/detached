use gpui_kit::{
    App, BorrowAppContext, Context, ElementId, FocusHandle, Global, Subscription, WeakFocusHandle,
    Window,
};

struct Hold {
    own: FocusHandle,
    inside: Option<FocusHandle>,
    _back: Subscription,
}

/// Where the keyboard goes back to from a place that is gone, such as a menu that opened a sheet.
#[derive(Default)]
struct Gone(Vec<(WeakFocusHandle, FocusHandle)>);

impl Global for Gone {}

impl Gone {
    fn add(&mut self, place: &FocusHandle, before: FocusHandle) {
        self.0
            .retain(|(gone, _)| gone.upgrade().is_some_and(|g| g != *place));
        self.0.push((place.downgrade(), before));
    }

    fn from(&self, mut place: FocusHandle) -> FocusHandle {
        // Fields that outlive their places can lead in a circle.
        for _ in 0..self.0.len() {
            if let Some((_, before)) = self.0.iter().find(|(gone, _)| *gone == place) {
                place = before.clone();
            }
        }
        place
    }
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
            let (Some(before), Some(inside)) = (&before, &hold.inside) else {
                return;
            };
            // A click elsewhere has already moved it.
            if window.focused(cx).as_ref() == Some(inside) {
                let back = cx.default_global::<Gone>().from(before.clone());
                back.focus(window, cx);
            } else {
                cx.update_default_global(|gone: &mut Gone, _| gone.add(inside, before.clone()));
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
