//! When turn records are written.

use gpui::{App, Global};

use crate::resource::{self, Input, On};

/// Counts the times turn records were written here; those of a connected host only wake its observers.
#[derive(Default)]
pub struct Recorded(pub(crate) u64);

impl Global for Recorded {}

pub(crate) fn recorded(cx: &mut App) {
    cx.default_global::<Recorded>().0 += 1;
    resource::input(cx, Input::On(On::Turns));
}
