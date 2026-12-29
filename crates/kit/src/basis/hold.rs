use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui_kit::{
    App, AppContext, BorrowAppContext, Context, ElementId, Entity, FocusHandle, Global,
    Subscription, WeakFocusHandle, Window, WindowId,
};

#[derive(Default)]
struct Active {
    last: u64,
    windows: HashMap<WindowId, Vec<(u64, bool)>>,
}

#[derive(Default)]
struct Held(Rc<RefCell<Active>>);

impl Global for Held {}

/// The number of the hold last opened.
pub fn last_hold(cx: &App) -> u64 {
    cx.try_global::<Held>().map_or(0, |h| h.0.borrow().last)
}

/// Whether `window` holds something over the page opened after `after` (0 for anything).
pub fn held(window: WindowId, after: u64, cx: &App) -> bool {
    cx.try_global::<Held>().is_some_and(|h| {
        h.0.borrow()
            .windows
            .get(&window)
            .is_some_and(|ids| ids.iter().any(|&(id, _)| id > after))
    })
}

/// Whether `window` holds a modal sheet, overlay or palette over the page.
pub fn modal_held(window: WindowId, cx: &App) -> bool {
    cx.try_global::<Held>().is_some_and(|h| {
        h.0.borrow()
            .windows
            .get(&window)
            .is_some_and(|ids| ids.iter().any(|&(_, modal)| modal))
    })
}

struct Hold {
    own: FocusHandle,
    inside: Option<FocusHandle>,
    /// Whether the keyboard was in it when it was last drawn.
    has: bool,
    lost: Entity<Lost>,
    window: WindowId,
    number: u64,
    active: Weak<RefCell<Active>>,
    _back: Subscription,
    _kept: Subscription,
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(active) = self.active.upgrade() {
            let mut active = active.borrow_mut();
            let empty = active.windows.get_mut(&self.window).is_some_and(|ids| {
                ids.retain(|&(id, _)| id != self.number);
                ids.is_empty()
            });
            if empty {
                active.windows.remove(&self.window);
            }
        }
    }
}

/// What the window focused instead, when what had the keyboard was no longer drawn. It hears of that
/// after the thing is gone, so it stands apart.
struct Lost {
    to: Option<FocusHandle>,
    _seen: Subscription,
}

impl Lost {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let seen = cx.on_focus_lost(window, |lost, window, cx| lost.to = window.focused(cx));
        Self {
            to: None,
            _seen: seen,
        }
    }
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

/// Moves the keyboard back to `to`, or to where it was before a place that is gone.
pub fn give_back(to: FocusHandle, window: &mut Window, cx: &mut App) {
    cx.default_global::<Gone>().from(to).focus(window, cx);
}

/// Takes the keyboard when a thing comes up, to `first` or to the thing itself, and gives it back
/// when the thing goes. The thing tracks the handle this returns.
pub fn hold(
    id: impl Into<ElementId>,
    first: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    hold_as(id, first, false, window, cx)
}

/// Like [`hold`], for a modal sheet, overlay or palette over the page.
pub(crate) fn hold_modal(
    id: impl Into<ElementId>,
    first: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    hold_as(id, first, true, window, cx)
}

fn hold_as(
    id: impl Into<ElementId>,
    first: Option<FocusHandle>,
    modal: bool,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let active = cx.default_global::<Held>().0.clone();
    let hold = window.use_keyed_state(id, cx, |window, cx: &mut Context<Hold>| {
        let win = window.window_handle().window_id();
        let number = {
            let mut active = active.borrow_mut();
            active.last += 1;
            let number = active.last;
            active.windows.entry(win).or_default().push((number, modal));
            number
        };
        let own = cx.focus_handle();
        let before = window.focused(cx);
        let inside = first.unwrap_or_else(|| own.clone());
        inside.focus(window, cx);
        let lost = cx.new(|cx| Lost::new(window, cx));
        let to = lost.clone();
        let back = cx.on_release_in(window, move |hold: &mut Hold, window, cx| {
            let (Some(before), Some(inside)) = (&before, &hold.inside) else {
                return;
            };
            let now = window.focused(cx);
            let held = now.as_ref() == Some(inside);
            // Otherwise a click elsewhere has already moved it.
            if held || now.is_some() && now == to.read(cx).to {
                let back = cx.default_global::<Gone>().from(before.clone());
                // A place that closed meanwhile would keep the keyboard from every key.
                if held || now.is_some_and(|now| now.contains(&back, window)) {
                    back.focus(window, cx);
                }
            } else {
                cx.update_default_global(|gone: &mut Gone, _| gone.add(inside, before.clone()));
            }
        });
        // What had the keyboard may go while the thing stays, such as a step of a sheet.
        let kept = cx.on_focus_lost(window, |hold, window, cx| {
            if hold.has {
                hold.own.focus(window, cx);
            }
        });
        Hold {
            own,
            inside: Some(inside),
            has: true,
            lost,
            window: win,
            number,
            active: Rc::downgrade(&active),
            _back: back,
            _kept: kept,
        }
    });
    let (own, lost) = (hold.read(cx).own.clone(), hold.read(cx).lost.clone());
    lost.update(cx, |lost, _| lost.to = None);
    let has = own.contains_focused(window, cx);
    let inside = window.focused(cx);
    hold.update(cx, |hold, _| {
        hold.has = has;
        if has {
            hold.inside = inside;
        }
    });
    own
}
