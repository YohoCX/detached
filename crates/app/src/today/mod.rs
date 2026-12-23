//! The first page: new work, what waits for the person, what is ready, what is at work.

mod api;
mod asks;
mod away;
mod first;
mod needs;
mod page;
pub(crate) mod readiness;
mod ready;
mod reviews;
mod start;
mod work;

pub(crate) use api::*;
pub use first::welcome;

use gpui_kit::App;

use crate::actions::{self, Group, Registration};
use crate::pages;

pub fn register(cx: &mut App) -> Vec<Registration> {
    pages::register(cx, api::page());
    first::register(cx);
    vec![
        actions::register(cx, "mission.new", "New Mission", Group::View, new_mission),
        actions::register(cx, "waiting.show", "Next That Needs You", Group::View, next),
    ]
}
