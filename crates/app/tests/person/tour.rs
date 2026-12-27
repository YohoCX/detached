//! The welcome tour over the real window.

use detached_core::api;
use gpui_kit::Bounds;

use crate::common::{self, Drive as _};
use crate::hand::{Person, Place};

/// The clear part holds the button `name`, and the card stands beside it in the window.
fn points_at(me: &mut Person, name: &str) {
    let look = me.stands_still();
    let [card, clear] = ["tour.card", "tour.highlight"].map(|id| me.cx.find(id).unwrap().bounds());
    let button = look.called(name)[0].bounds();
    let window = me.cx.update(|w, _| w.viewport_size());
    let window = Bounds::new(Default::default(), window);
    assert!(button.is_contained_within(&clear), "{name}: {clear:?}");
    assert!(card.is_contained_within(&window), "{name}: {card:?}");
    assert!(!card.intersects(&clear), "{name}: {card:?} {clear:?}");
}

#[test]
fn the_tour_points_at_what_it_speaks_of_in_any_window() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.goes_to("Machines");
    me.press("Hide the menu");
    me.opens_settings("General", "Updates");
    me.press("What is new");
    let notes = concat!("/releases/tag/v", env!("CARGO_PKG_VERSION"));
    assert!(me.cx.opened_url().unwrap().ends_with(notes));
    me.press("Show the tour");
    let steps = [
        ("Start a mission", "New"),
        ("Home", "Home"),
        ("One search", "Search or run a command"),
        ("Workspaces", "Default"),
        ("Settings", "Settings"),
    ];
    for (step, (title, button)) in steps.into_iter().enumerate() {
        me.sees(&format!("{} of 5", step + 1));
        me.sees(title);
        for (width, height) in [(1280., 800.), (800., 600.), (1280., 800.)] {
            me.sizes(width, height);
            points_at(me, button);
        }
        me.key(["right", "enter"][step % 2]);
    }
    me.sees_no("5 of 5");
    me.sees("Connect a machine");
    me.sees("Show the menu");
}

#[test]
fn the_first_start_ends_with_a_tour_that_does_not_come_again() {
    let me = &mut Person::at(Place::Here, |sb| {
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    let begins = |me: &mut Person| me.cx.cx.update(detached_app::today::welcome);
    begins(me);
    me.sees("It starts with one repository, or a machine that has some");
    me.cannot("Start");
    // It has the window to itself.
    assert_eq!(me.stands_still().buttons("Hide the menu"), 0);
    me.press_by("An agent", "Add");
    me.press("Choose…");
    let api = common::repo(&me.sb, "api");
    me.cx.simulate_path_prompt_response(|_| Some(vec![api]));
    me.press("Add 1");
    me.press("Start");
    me.press("Next");
    me.sees("2 of 5");
    me.key("left");
    me.sees("1 of 5");
    me.press("Skip tour");
    me.sees("Nothing needs you");
    me.restarts();
    begins(me);
    me.sees("Nothing needs you");
    assert_eq!(me.stands_still().times("Start a mission"), 0);
}
