//! When turn records are written, and the cache of old ones filled in the background, once.

use gpui::{App, Global};

use crate::blocking;
use crate::resource::{self, Input, On};

/// Counts the times turn records were written here; those of a connected host only wake its observers.
#[derive(Default)]
pub struct Recorded(pub(crate) u64);

impl Global for Recorded {}

pub(crate) fn recorded(cx: &mut App) {
    cx.default_global::<Recorded>().0 += 1;
    resource::input(cx, Input::On(On::Turns));
}

pub(crate) fn init(cx: &mut App) {
    let core = crate::core(cx).clone();
    let task = blocking::run(cx, move || detached_core::usage::backfill_once(&core));
    crate::spawn(cx, async move |cx| {
        // After an error it runs again at the next start.
        if task.await.is_ok_and(|filled| filled > 0) {
            cx.update(recorded);
        }
    })
    .detach();
}
