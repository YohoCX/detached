//! What each window keeps for itself; it goes with the window.

use std::collections::HashMap;

use gpui::{App, Global, WindowId};

use crate::workspace;

pub struct Own<T>(HashMap<Option<WindowId>, T>);

impl<T: 'static> Global for Own<T> {}

fn all<T: 'static>(cx: &mut App) -> &mut HashMap<Option<WindowId>, T> {
    if !cx.has_global::<Own<T>>() {
        cx.set_global(Own::<T>(HashMap::new()));
        // Deferred: what is told of the closing first still reads it.
        cx.on_window_closed(|cx, id| {
            cx.defer(move |cx| _ = cx.global_mut::<Own<T>>().0.remove(&Some(id)));
        })
        .detach();
    }
    &mut cx.global_mut::<Own<T>>().0
}

/// The `T` of the window at hand, or without one of the window last in front.
pub fn own<T: Default + 'static>(cx: &mut App) -> &mut T {
    let window = workspace::window(cx);
    all(cx).entry(window).or_default()
}

pub fn owned<T: 'static>(cx: &App) -> Option<&T> {
    let all = &cx.try_global::<Own<T>>()?.0;
    all.get(&workspace::window(cx))
}

/// Those of all windows.
pub fn every<T: 'static>(cx: &App) -> impl Iterator<Item = (Option<WindowId>, &T)> {
    let all = cx.try_global::<Own<T>>().into_iter();
    all.flat_map(|all| all.0.iter().map(|(id, t)| (*id, t)))
}

/// Runs `f` as work of each window that has a `T`.
pub fn each<T: 'static>(cx: &mut App, mut f: impl FnMut(&mut App)) {
    let windows: Vec<_> = every::<T>(cx).map(|(id, _)| id).collect();
    for window in windows {
        cx.at_window(window, &mut f);
    }
}

pub fn set_own<T: 'static>(value: T, cx: &mut App) {
    let window = workspace::window(cx);
    all(cx).insert(window, value);
}

pub fn take_own<T: 'static>(cx: &mut App) -> Option<T> {
    owned::<T>(cx)?;
    let window = workspace::window(cx);
    all(cx).remove(&window)
}
