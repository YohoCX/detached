//! Fills the cache of old turn records in the background, once.

use gpui::{App, Global};

use crate::blocking;

/// Set again when old records were filled.
pub struct Backfilled;

impl Global for Backfilled {}

pub(crate) fn init(cx: &mut App) {
    let core = crate::core(cx).clone();
    let task = blocking::run(cx, move || detached_core::usage::backfill_once(&core));
    crate::spawn(cx, async move |cx| {
        // After an error it runs again at the next start.
        if task.await.is_ok_and(|filled| filled > 0) {
            cx.update(|cx| cx.set_global(Backfilled));
        }
    })
    .detach();
}
