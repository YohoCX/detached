//! The first page: new work, what waits for the person, what is ready, what is at work.

mod api;
mod asks;
mod away;
mod branch;
mod first;
mod issues;
mod needs;
mod page;
mod ready;
mod repositories;
mod reviews;
mod start;
mod work;

pub use api::*;

use gpui_kit::App;

use crate::actions::{self, Registration};
use crate::pages;

pub fn register(cx: &mut App) -> Vec<Registration> {
    pages::register(cx, api::page());
    pages::focuses(cx, pages::TODAY, pages::focus_for::<page::Today>);
    crate::seen::on::<page::Today>(page::Today::set_seen, cx);
    first::register(cx);
    crate::remote::register_waits(cx, needs::count_on);
    vec![
        actions::register(cx, "mission.new", new_mission),
        actions::register(cx, "waiting.show", next),
    ]
}
