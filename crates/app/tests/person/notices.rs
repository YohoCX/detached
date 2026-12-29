//! What happened is told on cards at the edge of the window.

use kernel::activity;
use serde_json::json;

use crate::common;
use crate::hand::{Person, Place};

const NAMES: [&str; 5] = ["one", "two", "three", "four", "five"];

#[test]
fn a_failure_stays_and_the_rest_goes_by_itself() {
    let me = &mut Person::at(Place::Here, |sb| {
        for name in NAMES {
            let repo = common::pushed(sb, name);
            let nowhere = "https://localhost:1/api.git";
            sb.git(&repo, &["remote", "set-url", "origin", nowhere]);
        }
    });
    me.press("Repositories");
    let removes = |me: &mut Person| {
        me.stands_still();
        me.menu_of("five");
        me.press("Remove from the list");
        me.sees("five is off the list");
    };
    removes(me);
    me.points_at("Undo");
    me.waits(60);
    me.press("Undo");
    me.sees_no("five is off the list");
    removes(me);
    me.waits(11);
    me.sees_no("five is off the list");
    me.press("Removed");
    me.press("Put back");
    for name in NAMES {
        me.stands_still();
        me.menu_of(name);
        me.tries("Fetch");
        me.waits(1);
    }
    me.sees("Fetch failed for five: transport 'https' not allowed");
    me.sees("2 more");
    me.opens_settings("General", "Updates");
    me.tries("Dismiss");
    me.sees_no("Fetch failed for five");
    me.sees("1 more");
    me.key("escape");
    me.waits(60);
    me.sees("Fetch failed for four");
    me.press("Dismiss all");
    me.sees_no("Fetch failed for");
}

#[test]
fn a_notice_waits_for_the_person_and_not_for_a_pointer_that_left() {
    let me = &mut Person::at(Place::Here, |_| ());
    let says = |me: &mut Person, words: &str, failed: bool| {
        me.cx.update(|_, cx| activity::say(words, failed, cx));
        me.sees(words);
    };
    let comes = |me: &mut Person| me.cx.update(|w, _| w.activate_window());
    comes(me);
    says(me, "Pulled 3 of 3", false);
    me.looks_away();
    me.waits(60);
    comes(me);
    me.sees("Pulled 3 of 3");
    me.waits(11);
    me.sees_no("Pulled 3 of 3");
    says(me, "Copied", false);
    me.points_at("Copied");
    // All at once, so that the card is gone before the pointer can leave it.
    me.cx.update(|_, cx| {
        (1..4).for_each(|n| activity::say(format!("Fetch {n} failed"), true, cx));
    });
    me.sees("1 more");
    me.waits(11);
    me.sees_no("1 more");
}

#[test]
fn a_crash_is_told_of_once() {
    let [old, new] = [
        "2026-01-01T00-00-00.000Z.txt",
        "2026-01-02T00-00-00.000Z.txt",
    ];
    let me = &mut Person::at(Place::Here, |sb| {
        let dir = &sb.state.config_dir;
        common::write(&dir.join("crashes"), [(old, "Old"), (new, "New")]);
        let seen = json!({"crash.seen": old});
        std::fs::write(dir.join("ui.json"), seen.to_string()).unwrap();
    });
    me.sees("Detached hit an error in its last run");
    me.press("Open file");
    me.finder_shows(new);
    me.restarts();
    me.sees("Nothing needs you");
    assert_eq!(
        me.stands_still()
            .times("Detached hit an error in its last run"),
        0
    );
}

#[test]
fn a_click_on_the_words_of_a_notice_leaves_the_keyboard_alone() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.cx.update(|w, _| w.activate_window());
    me.press_field("Message");
    me.types("hello ");
    me.finds_written("hello ");
    me.cx
        .update(|_, cx| activity::say("Saved the notes", false, cx));
    me.sees("Saved the notes");
    me.press_words("Saved the notes");
    me.points_at("Home");
    me.types("world");
    me.finds_written("hello world");
    me.waits(11);
    me.sees_no("Saved the notes");
}
